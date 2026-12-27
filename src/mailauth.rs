// Authentication uses only locally configured DKIM keys and the system DNS
// resolver. A disabled verifier never initializes a resolver.
use crate::mail;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use mail_auth::{
    AuthenticatedMessage, AuthenticationResults, DkimOutput, DkimResult, DmarcResult,
    MessageAuthenticator,
    crypto::{RsaKey, Sha256},
    dkim::DkimSigner,
    dmarc::{Policy, verify::DmarcParameters},
    headers::HeaderWriter,
    signer::Ready,
    spf::verify::SpfParameters,
};
use rsa::{PublicKey, pkcs1::DecodeRsaPublicKey, pkcs8::EncodePublicKey, traits::PublicKeyParts};
use rustls::pki_types::{PrivateKeyDer, pem::PemObject};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    net::IpAddr,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    time::Duration,
};
use tokio::time::timeout;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Off,
    Monitor,
    Enforce,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuthConfig {
    pub inbound: Mode,
    dkim: Vec<KeyConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyConfig {
    domain: String,
    selector: String,
    private_key: PathBuf,
}

impl KeyConfig {
    fn load(&self) -> Result<(RsaKey<Sha256>, PublicKey)> {
        let file = File::open(&self.private_key).context("cannot open DKIM key")?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.permissions().mode() & 0o077 == 0,
            "DKIM key must be a private regular file (chmod 600)"
        );
        let der = PrivateKeyDer::from_pem_reader(file).context("invalid DKIM PEM")?;
        let key = RsaKey::<Sha256>::from_key_der(der).context("invalid DKIM RSA key")?;
        let public = PublicKey::from_pkcs1_der(&key.public_key())?;
        ensure!(
            (2048..=4096).contains(&public.n().bit_width()),
            "DKIM requires a 2048–4096 bit RSA key"
        );
        Ok((key, public))
    }

    fn name(&self) -> String {
        format!("{}._domainkey.{}", self.selector, self.domain)
    }
}

impl AuthConfig {
    pub fn validate(&self, domains: &[String]) -> Result<()> {
        let mut seen = BTreeSet::new();
        for k in &self.dkim {
            ensure!(
                domains.contains(&k.domain) && seen.insert(&k.domain),
                "each DKIM domain must be hosted and configured only once"
            );
            ensure!(
                mail::valid_domain(&format!("{}.{}", k.selector, k.domain))
                    && k.name().len() <= 253
                    && !k.private_key.as_os_str().is_empty(),
                "invalid DKIM selector or key path"
            );
        }
        Ok(())
    }

    // Offline helper. Output is a single TXT RR per key, split into DNS strings.
    pub fn print_dns(&self) -> Result<()> {
        ensure!(!self.dkim.is_empty(), "no [[mail_auth.dkim]] configured");
        for k in &self.dkim {
            let (_, public) = k.load().with_context(|| k.name())?;
            let data = STANDARD.encode(public.to_public_key_der()?.as_bytes());
            let record = format!("v=DKIM1; k=rsa; p={data}");
            print!("{}. IN TXT", k.name());
            for chunk in record.as_bytes().chunks(240) {
                print!(" \"{}\"", std::str::from_utf8(chunk)?);
            }
            println!();
        }
        Ok(())
    }
}

pub struct MailAuth {
    signers: BTreeMap<String, DkimSigner<RsaKey<Sha256>, Ready>>,
    pub verifier: Option<Verifier>,
}

impl MailAuth {
    pub fn load(cfg: &AuthConfig) -> Result<Self> {
        let mut signers = BTreeMap::new();
        for k in &cfg.dkim {
            let (key, _) = k.load().with_context(|| k.name())?;
            let signer = DkimSigner::from_key(key)
                .domain(&k.domain)
                .selector(&k.selector)
                .headers([
                    "From",
                    "To",
                    "Cc",
                    "Subject",
                    "Date",
                    "Message-ID",
                    "Reply-To",
                    "Sender",
                    "In-Reply-To",
                    "References",
                    "MIME-Version",
                    "Content-Type",
                    "Content-Transfer-Encoding",
                ]);
            signers.insert(k.domain.clone(), signer);
        }
        let verifier = match cfg.inbound {
            Mode::Off => None,
            mode => Some(Verifier {
                mode,
                auth: MessageAuthenticator::new_system_conf().context("mail authentication DNS")?,
            }),
        };
        Ok(Self { signers, verifier })
    }

    pub fn signing_domains(&self) -> Vec<&str> {
        self.signers.keys().map(String::as_str).collect()
    }

    pub fn sign(&self, raw: &mut Vec<u8>) -> Result<()> {
        if self.signers.is_empty() {
            return Ok(());
        }
        // Store::deliver checks ownership of both identities before queueing.
        // Use the visible From domain, even when MAIL FROM is another alias.
        let parsed = mail_parser::MessageParser::default()
            .parse_headers(raw)
            .context("cannot parse queued message")?;
        let author = mail::single_author(&parsed)?;
        let (_, domain) = author.rsplit_once('@').context("invalid From")?;
        if let Some(signer) = self.signers.get(domain) {
            let header = signer.sign(raw).context("DKIM signing failed")?.to_header();
            raw.splice(..0, header.bytes());
        }
        Ok(())
    }
}

