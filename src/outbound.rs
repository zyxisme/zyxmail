// Outbound connections require verified TLS, including on port 25. Only the
// explicitly configured smarthost may point at a private address.
use crate::{App, now, store::Job, wire::Wire};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use hickory_resolver::{
    TokioResolver,
    net::{DnsError, NetError},
    proto::{op::ResponseCode, rr::RData},
};
use rustls::{ClientConfig, RootCertStore, pki_types::ServerName};
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::BufReader,
    net::TcpStream,
    time::{sleep, timeout},
};
use tokio_rustls::TlsConnector;

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            !v.is_private()
                && !v.is_loopback()
                && !v.is_link_local()
                && !v.is_multicast()
                && !v.is_documentation()
                && !matches!(
                    v.octets(),
                    [0, ..]
                        | [100, 64..=127, ..]
                        | [192, 0, 0, _]
                        | [198, 18..=19, ..]
                        | [240..=255, ..]
                )
        }
        IpAddr::V6(v) => {
            matches!(v.segments()[0], 0x2000..=0x3fff)
                && !matches!(v.segments(), [0x2001, 0 | 0xdb8, ..] | [0x2002, ..])
        }
    }
}
async fn reply(w: &mut Wire, expected: u16) -> Result<String> {
    let mut caps = String::new();
    for _ in 0..100 {
        let s = w.read().await?;
        let code = s
            .get(..3)
            .and_then(|v| v.parse::<u16>().ok())
            .context("bad SMTP response")?;
        if code != expected && !(expected == 250 && code == 251) {
            bail!(
                "SMTP {code}: {}",
                s.chars().skip(4).take(140).collect::<String>()
            )
        }
        caps.push_str(s.get(4..).unwrap_or(""));
        caps.push('\n');
        if s.as_bytes().get(3) != Some(&b'-') {
            return Ok(caps.to_ascii_uppercase());
        }
    }
    bail!("bad SMTP response")
}
async fn secure(w: &mut Wire, host: &str) -> Result<()> {
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let cfg = ClientConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let tls = TlsConnector::from(Arc::new(cfg));
    w.stream = BufReader::new(Box::new(
        tls.connect(ServerName::try_from(host.to_string())?, w.take()?)
            .await?,
    ));
    Ok(())
}
async fn send(a: &App, j: &Job, raw: &[u8], host: &str, addr: SocketAddr) -> Result<()> {
    let tcp = timeout(Duration::from_secs(10), TcpStream::connect(addr)).await??;
    let mut w = Wire::new(tcp, addr.ip());
    let relay = a.cfg.relay.as_ref();
    let implicit = relay.is_some_and(|r| r.implicit_tls);
    if implicit {
        secure(&mut w, host).await?
    }
    reply(&mut w, 220).await?;
    let ehlo = format!("EHLO {}", a.cfg.hostname);
    w.say(&ehlo).await?;
    let mut caps = reply(&mut w, 250).await?;
    if !implicit {
        ensure!(
            caps.lines().any(|s| s.trim() == "STARTTLS"),
            "STARTTLS not available"
        );
        w.say("STARTTLS").await?;
        reply(&mut w, 220).await?;
        secure(&mut w, host).await?;
        w.say(&ehlo).await?;
        caps = reply(&mut w, 250).await?;
    }
    if let Some(r) = relay
        && let (Some(u), Some(p)) = (&r.username, &r.password)
    {
        if caps
            .lines()
            .any(|s| s.starts_with("AUTH ") && s.contains("PLAIN"))
        {
            w.say(format!(
                "AUTH PLAIN {}",
                STANDARD.encode(format!("\0{u}\0{p}"))
            ))
            .await?;
        } else {
            w.say("AUTH LOGIN").await?;
            reply(&mut w, 334).await?;
            w.say(STANDARD.encode(u)).await?;
            reply(&mut w, 334).await?;
            w.say(STANDARD.encode(p)).await?;
        }
        reply(&mut w, 235)
            .await
            .map_err(|_| anyhow::anyhow!("relay authentication failed"))?;
    }
    w.say(format!("MAIL FROM:<{}>", j.from)).await?;
    reply(&mut w, 250).await?;
    w.say(format!("RCPT TO:<{}>", j.to)).await?;
    reply(&mut w, 250).await?;
    w.say("DATA").await?;
    reply(&mut w, 354).await?;
    w.data(raw).await?;
    reply(&mut w, 250).await?;
    let _ = w.say("QUIT").await;
    Ok(())
}
async fn deliver(a: &App, j: &Job) -> Result<()> {
    // Sign a fresh copy once per attempt, before either transport opens a socket.
    // Neither retries nor multiple MX hosts accumulate extra signatures.
    let app = a.clone();
    let id = j.id.clone();
    let raw = tokio::task::spawn_blocking(move || -> Result<_> {
        let mut raw = app.db.spool(&id)?;
        app.mail_auth.sign(&mut raw)?;
        Ok(raw)
    })
    .await??;
    if let Some(r) = &a.cfg.relay {
        let addr = tokio::net::lookup_host((r.host.as_str(), r.port))
            .await?
            .next()
            .context("relay DNS")?;
        return send(a, j, &raw, &r.host, addr).await;
    }
    let resolver = TokioResolver::builder_tokio()?.build()?;
    let domain = j.to.split_once('@').context("recipient")?.1;
    let mut hosts = match resolver.mx_lookup(format!("{domain}.")).await {
        Ok(mx) => mx
            .answers()
            .iter()
            .filter_map(|record| {
                let RData::MX(v) = &record.data else {
                    return None;
                };
                Some((
                    v.preference,
                    v.exchange.to_utf8().trim_end_matches('.').to_owned(),
                ))
            })
            .collect::<Vec<_>>(),
        Err(NetError::Dns(DnsError::NoRecordsFound(ref r)))
            if r.response_code == ResponseCode::NoError =>
        {
            vec![(0, domain.into())]
        }
        Err(e) => return Err(e.into()),
    };
    hosts.sort();
    let mut last = anyhow::anyhow!("no public MX");
    for (_, host) in hosts.into_iter().take(6) {
        ensure!(!host.is_empty(), "SMTP 556: null MX");
        let Ok(ips) = resolver.lookup_ip(format!("{host}.")).await else {
            continue;
        };
        for ip in ips.iter().filter(|v| public(*v)).take(4) {
            match send(a, j, &raw, &host, SocketAddr::new(ip, 25)).await {
                Ok(()) => return Ok(()),
                Err(e) if e.to_string().starts_with("SMTP 5") => return Err(e),
                Err(e) => last = e,
            }
        }
    }
    Err(last)
}
async fn process(a: &App, mut j: Job) -> Result<()> {
    match timeout(Duration::from_secs(100), deliver(a, &j))
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("timeout")))
    {
        Ok(()) => a.db.job(&j.id, None),
        Err(e) => {
            j.error = e.to_string().chars().take(300).collect();
            j.tries += 1;
            j.next = if j.tries >= 12 || j.error.starts_with("SMTP 5") {
                0
            } else {
                now() + (60_i64 << j.tries.min(7))
            };
            a.db.job(&j.id, Some(&j))
        }
    }
}
pub async fn worker(a: App) {
    loop {
        match a.db.jobs() {
            Ok(jobs) => {
                let mut tasks = tokio::task::JoinSet::new();
                for j in jobs.into_iter().filter(|j| j.next > 0 && j.next <= now()) {
                    if tasks.len() >= 4 {
                        tasks.join_next().await;
                    }
                    let a = a.clone();
                    tasks.spawn(async move {
                        if let Err(e) = process(&a, j).await {
                            eprintln!("queue: {e}")
                        }
                    });
                }
                while tasks.join_next().await.is_some() {}
            }
            Err(e) => eprintln!("queue: {e}"),
        }
        sleep(Duration::from_secs(5)).await
    }
}
