use crate::{
    App, mail,
    store::{Delivery, MailStore, StoreError, User},
    wire::{Wire, plain, split},
};
use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};

fn path(s: &str, prefix: &str, preserve_local: bool) -> Option<String> {
    if !s.get(..prefix.len())?.eq_ignore_ascii_case(prefix) {
        return None;
    }
    let mut v = s[prefix.len()..]
        .trim_start()
        .strip_prefix('<')?
        .split_once('>')?
        .0
        .to_owned();
    // SPF macros may use the case-sensitive local part of MAIL FROM.
    let start = if preserve_local {
        v.find('@').unwrap_or(0)
    } else {
        0
    };
    v[start..].make_ascii_lowercase();
    (mail::valid(&v) || v.is_empty()).then_some(v)
}
async fn auth(w: &mut Wire, s: &str) -> Result<Option<(String, String)>> {
    let (m, init) = split(s);
    if m.eq_ignore_ascii_case("plain") {
        if init.is_empty() {
            w.say("334 ").await?;
            return Ok(plain(&w.read().await?));
        }
        Ok(plain(init))
    } else if m.eq_ignore_ascii_case("login") {
        let user = if init.is_empty() {
            w.say("334 VXNlcm5hbWU6").await?;
            w.read().await?
        } else {
            init.into()
        };
        w.say("334 UGFzc3dvcmQ6").await?;
        let pass = w.read().await?;
        let decode = |s| {
            STANDARD
                .decode(s)
                .ok()
                .and_then(|v| String::from_utf8(v).ok())
        };
        Ok(decode(user).zip(decode(pass)))
    } else {
        Ok(None)
    }
}
async fn receive(w: &mut Wire, limit: usize) -> Result<Option<Vec<u8>>> {
    let mut out = Vec::new();
    let mut too_big = false;
    loop {
        let Some(line) = w.line(65536).await? else {
            anyhow::bail!("incomplete DATA")
        };
        if line == b"." {
            break;
        }
        let line = line.strip_prefix(b".").unwrap_or(&line);
        too_big |= out.len() + line.len() + 2 > limit;
        if !too_big {
            out.extend_from_slice(line);
            out.extend_from_slice(b"\r\n")
        }
    }
    Ok((!too_big).then_some(out))
}
// Replace untrusted trace fields only after checking the original DKIM bytes.
// A continuation belongs to its preceding field; never scan into the body.
fn replace_trace(raw: &mut Vec<u8>, stamp: String) {
    let mut headers = stamp.into_bytes();
    let mut offset = 0;
    let mut skip = false;
    for line in raw.split_inclusive(|b| *b == b'\n') {
        if line == b"\r\n" || line == b"\n" {
            break;
        }
        if !line.starts_with(b" ") && !line.starts_with(b"\t") {
            let name = line
                .split(|b| *b == b':')
                .next()
                .unwrap_or_default()
                .trim_ascii();
            skip = name.eq_ignore_ascii_case(b"Authentication-Results")
                || name.eq_ignore_ascii_case(b"Received-SPF");
        }
        if !skip {
            headers.extend_from_slice(line);
        }
        offset += line.len();
    }
    raw.splice(..offset, headers);
}

