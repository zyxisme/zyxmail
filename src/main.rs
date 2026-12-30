#![forbid(unsafe_code)]
mod health;
mod imap;
mod mail;
mod mailauth;
mod outbound;
mod pop;
mod smtp;
mod store;
mod update;
mod web;
mod wire;

use anyhow::{Context, Result, bail, ensure};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use serde::Deserialize;
use std::{
    collections::HashMap,
    env, fs,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{Arc, Mutex},
};
use store::{Backend, MailStore, User};
use tokio::{net::TcpListener, sync::Semaphore};
use tokio_rustls::TlsAcceptor;

type App = Arc<Server>;
type Sessions = HashMap<String, (String, String, i64)>;
pub const MIB: u64 = 1024 * 1024;
pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
pub fn token() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("OS random source");
    URL_SAFE_NO_PAD.encode(b)
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    update_mode: update::Mode,
    hostname: String,
    domains: Vec<String>,
    data_dir: PathBuf,
    bind: IpAddr,
    web: u16,
    smtp: u16,
    submission: u16,
    imap: u16,
    pop3: u16,
    https: u16,
    smtps: u16,
    imaps: u16,
    pop3s: u16,
    cert: String,
    key: String,
    quota_mb: u64,
    max_message_mb: u64,
    connections: usize,
    direct_mx: bool,
    relay: Option<Relay>,
    mail_auth: mailauth::AuthConfig,
    ha: Option<store::HaConfig>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Relay {
    host: String,
    port: u16,
    implicit_tls: bool,
    username: Option<String>,
    #[serde(skip)]
    password: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hostname: "mail.example.test".into(),
            domains: vec!["example.test".into()],
            data_dir: "data".into(),
            bind: "127.0.0.1".parse().unwrap(),
            web: 8080,
            smtp: 2525,
            submission: 1587,
            imap: 1143,
            pop3: 1110,
            https: 0,
            smtps: 0,
            imaps: 0,
            pop3s: 0,
            cert: String::new(),
            key: String::new(),
            quota_mb: 1024,
            max_message_mb: 25,
            connections: 256,
            direct_mx: false,
            relay: None,
            mail_auth: mailauth::AuthConfig::default(),
            ha: None,
            update_mode: update::Mode::Off,
        }
    }
}
impl Config {
    fn load() -> Result<Self> {
        let c: Self = match env::var("ZYX_CONFIG") {
            Ok(f) => toml::from_str(&fs::read_to_string(f)?)?,
            _ if std::path::Path::new("zyxmail.toml").exists() => {
                toml::from_str(&fs::read_to_string("zyxmail.toml")?)?
            }
            _ => Self::default(),
        };
        ensure!(
            !c.domains.is_empty()
                && c.domains
                    .iter()
                    .chain([&c.hostname])
                    .all(|d| mail::valid_domain(d) && *d == d.to_ascii_lowercase()),
            "invalid hostname or domains"
        );
        ensure!(
            (1..=50).contains(&c.max_message_mb)
                && (1..=1_000_000).contains(&c.quota_mb)
                && (1..=10000).contains(&c.connections),
            "invalid limits"
        );
        c.mail_auth.validate(&c.domains)?;
        if let Some(r) = &c.relay {
            ensure!(
                !c.direct_mx && mail::valid_domain(&r.host) && r.port > 0,
                "configure a valid relay OR direct_mx"
            );
        }
        Ok(c)
    }
    fn local(&self, addr: &str) -> bool {
        addr.rsplit_once('@')
            .is_some_and(|(_, d)| self.domains.iter().any(|v| v == d))
    }
    fn external(&self) -> bool {
        self.direct_mx || self.relay.is_some()
    }
    fn limit(&self) -> usize {
        (self.max_message_mb * MIB) as usize
    }
    fn tls(&self) -> Result<Option<TlsAcceptor>> {
        if self.cert.is_empty() && self.key.is_empty() {
            ensure!(
                self.https == 0 && self.smtps == 0 && self.imaps == 0 && self.pop3s == 0,
                "TLS ports need cert and key"
            );
            ensure!(
                self.bind.is_loopback(),
                "non-loopback listeners require TLS cert and key"
            );
            return Ok(None);
        }
        let chain = CertificateDer::pem_file_iter(&self.cert)?.collect::<Result<Vec<_>, _>>()?;
        let key = PrivateKeyDer::from_pem_file(&self.key)?;
        Ok(Some(TlsAcceptor::from(Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()))
                .with_safe_default_protocol_versions()?
                .with_no_client_auth()
                .with_single_cert(chain, key)?,
        ))))
    }
}
struct Server {
    updates: update::Manager,
    cfg: Config,
    mail_auth: mailauth::MailAuth,
    db: Backend,
    health: health::Health,
    tls: std::sync::RwLock<Option<TlsAcceptor>>,
    sessions: Mutex<Sessions>,
    attempts: Mutex<HashMap<IpAddr, (u32, i64)>>,
    hashing: Arc<Semaphore>,
    pop_locks: Mutex<std::collections::HashSet<String>>,
    dummy: String,
    started: i64,
}

