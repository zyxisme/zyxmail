use crate::{
    App,
    store::{Change, MailStore, SEEN, User},
    wire::{Wire, plain, split},
};
use anyhow::Result;
use std::collections::HashSet;
struct Lock(App, String, String);
impl Drop for Lock {
    fn drop(&mut self) {
        if self.0.db.shared() {
            let _ = self.0.db.pop_release(&self.2);
        } else {
            self.0.pop_locks.lock().unwrap().remove(&self.1);
        }
    }
}

pub async fn serve(a: App, mut w: Wire) -> Result<()> {
    w.say("+OK ZyxMail ready").await?;
    let mut email = String::new();
    let mut user: Option<User> = None;
    let mut items = vec![];
    let mut deleted = HashSet::new();
    let mut guard: Option<Lock> = None;
    loop {
        let line = if let Some(lease) = &guard
            && a.db.shared()
        {
            let read = w.read();
            tokio::pin!(read);
            let line = loop {
                tokio::select! {
                    result=&mut read=>break result?,
                    _=tokio::time::sleep(std::time::Duration::from_secs(30))=>a.db.pop_renew(&lease.2)?,
                }
            };
            a.db.pop_renew(&lease.2)?;
            line
        } else {
            w.read().await?
        };
        let (cmd, arg) = split(&line);
        let cmd = cmd.to_ascii_uppercase();
        if user.as_ref().is_some_and(|u| !a.db.active(u)) {
            return w.say("-ERR Session revoked").await;
        }
        match cmd.as_str() {
            "CAPA" => {
                w.say("+OK Capabilities\r\nTOP\r\nUIDL\r\nRESP-CODES\r\nPIPELINING")
                    .await?;
                if user.is_none() {
                    if w.can_tls(&a) {
                        w.say("STLS").await?;
                    }
                    if w.auth() {
                        w.say("USER\r\nSASL PLAIN").await?;
                    }
                }
                w.say(".").await?;
                continue;
            }
            "QUIT" => {
                if let Some(u) = user {
                    a.db.pop_change(
                        &guard.as_ref().ok_or(crate::store::StoreError::LeaseLost)?.2,
                        &u,
                        &deleted.into_iter().collect::<Vec<_>>(),
                        Change::Delete,
                    )?;
                }
                return w.say("+OK Bye").await;
            }
            "NOOP" => {
                w.say("+OK").await?;
                continue;
            }
            "STLS" if w.can_tls(&a) && user.is_none() => {
                w.say("+OK Begin TLS").await?;
                w.upgrade(&a).await?;
                email.clear();
                continue;
            }
            _ => {}
        }
        let Some(u) = &user else {
            if !w.auth() {
                w.say("-ERR TLS required").await?;
                continue;
            }
            let (login, pw) = match cmd.as_str() {
                "USER" => {
                    email = arg.to_string();
                    w.say("+OK").await?;
                    continue;
                }
                "PASS" if !email.is_empty() => (
                    email.clone(),
                    line.split_once(' ').map(|v| v.1).unwrap_or("").into(),
                ),
                "AUTH" if split(arg).0.eq_ignore_ascii_case("PLAIN") => {
                    let init = split(arg).1;
                    let p = if init.is_empty() {
                        w.say("+ ").await?;
                        w.read().await?
                    } else {
                        init.into()
                    };
                    plain(&p).unwrap_or_default()
                }
                _ => {
                    w.say("-ERR Authenticate first").await?;
                    continue;
                }
            };
            if let Some(v) = a.login(w.ip, &login, pw).await {
                let lease = a.db.pop_acquire(&v);
                if lease.is_err()
                    || (!a.db.shared() && !a.pop_locks.lock().unwrap().insert(v.email.clone()))
                {
                    w.say("-ERR [IN-USE] Locked").await?;
                    continue;
                }
                guard = Some(Lock(a.clone(), v.email.clone(), lease?));
                items = a.db.list(&v, Some("INBOX"))?;
                user = Some(v);
                w.say("+OK Mailbox ready").await?;
            } else {
                w.say("-ERR [AUTH] Authentication failed").await?
            }
            continue;
        };
        let visible = items
            .iter()
            .enumerate()
            .filter(|(_, m)| !deleted.contains(&m.uid));
        let summary = |m: &crate::store::Msg| {
            if cmd == "UIDL" {
                format!("{}-{}", u.validity, m.uid)
            } else {
                m.size.to_string()
            }
        };
        match cmd.as_str() {
            "STAT" => {
                w.say(format!(
                    "+OK {} {}",
                    visible.clone().count(),
                    visible.map(|(_, m)| m.size).sum::<u64>()
                ))
                .await?
            }
            "RSET" => {
                deleted.clear();
                w.say("+OK").await?;
            }
            "LIST" | "UIDL" if arg.is_empty() => {
                w.say("+OK Listing").await?;
                for (i, m) in visible {
                    w.say(format!("{} {}", i + 1, summary(m))).await?;
                }
                w.say(".").await?;
            }
            "LIST" | "UIDL" | "DELE" | "RETR" | "TOP" => {
                let (num, n) = split(arg);
                let id = num.parse::<usize>().unwrap_or(0);
                let Some(m) = items
                    .get(id.wrapping_sub(1))
                    .filter(|m| !deleted.contains(&m.uid))
                else {
                    w.say("-ERR No such message").await?;
                    continue;
                };
                match cmd.as_str() {
                    "DELE" => {
                        deleted.insert(m.uid);
                        w.say("+OK").await?;
                    }
                    "RETR" | "TOP" => {
                        let Ok((_, raw)) = a.db.get(u, m.uid) else {
                            w.say("-ERR Gone").await?;
                            continue;
                        };
                        let data = if cmd == "TOP" {
                            let Ok(count) = n.parse::<usize>() else {
                                w.say("-ERR Invalid line count").await?;
                                continue;
                            };
                            let start = raw
                                .windows(4)
                                .position(|v| v == b"\r\n\r\n")
                                .map(|p| p + 4)
                                .unwrap_or(raw.len());
                            let len = raw[start..]
                                .split_inclusive(|b| *b == b'\n')
                                .take(count)
                                .map(|line| line.len())
                                .sum::<usize>();
                            &raw[..start + len]
                        } else {
                            a.db.pop_change(
                                &guard.as_ref().ok_or(crate::store::StoreError::LeaseLost)?.2,
                                u,
                                &[m.uid],
                                Change::Flags {
                                    set: SEEN,
                                    clear: 0,
                                },
                            )?;
                            &raw[..]
                        };
                        w.say(format!("+OK {} octets", data.len())).await?;
                        w.data(data).await?;
                    }
                    _ => w.say(format!("+OK {id} {}", summary(m))).await?,
                }
            }
            _ => w.say("-ERR Unknown command").await?,
        }
    }
}
