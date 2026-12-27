mod format;
use crate::{
    App,
    store::*,
    wire::{Wire, plain, split},
};
use anyhow::{Context, Result, bail, ensure};
use format::*;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt},
    time::{Duration, timeout},
};

struct State {
    user: Option<User>,
    folder: Option<String>,
    readonly: bool,
    known: Vec<(u32, u8)>,
}
fn matches(set: &str, n: u32, last: u32) -> bool {
    let num = |s: &str| {
        if s == "*" {
            last
        } else {
            s.parse().unwrap_or(0)
        }
    };
    set.split(',').any(|range| match range.split_once(':') {
        Some((l, h)) => {
            let (a, b) = (num(l), num(h));
            a > 0 && b > 0 && (a.min(b)..=a.max(b)).contains(&n)
        }
        _ => num(range) == n,
    })
}
fn ids(messages: &[Msg]) -> String {
    messages
        .iter()
        .map(|m| m.uid.to_string())
        .collect::<Vec<_>>()
        .join(",")
}
fn capabilities(w: &Wire, a: &App) -> String {
    let mut caps = "IMAP4rev1 UIDPLUS MOVE IDLE NAMESPACE".to_owned();
    if w.can_tls(a) {
        caps.push_str(" STARTTLS")
    }
    caps.push_str(if w.auth() {
        " AUTH=PLAIN"
    } else {
        " LOGINDISABLED"
    });
    caps
}
async fn sync(w: &mut Wire, s: &mut State, list: &[Msg]) -> Result<()> {
    let mut i = 0;
    let mut old = 0;
    while old < s.known.len() {
        let (id, mask) = s.known[old];
        old += 1;
        if list.get(i).is_none_or(|m| m.uid != id) {
            w.say(format!("* {} EXPUNGE", i + 1)).await?;
            continue;
        }
        if list[i].flags != mask {
            w.say(format!(
                "* {} FETCH (FLAGS ({}))",
                i + 1,
                flags(list[i].flags)
            ))
            .await?
        }
        i += 1;
    }
    if i != list.len() {
        w.say(format!("* {} EXISTS", list.len())).await?;
    }
    s.known = list.iter().map(|m| (m.uid, m.flags)).collect();
    Ok(())
}
fn search(
    keys: &[String],
    m: &Msg,
    seq: usize,
    list: &[Msg],
    a: &App,
    u: &User,
    uid_search: bool,
) -> Result<bool> {
    let mut it = keys.iter();
    while let Some(k) = it.next() {
        let key = k.to_ascii_uppercase();
        let mut value = || it.next().context("missing SEARCH value");
        let result = match key.as_str() {
            "ALL" | "OLD" => true,
            "NEW" | "RECENT" => false,
            "SEEN" | "UNSEEN" => (m.flags & SEEN != 0) == (key == "SEEN"),
            "FLAGGED" | "UNFLAGGED" => (m.flags & STAR != 0) == (key == "FLAGGED"),
            "DELETED" | "UNDELETED" => (m.flags & DELETED != 0) == (key == "DELETED"),
            "ANSWERED" | "UNANSWERED" => (m.flags & ANSWERED != 0) == (key == "ANSWERED"),
            "DRAFT" | "UNDRAFT" => (m.flags & DRAFT != 0) == (key == "DRAFT"),
            "UID" => matches(value()?, m.uid, list.last().map_or(0, |v| v.uid)),
            "LARGER" => m.size > value()?.parse()?,
            "SMALLER" => m.size < value()?.parse()?,
            "CHARSET" => {
                value()?;
                true
            }
            "SINCE" | "BEFORE" | "ON" => {
                let date = chrono::NaiveDate::parse_from_str(value()?, "%d-%b-%Y")?;
                let got = chrono::DateTime::from_timestamp(m.at, 0)
                    .unwrap()
                    .date_naive();
                match key.as_str() {
                    "SINCE" => got >= date,
                    "BEFORE" => got < date,
                    _ => got == date,
                }
            }
            "TEXT" | "BODY" | "HEADER" => {
                let (_, raw) = a.db.get(u, m.uid)?;
                let p = mail_parser::MessageParser::default()
                    .parse(&raw)
                    .context("invalid mail")?;
                if key == "HEADER" {
                    let name = value()?;
                    let query = value()?.to_lowercase();
                    p.headers().all(name.as_str()).any(|h| {
                        String::from_utf8_lossy(h.raw_value())
                            .to_lowercase()
                            .contains(&query)
                    })
                } else {
                    let q = value()?.to_lowercase();
                    p.body_text(0)
                        .is_some_and(|b| b.to_lowercase().contains(&q))
                        || key == "TEXT"
                            && String::from_utf8_lossy(&raw).to_lowercase().contains(&q)
                }
            }
            "FROM" | "TO" | "CC" | "SUBJECT" => {
                let field = match key.as_str() {
                    "FROM" => format!("{} {}", m.name, m.from),
                    "TO" => m.to.clone(),
                    "CC" => m.cc.clone(),
                    _ => m.subject.clone(),
                };
                field.to_lowercase().contains(&value()?.to_lowercase())
            }
            _ if key.starts_with(|c: char| c.is_ascii_digit() || c == '*') => matches(
                k,
                if uid_search { m.uid } else { seq as u32 },
                if uid_search {
                    list.last().map_or(0, |v| v.uid)
                } else {
                    list.len() as u32
                },
            ),
            _ => bail!("unsupported search"),
        };
        if !result {
            return Ok(false);
        }
    }
    Ok(true)
}
async fn command(
    a: &App,
    w: &mut Wire,
    s: &mut State,
    cmd: &str,
    args: &[String],
    uid: bool,
) -> Result<String> {
    let arg = |i| args.get(i).map(String::as_str).context("missing argument");
    let ok = format!("{cmd} completed");
    match cmd {
        "CAPABILITY" => {
            w.say(format!("* CAPABILITY {}", capabilities(w, a)))
                .await?;
            return Ok(ok);
        }
        "NOOP" if s.folder.is_none() => return Ok(ok),
        "STARTTLS" if s.user.is_none() && w.can_tls(a) => return Ok("Begin TLS".into()),
        "LOGIN" | "AUTHENTICATE" if s.user.is_none() && w.auth() => {
            let (email, pass) = if cmd == "LOGIN" {
                (arg(0)?.into(), arg(1)?.into())
            } else {
                ensure!(arg(0)?.eq_ignore_ascii_case("PLAIN"), "unsupported");
                let init = if let Ok(v) = arg(1) {
                    v.into()
                } else {
                    w.say("+ ").await?;
                    w.read().await?
                };
                plain(&init).context("invalid credentials")?
            };
            s.user = Some(
                a.login(w.ip, &email, pass)
                    .await
                    .context("authentication failed")?,
            );
            return Ok(ok);
        }
        _ => {}
    }
    let expected = s.user.as_ref().context("authenticate first")?;
    let u = a.db.user(&expected.email)?.context("unknown user")?;
    u.check(expected)?;
    match cmd {
        "NAMESPACE" => w.say("* NAMESPACE ((\"\" \"/\")) NIL NIL").await?,
        "LIST" | "LSUB" => {
            let pat = format!("{}{}", arg(0)?, arg(1)?);
            if pat.is_empty() {
                w.say(format!("* {cmd} (\\Noselect) \"/\" \"\"")).await?
            }
            for f in &u.folders {
                let name = encode(f);
                if pat == "*"
                    || pat == "%"
                    || name.eq_ignore_ascii_case(&pat)
                    || pat
                        .strip_suffix(['*', '%'])
                        .is_some_and(|p| name.starts_with(p))
                {
                    let flag = match f.as_str() {
                        "Sent" | "Archive" | "Trash" | "Drafts" | "Junk" => format!("\\{f}"),
                        _ => String::new(),
                    };
                    w.say(format!("* {cmd} ({flag}) \"/\" {}", quote(&name)))
                        .await?
                }
            }
        }
        "SELECT" | "EXAMINE" => {
            s.folder = None;
            s.known.clear();
            let f = decode(arg(0)?);
            ensure!(u.folders.contains(&f), "unknown mailbox");
            let list = a.db.list(&u, Some(&f))?;
            s.folder = Some(f);
            s.readonly = cmd == "EXAMINE";
            s.known = list.iter().map(|m| (m.uid, m.flags)).collect();
            w.say(format!(
                "* FLAGS ({})\r\n* {} EXISTS\r\n* 0 RECENT",
                flags(31),
                list.len()
            ))
            .await?;
            if let Some(i) = list.iter().position(|v| v.flags & SEEN == 0) {
                w.say(format!("* OK [UNSEEN {}] First unseen", i + 1))
                    .await?
            }
            w.say(format!("* OK [UIDVALIDITY {}] UIDs valid\r\n* OK [UIDNEXT {}] Next UID\r\n* OK [PERMANENTFLAGS ({})] Flags",u.validity,u.next,if s.readonly{String::new()}else{flags(31)})).await?;
            return Ok(format!(
                "[{}] {ok}",
                if s.readonly {
                    "READ-ONLY"
                } else {
                    "READ-WRITE"
                }
            ));
        }
        "STATUS" => {
            let f = decode(arg(0)?);
            ensure!(u.folders.contains(&f), "unknown mailbox");
            let list = a.db.list(&u, Some(&f))?;
            let mut status = vec![];
            for key in &args[1..] {
                let n = match key.to_ascii_uppercase().as_str() {
                    "MESSAGES" => list.len(),
                    "RECENT" => 0,
                    "UNSEEN" => list.iter().filter(|m| m.flags & SEEN == 0).count(),
                    "UIDNEXT" => u.next as usize,
                    "UIDVALIDITY" => u.validity as usize,
                    _ => continue,
                };
                status.push(format!("{key} {n}"))
            }
            w.say(format!(
                "* STATUS {} ({})",
                quote(arg(0)?),
                status.join(" ")
            ))
            .await?
        }
        "CREATE" => a.db.folder(&u, "", &decode(arg(0)?))?,
        "DELETE" => a.db.folder(&u, &decode(arg(0)?), "")?,
        "RENAME" => a.db.folder(&u, &decode(arg(0)?), &decode(arg(1)?))?,
        "SUBSCRIBE" => ensure!(u.folders.contains(&decode(arg(0)?)), "unknown mailbox"),
        "APPEND" => {
            let f = decode(arg(0)?);
            ensure!(u.folders.contains(&f), "unknown mailbox");
            let n = args
                .last()
                .and_then(|n| {
                    n.strip_prefix('{')?
                        .strip_suffix('}')?
                        .parse::<usize>()
                        .ok()
                })
                .context("missing literal")?;
            ensure!(n <= a.cfg.limit(), "message too large");
            w.say("+ Ready for literal").await?;
            let mut raw = vec![0; n];
            timeout(Duration::from_secs(300), w.stream.read_exact(&mut raw)).await??;
            ensure!(w.read().await?.is_empty(), "invalid literal");
            let id = a.db.append(&u, &f, bits(&args[1..]), &raw, None)?;
            return Ok(format!("[APPENDUID {} {id}] {ok}", u.validity));
        }
        _ => {
            let folder = s.folder.clone().context("select first")?;
            let list = a.db.list(&u, Some(&folder))?;
            sync(w, s, &list).await?;
            let last = list.last().map_or(0, |m| m.uid);
            let number = |i: usize, m: &Msg| if uid { m.uid } else { i as u32 + 1 };
            let selected = |i: usize, m: &Msg| {
                matches(
                    args.first().map_or("*", String::as_str),
                    number(i, m),
                    if uid { last } else { list.len() as u32 },
                )
            };
            match cmd {
                "NOOP" | "CHECK" => {}
                "IDLE" => {
                    w.say("+ idling").await?;
                    loop {
                        match timeout(Duration::from_secs(2), w.stream.fill_buf()).await {
                            Ok(r) => {
                                r?;
                                ensure!(
                                    w.read().await?.eq_ignore_ascii_case("DONE"),
                                    "expected DONE"
                                );
                                break;
                            }
                            Err(_) => {
                                ensure!(a.db.active(&u), "revoked");
                                sync(w, s, &a.db.list(&u, Some(&folder))?).await?;
                            }
                        }
                    }
                }
                "SEARCH" => {
                    let mut result = "* SEARCH".to_string();
                    for (i, m) in list.iter().enumerate() {
                        if search(args, m, i + 1, &list, a, &u, uid)? {
                            result.push_str(&format!(" {}", number(i, m)))
                        }
                    }
                    w.say(result).await?
                }
                "FETCH" => {
                    arg(1)?;
                    let mut keys: Vec<_> =
                        args[1..].iter().map(|s| s.to_ascii_uppercase()).collect();
                    if matches!(keys[0].as_str(), "ALL" | "FAST" | "FULL") {
                        let m = keys[0].clone();
                        keys = tokens("FLAGS INTERNALDATE RFC822.SIZE");
                        if m != "FAST" {
                            keys.push("ENVELOPE".into())
                        }
                        if m == "FULL" {
                            keys.push("BODY".into())
                        }
                    }
                    if uid && !keys.iter().any(|s| s == "UID") {
                        keys.insert(0, "UID".into())
                    }
                    let mark = !s.readonly
                        && keys
                            .iter()
                            .any(|s| s.starts_with("BODY[") || s == "RFC822" || s == "RFC822.TEXT");
                    if mark && !keys.iter().any(|s| s == "FLAGS") {
                        keys.push("FLAGS".into())
                    }
                    for (i, m) in list.iter().enumerate().filter(|(i, m)| selected(*i, m)) {
                        let (mut m, raw) = a.db.get(&u, m.uid)?;
                        if mark && m.flags & SEEN == 0 {
                            a.db.change(
                                &u,
                                &[m.uid],
                                Change::Flags {
                                    set: SEEN,
                                    clear: 0,
                                },
                            )?;
                            m.flags |= SEEN;
                            s.known[i].1 = m.flags;
                        }
                        w.write(&fetch(&m, &raw, &keys, i + 1)?).await?;
                    }
                }
                "STORE" | "COPY" | "MOVE" => {
                    ensure!(!s.readonly || cmd == "COPY", "read only");
                    let mode = arg(1)?.to_ascii_uppercase();
                    let dest = decode(arg(1)?);
                    let from: Vec<_> = list
                        .iter()
                        .enumerate()
                        .filter(|(i, m)| selected(*i, m))
                        .map(|(_, m)| m.clone())
                        .collect();
                    let ids_in = from.iter().map(|m| m.uid).collect::<Vec<_>>();
                    let op = match cmd {
                        "COPY" => Change::Copy(&dest),
                        "MOVE" => Change::Move(&dest),
                        _ => {
                            let mask = bits(&args[2..]);
                            let (set, clear) = match mode.trim_end_matches(".SILENT") {
                                "FLAGS" => (mask, 31),
                                "+FLAGS" => (mask, 0),
                                "-FLAGS" => (0, mask),
                                _ => bail!("invalid STORE"),
                            };
                            Change::Flags { set, clear }
                        }
                    };
                    let msgs = a.db.change(&u, &ids_in, op)?;
                    if cmd == "STORE" {
                        for m in msgs {
                            if let Some(i) = list.iter().position(|v| v.uid == m.uid) {
                                s.known[i].1 = m.flags;
                                if !mode.ends_with(".SILENT") {
                                    w.say(format!(
                                        "* {} FETCH (UID {} FLAGS ({}))",
                                        i + 1,
                                        m.uid,
                                        flags(m.flags)
                                    ))
                                    .await?
                                }
                            }
                        }
                    } else if !msgs.is_empty() {
                        sync(w, s, &a.db.list(&u, Some(&folder))?).await?;
                        return Ok(format!(
                            "[COPYUID {} {} {}] {ok}",
                            u.validity,
                            ids(&from),
                            ids(&msgs)
                        ));
                    }
                }
                "EXPUNGE" | "CLOSE" => {
                    ensure!(!s.readonly || cmd == "CLOSE", "read only");
                    if !s.readonly {
                        let remove: Vec<_> = list
                            .iter()
                            .enumerate()
                            .filter(|(i, m)| m.flags & DELETED != 0 && (!uid || selected(*i, m)))
                            .map(|(_, m)| m.uid)
                            .collect();
                        a.db.change(&u, &remove, Change::Delete)?;
                    }
                    if cmd == "CLOSE" {
                        s.folder = None;
                        s.known.clear()
                    } else {
                        sync(w, s, &a.db.list(&u, Some(&folder))?).await?;
                    }
                }
                _ => bail!("unknown command"),
            }
        }
    }
    Ok(ok)
}
pub async fn serve(a: App, mut w: Wire) -> Result<()> {
    let mut s = State {
        user: None,
        folder: None,
        readonly: false,
        known: vec![],
    };
    w.say(format!(
        "* OK [CAPABILITY {}] ZyxMail ready",
        capabilities(&w, &a)
    ))
    .await?;
    loop {
        let line = w.read().await?;
        let (tag, rest) = split(&line);
        if tag.is_empty() || tag.chars().any(char::is_control) {
            w.say("* BAD Invalid tag").await?;
            continue;
        }
        let (verb, rest) = split(rest);
        let uid = verb.eq_ignore_ascii_case("UID");
        let (verb, rest) = if uid { split(rest) } else { (verb, rest) };
        let cmd = verb.to_ascii_uppercase();
        if cmd == "LOGOUT" {
            return w
                .say(format!("* BYE Logging out\r\n{tag} OK LOGOUT completed"))
                .await;
        }
        if s.user.as_ref().is_some_and(|u| !a.db.active(u)) {
            return w.say("* BYE Session revoked").await;
        }
        match command(&a, &mut w, &mut s, &cmd, &tokens(rest), uid).await {
            Ok(res) => {
                w.say(format!("{tag} OK {res}")).await?;
                if cmd == "STARTTLS" {
                    w.upgrade(&a).await?
                }
            }
            Err(e) if e.is::<std::io::Error>() => return Err(e),
            Err(_) => w.say(format!("{tag} NO Command failed")).await?,
        }
    }
}