fn hash(p: &str) -> Result<String> {
    ensure!(
        p.chars().count() >= 10 && p.len() <= 256 && !p.contains(['\0', '\r', '\n']),
        "密码至少 10 个字符，最多 256 字节"
    );
    let salt = SaltString::encode_b64(&token().as_bytes()[..20]).unwrap();
    Argon2::default()
        .hash_password(p.as_bytes(), &salt)
        .map(|v| v.to_string())
        .map_err(|_| anyhow::anyhow!("password hash failed"))
}
fn verify(p: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .is_ok_and(|h| Argon2::default().verify_password(p.as_bytes(), &h).is_ok())
}
impl Server {
    async fn password(&self, p: String) -> Result<String> {
        let permit = self.hashing.clone().acquire_owned().await?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            hash(&p)
        })
        .await?
    }
    async fn login(&self, ip: IpAddr, email: &str, p: String) -> Option<User> {
        if p.len() > 256 || email.len() > 254 {
            return None;
        }
        {
            if !self.db.allow_login(ip).ok()? {
                return None;
            }
            let mut map = self.attempts.lock().unwrap();
            map.retain(|_, (_, end)| *end > now());
            if map.len() >= 10000 {
                return None;
            }
            let a = map.entry(ip).or_insert((0, now() + 60));
            if a.0 >= 20 {
                return None;
            }
            a.0 += 1;
        }
        let user = self
            .db
            .user(&email.trim().to_ascii_lowercase())
            .ok()
            .flatten();
        let h = user
            .as_ref()
            .map(|u| &u.hash)
            .unwrap_or(&self.dummy)
            .clone();
        let permit = self.hashing.clone().acquire_owned().await.ok()?;
        if tokio::task::spawn_blocking(move || {
            let _permit = permit;
            verify(&p, &h)
        })
        .await
        .ok()?
        {
            let u = user.filter(|u| self.db.active(u))?;
            self.attempts.lock().unwrap().remove(&ip);
            return Some(u);
        }
        None
    }
}

fn main() -> Result<()> {
    let mut restart = None;
    let result = run(&mut restart);
    if let Some(path) = restart {
        return update::restart(&path);
    }
    if result.is_err() && env::args().skip(1).eq(["serve", "--updated"]) {
        return update::recover();
    }
    result
}