pub async fn serve(a: App, mut w: Wire, submission: bool) -> Result<()> {
    let mut user: Option<User> = None;
    let mut hello = String::new();
    let mut sender: Option<String> = None;
    let mut targets = vec![];
    w.say(format!("220 {} ESMTP ZyxMail", a.cfg.hostname))
        .await?;
    loop {
        let cmd = w.read().await?;
        let (verb, arg) = split(&cmd);
        let verb = verb.to_ascii_uppercase();
        if user.as_ref().is_some_and(|u| !a.db.active(u)) {
            return w.say("421 Session revoked").await;
        }
        let reply = match verb.as_str() {
            "QUIT" => return w.say("221 2.0.0 Bye").await,
            "NOOP" => "250 OK",
            "VRFY" => "252 Cannot verify",
            "EHLO" | "HELO" if !arg.is_empty() => {
                hello = arg.to_ascii_lowercase();
                sender = None;
                targets.clear();
                if verb == "EHLO" {
                    w.say(format!(
                        "250-{}\r\n250-PIPELINING\r\n250-SIZE {}\r\n250-8BITMIME",
                        a.cfg.hostname,
                        a.cfg.limit()
                    ))
                    .await?;
                    if w.can_tls(&a) {
                        w.say("250-STARTTLS").await?;
                    }
                    if w.auth() && user.is_none() {
                        w.say("250-AUTH PLAIN LOGIN").await?;
                    }
                }
                "250 OK"
            }
            "RSET" => {
                sender = None;
                targets.clear();
                "250 OK"
            }
            _ if hello.is_empty() => "503 5.5.1 Send EHLO first",
            "STARTTLS" if w.can_tls(&a) && user.is_none() && sender.is_none() => {
                w.say("220 Go ahead").await?;
                w.upgrade(&a).await?;
                hello.clear();
                continue;
            }
            "AUTH" if !w.auth() => "538 5.7.11 Encryption required",
            "AUTH" if user.is_some() || sender.is_some() => "503 Bad sequence",
            "AUTH" => {
                if let Some((e, p)) = auth(&mut w, arg).await? {
                    user = a.login(w.ip, &e, p).await;
                }
                if user.is_some() {
                    "235 2.7.0 Authenticated"
                } else {
                    "535 5.7.8 Authentication failed"
                }
            }
            "MAIL" if submission && user.is_none() => "530 5.7.0 Authentication required",
            "MAIL" if sender.is_some() => "503 Nested MAIL",
            "MAIL" => {
                let Some(from) = path(arg, "FROM:", user.is_none()) else {
                    w.say("501 Invalid reverse path").await?;
                    continue;
                };
                if user.as_ref().is_some_and(|u| !u.owns(&from))
                    || user.is_none() && a.cfg.local(&from)
                {
                    "553 5.7.1 Sender not permitted"
                } else if arg.to_ascii_uppercase().split_whitespace().any(|v| {
                    v.strip_prefix("SIZE=")
                        .and_then(|n| n.parse::<usize>().ok())
                        .is_some_and(|n| n > a.cfg.limit())
                }) {
                    "552 Message too large"
                } else {
                    sender = Some(from);
                    "250 2.1.0 OK"
                }
            }
            "RCPT" if sender.is_some() => {
                let Some(addr) = path(arg, "TO:", false).filter(|s| !s.is_empty()) else {
                    w.say("501 Invalid recipient").await?;
                    continue;
                };
                if targets.len() >= 50 {
                    "452 Too many recipients"
                } else if !a.cfg.local(&addr) && (user.is_none() || !a.cfg.external()) {
                    "550 5.7.1 Relaying denied"
                } else {
                    let recipient = if a.cfg.local(&addr) {
                        a.db.resolve(&addr).map(|u| u.is_some_and(|u| !u.disabled))
                    } else {
                        Ok(true)
                    };
                    match recipient {
                        Err(_) => "451 4.3.0 Delivery failed",
                        Ok(false) => "550 5.1.1 No such user",
                        Ok(true) => {
                            targets.push(addr);
                            "250 2.1.5 OK"
                        }
                    }
                }
            }
            "DATA" if !targets.is_empty() => {
                let from = sender.take().unwrap();
                let to = std::mem::take(&mut targets);
                w.say("354 End data with <CRLF>.<CRLF>").await?;
                let Some(mut raw) = receive(&mut w, a.cfg.limit()).await? else {
                    w.say("552 5.3.4 Message too large").await?;
                    continue;
                };
                let mut stamp = format!(
                    "Received: from [{}] by {} with ESMTP{}{}; {}\r\n",
                    w.ip,
                    a.cfg.hostname,
                    if w.secure { "S" } else { "" },
                    if user.is_some() { "A" } else { "" },
                    chrono::Utc::now().to_rfc2822()
                );
                let source = if let Some(sender) = &user {
                    Delivery::Submission {
                        sender,
                        draft: None,
                    }
                } else if let Some(verifier) = &a.mail_auth.verifier {
                    let assessment = match verifier
                        .check(&a.cfg.hostname, w.ip, &hello, &from, &raw)
                        .await
                    {
                        Ok(result) => result,
                        Err(reply) => {
                            w.say(reply).await?;
                            continue;
                        }
                    };
                    stamp.push_str(&assessment.header);
                    Delivery::Inbound(Some(assessment))
                } else {
                    Delivery::Inbound(None)
                };
                if a.mail_auth.verifier.is_some() {
                    replace_trace(&mut raw, stamp);
                } else {
                    raw.splice(..0, stamp.bytes());
                }
                match a.db.deliver(&a.cfg, source, &from, &to, &raw) {
                    Ok(_) => "250 2.0.0 Delivered or queued",
                    Err(e) if e.downcast_ref::<StoreError>() == Some(&StoreError::Quota) => {
                        "452 4.2.2 Mailbox full"
                    }
                    Err(e) if e.downcast_ref::<StoreError>() == Some(&StoreError::Sender) => {
                        "553 5.7.1 Invalid From"
                    }
                    Err(e) if e.downcast_ref::<StoreError>() == Some(&StoreError::TooLarge) => {
                        "552 Message too large"
                    }
                    Err(_) => {
                        eprintln!("smtp: delivery failed");
                        "451 4.3.0 Delivery failed"
                    }
                }
            }
            "DATA" | "RCPT" | "STARTTLS" => "503 Bad sequence",
            _ => "502 Command not implemented",
        };
        w.say(reply).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::replace_trace;

    #[test]
    fn replace_trace_strips_folded_auth_fields_only_above_the_boundary() {
        let mut fields = b"AUTHENTICATION-results:\r\n\tspf=pass\r\nReceived-SPF: pass\r\n more\r\nARC-Authentication-Results:\r\n\tkeep\r\n\r\nAuthentication-Results:\r\n".to_vec();
        replace_trace(&mut fields, "Received:\r\n".into());
        assert_eq!(fields, b"Received:\r\nARC-Authentication-Results:\r\n\tkeep\r\n\r\nAuthentication-Results:\r\n");
    }
}