pub struct Verifier {
    mode: Mode,
    auth: MessageAuthenticator,
}

pub struct Assessment {
    pub header: String,
    pub junk: bool,
    pub summary: Summary,
}

// Persist only server-computed outcomes. Never infer trust from a header on
// read: IMAP APPEND can legitimately import arbitrary historical messages.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Summary {
    spf: String,
    dkim: BTreeSet<String>,
    dmarc: String,
}

fn dkim_status(output: &DkimOutput<'_>) -> &'static str {
    match output.result() {
        DkimResult::Pass => "pass",
        DkimResult::Neutral(_) => "neutral",
        DkimResult::Fail(_) => "fail",
        DkimResult::PermError(_) => "permerror",
        DkimResult::TempError(_) => "temperror",
        DkimResult::None => "none",
    }
}

const DEFER: &str = "451 4.7.5 Temporary authentication error";
const REJECT: &str = "550 5.7.1 Rejected by DMARC policy";
const INVALID: &str = "550 5.6.0 Invalid From header";

// Only an overall DMARC failure activates the domain's policy. An aligned
// pass from either SPF or DKIM suffices, including mail forwarded without SPF.
fn quarantine(mode: Mode, result: DmarcResult, policy: Policy) -> Result<bool, &'static str> {
    match (mode, result, policy) {
        (Mode::Enforce, DmarcResult::TempError(_), _) => Err(DEFER),
        (Mode::Enforce, DmarcResult::Fail(_), Policy::Reject) => Err(REJECT),
        (Mode::Enforce, DmarcResult::Fail(_), Policy::Quarantine) => Ok(true),
        _ => Ok(false),
    }
}