#[tokio::main]
async fn run(restart: &mut Option<PathBuf>) -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let action = args.first().map(String::as_str).unwrap_or("serve");
    if matches!(action, "--version" | "version" | "check-update" | "update") {
        ensure!(args.len() == 1, "更新命令不接受额外参数");
        return update::cli(action).await;
    }
    let maintenance = matches!(
        action,
        "ha-check" | "ha-import" | "ha-verify" | "ha-export" | "ha-gc"
    );
    if !maintenance && !matches!(action, "serve" | "init" | "reset" | "dkim-dns") {
        println!(
            "zyxmail [serve | init admin@example.test | reset user@example.test | dkim-dns]\nConfig: ZYX_CONFIG or ./zyxmail.toml. init/reset read ZYX_PASSWORD or one line on stdin."
        );
        println!("版本和更新：--version | check-update | update");
        return Ok(());
    }
    let mut cfg = Config::load().map_err(|_| anyhow::anyhow!("invalid configuration"))?;
    if action == "dkim-dns" {
        return cfg.mail_auth.print_dns();
    }
    ensure!(
        !maintenance || (cfg.ha.is_some() && args.len() == 1),
        "shared backend required"
    );
    let db = Backend::open(&cfg)?;
    if maintenance {
        return db.maintenance(&cfg, action);
    }
    if action != "serve" {
        let email = args
            .get(1)
            .context("specify an email address")?
            .to_ascii_lowercase();
        ensure!(
            mail::valid(&email) && cfg.local(&email),
            "invalid email or domain not hosted"
        );
        let password = match env::var("ZYX_PASSWORD") {
            Ok(p) => p,
            Err(_) => {
                let mut p = String::new();
                std::io::stdin().read_line(&mut p)?;
                p.trim_end_matches(['\n', '\r']).into()
            }
        };
        let h = hash(&password)?;
        if action == "init" {
            ensure!(db.users()?.is_empty(), "already initialized");
            db.create(User::new(
                email.clone(),
                "管理员".into(),
                h,
                true,
                cfg.quota_mb,
            ))?;
        } else {
            let u = db.user(&email)?.context("unknown user")?;
            db.edit(&u, |v| {
                v.hash = h;
                v.version = token();
                Ok(())
            })?;
        }
        println!("{action}: {email}");
        return Ok(());
    }
    if db.users()?.is_empty() {
        bail!(
            "run zyxmail init admin@{} first (password via stdin)",
            cfg.domains[0]
        );
    }
    if let Some(r) = &mut cfg.relay
        && r.username.is_some()
    {
        r.password = Some(env::var("ZYX_RELAY_PASSWORD").context("set ZYX_RELAY_PASSWORD")?);
    }
    let mail_auth = mailauth::MailAuth::load(&cfg.mail_auth)?;
    let tls = cfg.tls()?;
    let ports = [
        ("web", cfg.web, false),
        ("smtp", cfg.smtp, false),
        ("submission", cfg.submission, false),
        ("imap", cfg.imap, false),
        ("pop3", cfg.pop3, false),
        ("web", cfg.https, true),
        ("submission", cfg.smtps, true),
        ("imap", cfg.imaps, true),
        ("pop3", cfg.pop3s, true),
    ];
    let mut listeners = vec![];
    for (kind, port, secure) in ports {
        if port == 0 {
            continue;
        }
        let ip = if kind == "web" && !secure {
            "127.0.0.1".parse()?
        } else {
            cfg.bind
        };
        let addr = SocketAddr::new(ip, port);
        let l = TcpListener::bind(addr)
            .await
            .with_context(|| format!("bind {kind} {addr}"))?;
        listeners.push((kind, l, secure))
    }
    ensure!(!listeners.is_empty(), "no listeners");
    let limit = Arc::new(Semaphore::new(cfg.connections));
    let (updates, requests) = update::Manager::new(
        cfg.update_mode,
        db.shared(),
        args.get(1).is_some_and(|s| s == "--recovered"),
    );
    let app = Arc::new(Server {
        updates,
        cfg,
        mail_auth,
        db,
        tls: std::sync::RwLock::new(tls),
        sessions: Mutex::default(),
        attempts: Mutex::default(),
        hashing: Arc::new(Semaphore::new(3)),
        pop_locks: Mutex::default(),
        dummy: hash(&token())?,
        started: now(),
        health: health::Health::default(),
    });
    tokio::spawn(health::monitor(app.clone()));
    let mut acceptors = tokio::task::JoinSet::new();
    for (kind, l, secure) in listeners {
        println!("{kind}{} listening", if secure { "+tls" } else { "" });
        let app = app.clone();
        let limit = limit.clone();
        acceptors.spawn(async move {
            loop {
                let Ok((tcp, peer)) = l.accept().await else {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    continue;
                };
                let Ok(permit) = limit.clone().try_acquire_owned() else {
                    continue;
                };
                let app = app.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    if let Err(e) = wire::serve(app, tcp, peer.ip(), kind, secure).await
                        && !e.is::<std::io::Error>()
                    {
                        eprintln!("{kind}: connection failed");
                    }
                });
            }
        });
    }
    let worker = app
        .cfg
        .external()
        .then(|| tokio::spawn(outbound::worker(app.clone())));
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate())?;
    let mut reload = signal(SignalKind::hangup())?;
    let updates = app.updates.monitor(requests);
    tokio::pin!(updates);
    loop {
        tokio::select! {
            biased;
            _=term.recv()=>break,
            _=tokio::signal::ctrl_c()=>break,
            path = &mut updates => {
                *restart = Some(path);
                break;
            },
            _=reload.recv()=>{
                match app.cfg.tls() {
                    Ok(replacement)=>*app.tls.write().unwrap()=replacement,
                    Err(_)=>eprintln!("TLS reload failed"),
                }
            }
        }
    }
    app.health.drain();
    acceptors.shutdown().await;
    let drained = async {
        if let Some(task) = worker {
            let _ = task.await;
        }
        let _permits = limit.acquire_many(app.cfg.connections as u32).await;
    };
    if tokio::time::timeout(std::time::Duration::from_secs(115), drained)
        .await
        .is_err()
    {
        eprintln!("drain timeout");
    }
    Ok(())
}