impl Verifier {
    pub async fn check(
        &self,
        host: &str,
        ip: IpAddr,
        helo: &str,
        from: &str,
        raw: &[u8],
    ) -> Result<Assessment, &'static str> {
        let check = self.evaluate(host, ip, helo, from, raw);
        match timeout(Duration::from_secs(30), check)
            .await
            .unwrap_or(Err(DEFER))
        {
            Err(error) if self.mode == Mode::Monitor => {
                let status = if error == DEFER {
                    "temperror"
                } else {
                    "permerror"
                };
                Ok(Assessment {
                    header: format!("Authentication-Results: {host}; dmarc={status}\r\n"),
                    junk: false,
                    summary: Summary {
                        spf: "unknown".into(),
                        dkim: BTreeSet::new(),
                        dmarc: status.into(),
                    },
                })
            }
            result => result,
        }
    }

    async fn evaluate(
        &self,
        host: &str,
        ip: IpAddr,
        helo: &str,
        from: &str,
        raw: &[u8],
    ) -> Result<Assessment, &'static str> {
        let msg = AuthenticatedMessage::parse(raw).ok_or(INVALID)?;
        if msg
            .headers()
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(b"From"))
            .count()
            != 1
        {
            return Err(INVALID);
        }
        let helo = helo.strip_suffix('.').unwrap_or(helo);
        let helo = if mail::valid_domain(helo) {
            helo
        } else {
            "unknown"
        };
        let params = if from.is_empty() {
            SpfParameters::helo(ip, helo, host)
        } else {
            SpfParameters::mail_from(ip, helo, host, from)
        };
        let (spf, mut dkim) =
            tokio::join!(self.auth.verify_spf(params), self.auth.verify_dkim(&msg),);
        let dmarc = self
            .auth
            .verify_dmarc(DmarcParameters::new(&msg, &dkim, spf.domain(), &spf))
            .await;
        if dmarc.domain().is_empty() {
            return Err(INVALID);
        }
        let junk = quarantine(self.mode, dmarc.result(), dmarc.policy())?;
        if dkim.is_empty() {
            dkim.push(DkimOutput::from(if msg.has_dkim_errors() {
                DkimResult::PermError(mail_auth::Error::Parse)
            } else {
                DkimResult::None
            }));
        }
        let header = AuthenticationResults::new(host)
            .with_spf_result(&spf, &params)
            .with_dkim_results(&dkim, msg.first_from_address())
            .with_dmarc_result(&dmarc)
            .to_header();
        let summary = Summary {
            spf: spf.result().to_string(),
            dkim: dkim.iter().map(|v| dkim_status(v).to_owned()).collect(),
            dmarc: match dmarc.result() {
                DmarcResult::Pass => "pass",
                DmarcResult::Fail(_) => "fail",
                DmarcResult::PermError(_) => "permerror",
                DmarcResult::TempError(_) => "temperror",
                DmarcResult::None => "none",
            }
            .into(),
        };
        Ok(Assessment {
            header,
            junk,
            summary,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use mail_auth::Error;

    #[test]
    fn default_is_off_and_needs_no_keys_or_resolver() {
        let cfg: Config = toml::from_str("").unwrap();
        assert_eq!(cfg.mail_auth.inbound, Mode::Off);
        let auth = MailAuth::load(&cfg.mail_auth).unwrap();
        assert!(auth.verifier.is_none());
        assert!(auth.signing_domains().is_empty());
        assert!(auth.sign(&mut vec![]).is_ok());
    }

    #[test]
    fn legacy_metadata_has_no_trusted_verdict() {
        let data = serde_json::to_value(crate::store::Msg::default()).unwrap();
        assert!(data.get("auth").is_none());
        let msg: crate::store::Msg = serde_json::from_value(data).unwrap();
        assert!(msg.auth.is_none());
    }

    #[tokio::test]
    async fn unreadable_input_obeys_mode_without_dns() {
        use hickory_resolver::config::ResolverConfig;
        let mut verifier = Verifier {
            mode: Mode::Monitor,
            auth: MessageAuthenticator::new(
                ResolverConfig::from_name_servers(vec![]),
                Default::default(),
            )
            .unwrap(),
        };
        let host = Config::default().hostname;
        let ip = std::net::Ipv6Addr::LOCALHOST.into();
        let result = verifier.check(&host, ip, "", "", &[]).await.unwrap();
        assert!(!result.junk);
        assert_eq!(result.summary.dmarc, "permerror");
        assert!(result.header.ends_with("dmarc=permerror\r\n"));
        verifier.mode = Mode::Enforce;
        assert!(matches!(
            verifier.check(&host, ip, "", "", &[]).await,
            Err(INVALID)
        ));
    }

    #[test]
    fn config_requires_an_explicit_known_mode() {
        let cfg: Config = toml::from_str("[mail_auth]\ninbound = 'monitor'").unwrap();
        assert_eq!(cfg.mail_auth.inbound, Mode::Monitor);
        assert!(toml::from_str::<Config>("[mail_auth]\ninbound = 'reject'").is_err());
        assert!(toml::from_str::<Config>("[mail_auth]\nunknown = true").is_err());
    }

    #[test]
    fn signing_domain_must_be_hosted_and_unique() {
        let entry = format!(
            "[[mail_auth.dkim]]\ndomain = '{}'\nselector = 's1'\nprivate_key = '/dev/null'\n",
            Config::default().domains[0]
        );
        let cfg: Config = toml::from_str(&entry).unwrap();
        assert!(cfg.mail_auth.validate(&cfg.domains).is_ok());
        assert!(cfg.mail_auth.validate(&[]).is_err());
        // A bad key must stop startup, not silently disable signing.
        assert!(MailAuth::load(&cfg.mail_auth).is_err());
        let twice: Config = toml::from_str(&entry.repeat(2)).unwrap();
        assert!(twice.mail_auth.validate(&twice.domains).is_err());
    }

    #[test]
    fn selector_must_form_a_valid_dns_name() {
        let mut cfg = Config::default();
        for selector in ["", "-a", "a.", "a;b", "a\r\n", &"a".repeat(64)] {
            cfg.mail_auth.dkim = vec![KeyConfig {
                domain: cfg.domains[0].clone(),
                selector: selector.into(),
                private_key: "unused".into(),
            }];
            assert!(cfg.mail_auth.validate(&cfg.domains).is_err());
        }
    }

    #[test]
    fn monitor_never_disrupts_delivery() {
        for policy in [Policy::None, Policy::Quarantine, Policy::Reject] {
            for result in [
                DmarcResult::Fail(Error::NotAligned),
                DmarcResult::TempError(Error::Parse),
            ] {
                assert_eq!(quarantine(Mode::Monitor, result, policy), Ok(false));
            }
        }
    }

    #[test]
    fn enforcement_applies_only_to_dmarc_failure() {
        let fail = DmarcResult::Fail(Error::NotAligned);
        assert_eq!(
            quarantine(Mode::Enforce, fail.clone(), Policy::Reject),
            Err(REJECT)
        );
        assert_eq!(
            quarantine(Mode::Enforce, fail.clone(), Policy::Quarantine),
            Ok(true)
        );
        assert_eq!(quarantine(Mode::Enforce, fail, Policy::None), Ok(false));
        for result in [
            DmarcResult::Pass,
            DmarcResult::None,
            DmarcResult::PermError(Error::Parse),
        ] {
            assert_eq!(quarantine(Mode::Enforce, result, Policy::Reject), Ok(false));
        }
    }

    #[test]
    fn temporary_error_defers_instead_of_rejecting() {
        let temporary =
            DmarcResult::TempError(Error::Dns(mail_auth::DnsError::Resolver(String::new())));
        assert_eq!(
            quarantine(Mode::Enforce, temporary, Policy::Reject),
            Err(DEFER)
        );
    }
}
