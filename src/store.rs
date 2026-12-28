// The account row, mailbox headers, original RFC 5322 bytes and outbound jobs
// always change in the same redb write transaction. UIDs are per account and
// never recycled, including across moves between folders.
mod blobs;
mod contracts;
mod ha;
pub use ha::{Backend, HaConfig};
mod queue;
#[cfg(test)]
mod tests;

use crate::{
    MIB, mail,
    mailauth::{Assessment, Summary},
    now, token,
};
use anyhow::{Context, Result, ensure};
pub use contracts::{Attempt, Claim, MailStore, QueueAction, QueueStore, StoreError};
use contracts::{Blob, BlobReader, BlobStore};
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition, WriteTransaction};
use serde::{Deserialize, Serialize};
use serde_json::{from_slice, to_vec};
use std::{collections::BTreeSet, fs, path::Path};

const USERS: TableDefinition<&str, &[u8]> = TableDefinition::new("accounts");
const META: TableDefinition<(&str, u32), &[u8]> = TableDefinition::new("headers");
const RAW: TableDefinition<(&str, u32), &[u8]> = TableDefinition::new("messages");
const QUEUE: TableDefinition<&str, &[u8]> = TableDefinition::new("queue");
const SPOOL: TableDefinition<&str, &[u8]> = TableDefinition::new("spool");

pub const FOLDERS: [&str; 6] = ["INBOX", "Sent", "Drafts", "Archive", "Junk", "Trash"];
pub const SEEN: u8 = 1;
pub const STAR: u8 = 2;
pub const DELETED: u8 = 4;
pub const ANSWERED: u8 = 8;
pub const DRAFT: u8 = 16;
#[derive(Serialize, Deserialize, Clone)]
pub struct User {
    pub email: String,
    pub name: String,
    pub hash: String,
    pub admin: bool,
    pub disabled: bool,
    pub quota_mb: u64,
    pub used: u64,
    pub count: u32,
    pub folders: BTreeSet<String>,
    pub aliases: Vec<String>,
    pub next: u32,
    pub validity: u32,
    pub version: String,
}
impl User {
    pub fn new(email: String, name: String, hash: String, admin: bool, quota_mb: u64) -> Self {
        Self {
            email,
            name,
            hash,
            admin,
            disabled: false,
            quota_mb,
            used: 0,
            count: 0,
            folders: FOLDERS.map(str::to_string).into(),
            aliases: vec![],
            next: 1,
            validity: getrandom::u32().unwrap().max(1),
            version: token(),
        }
    }
    pub fn owns(&self, addr: &str) -> bool {
        addr == self.email || self.aliases.iter().any(|a| a == addr)
    }
    pub fn check(&self, expected: &User) -> Result<()> {
        ensure!(
            !self.disabled && self.version == expected.version,
            "会话已失效"
        );
        Ok(())
    }
}
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Msg {
    pub uid: u32,
    pub folder: String,
    pub flags: u8,
    pub size: u64,
    pub at: i64,
    pub from: String,
    pub name: String,
    pub to: String,
    pub cc: String,
    pub subject: String,
    pub preview: String,
    pub attachments: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<Summary>,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Job {
    pub id: String,
    pub from: String,
    pub to: String,
    pub created: i64,
    pub tries: u32,
    pub next: i64,
    pub error: String,
}
pub enum Change<'a> {
    Flags { set: u8, clear: u8 },
    Move(&'a str),
    Copy(&'a str),
    Delete,
}
pub enum Delivery<'a> {
    Inbound(Option<Assessment>),
    Submission {
        sender: &'a User,
        draft: Option<u32>,
    },
}
const DATABASE_FILE: &str = "zyxmail.redb";
pub struct Store(Database);

fn row(tx: &WriteTransaction, email: &str) -> Result<User> {
    let t = tx.open_table(USERS)?;
    Ok(from_slice(t.get(email)?.context("账号不存在")?.value())?)
}
fn save(tx: &WriteTransaction, u: &User) -> Result<()> {
    tx.open_table(USERS)?
        .insert(u.email.as_str(), to_vec(u)?.as_slice())?;
    Ok(())
}
fn add(tx: &WriteTransaction, u: &mut User, mut msg: Msg, raw: &[u8]) -> Result<u32> {
    ensure!(
        !u.disabled && u.folders.contains(&msg.folder),
        "用户或文件夹不可用"
    );
    ensure!(u.used + msg.size <= u.quota_mb * MIB, StoreError::Quota);
    u.used += msg.size;
    u.count += 1;
    msg.uid = u.next;
    u.next = u.next.checked_add(1).context("UID exhausted")?;
    let k = (u.email.as_str(), msg.uid);
    tx.open_table(META)?.insert(k, to_vec(&msg)?.as_slice())?;
    tx.put_blob(Blob::Message(k), raw)?;
    Ok(msg.uid)
}
fn remove(tx: &WriteTransaction, u: &mut User, id: u32) -> Result<()> {
    let k = (u.email.as_str(), id);
    if let Some(data) = tx.open_table(META)?.remove(k)? {
        let m: Msg = from_slice(data.value())?;
        u.used -= m.size;
        u.count -= 1;
        tx.unlink_blob(Blob::Message(k))?;
    }
    Ok(())
}
fn validate_fields(u: &User) -> Result<()> {
    ensure!(mail::valid(&u.email), "地址无效");
    ensure!(
        (1..=1_000_000).contains(&u.quota_mb) && u.used <= u.quota_mb * MIB,
        "配额过小或超出范围"
    );
    ensure!(
        u.name.len() <= 120 && !u.name.chars().any(char::is_control),
        "名称无效"
    );
    ensure!(
        u.aliases.len() <= 32 && !u.aliases.contains(&u.email),
        "别名无效"
    );
    let mut aliases = BTreeSet::new();
    for alias in &u.aliases {
        ensure!(
            mail::valid(alias) && alias == &alias.to_ascii_lowercase() && aliases.insert(alias),
            "别名无效"
        );
    }
    Ok(())
}
fn validate(tx: &WriteTransaction, u: &User) -> Result<()> {
    validate_fields(u)?;
    for r in tx.open_table(USERS)?.iter()? {
        let (_, v) = r?;
        let other: User = from_slice(v.value())?;
        if other.email != u.email {
            ensure!(
                !other.owns(&u.email) && !u.aliases.iter().any(|a| other.owns(a)),
                "地址或别名已占用"
            );
        }
    }
    Ok(())
}
impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        if !dir.exists() {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        let db = Database::create(dir.join(DATABASE_FILE))?;
        let tx = db.begin_write()?;
        tx.open_table(USERS)?;
        tx.open_table(META)?;
        tx.open_table(RAW)?;
        tx.open_table(QUEUE)?;
        tx.open_table(SPOOL)?;
        tx.open_table(queue::LEASES)?;
        tx.commit()?;
        Ok(Self(db))
    }
    fn check_tables(&self) -> Result<()> {
        // Check all required tables without creating or changing any of them.
        let tx = self.0.begin_read()?;
        tx.open_table(USERS)?;
        tx.open_table(META)?;
        tx.open_table(RAW)?;
        tx.open_table(QUEUE)?;
        tx.open_table(SPOOL)?;
        tx.open_table(queue::LEASES)?;
        drop(tx);
        self.0.begin_write()?.abort()?;
        Ok(())
    }
    fn drop_draft(&self, tx: &WriteTransaction, u: &mut User, id: u32) -> Result<()> {
        ensure!(self.get(u, id)?.0.folder == "Drafts", "草稿不存在");
        remove(tx, u, id)
    }
}

fn read_users(db: &impl ReadableDatabase) -> Result<Vec<User>> {
    db.begin_read()?
        .open_table(USERS)?
        .iter()?
        .map(|r| Ok(from_slice(r?.1.value())?))
        .collect()
}

fn read_user(db: &impl ReadableDatabase, email: &str) -> Result<Option<User>> {
    let t = db.begin_read()?.open_table(USERS)?;
    Ok(t.get(email)?.map(|v| from_slice(v.value())).transpose()?)
}

fn read_list(db: &impl ReadableDatabase, u: &User, folder: Option<&str>) -> Result<Vec<Msg>> {
    let e = u.email.as_str();
    let t = db.begin_read()?.open_table(META)?;
    let mut out = vec![];
    for entry in t.range((e, 0)..=(e, u32::MAX))? {
        let m: Msg = from_slice(entry?.1.value())?;
        if folder.is_none_or(|s| s == m.folder) {
            out.push(m)
        }
    }
    Ok(out)
}

fn read_get(db: &impl ReadableDatabase, u: &User, id: u32) -> Result<(Msg, Vec<u8>)> {
    let tx = db.begin_read()?;
    let k = (u.email.as_str(), id);
    let mt = tx.open_table(META)?;
    let m = mt.get(k)?.context("找不到邮件")?;
    let raw = tx.read_blob(Blob::Message(k))?;
    Ok((from_slice(m.value())?, raw))
}

fn read_jobs(db: &impl ReadableDatabase) -> Result<Vec<Job>> {
    db.begin_read()?
        .open_table(QUEUE)?
        .iter()?
        .map(|r| Ok(from_slice(r?.1.value())?))
        .collect()
}

impl MailStore for Store {
    fn probe(&self) -> Result<()> {
        self.check_tables()
            .map_err(|_| StoreError::Unavailable.into())
    }
    fn user(&self, email: &str) -> Result<Option<User>> {
        read_user(&self.0, email)
    }
    fn users(&self) -> Result<Vec<User>> {
        read_users(&self.0)
    }
    fn active(&self, u: &User) -> bool {
        self.user(&u.email)
            .ok()
            .flatten()
            .is_some_and(|a| a.check(u).is_ok())
    }
    fn resolve(&self, addr: &str) -> Result<Option<User>> {
        if let Some(u) = self.user(addr)? {
            return Ok(Some(u));
        }
        let users = self.users()?;
        if let Some(u) = users.iter().find(|u| u.owns(addr)) {
            return Ok(Some(u.clone()));
        }
        if let Some((local, d)) = addr.split_once('@')
            && let Some((base, _)) = local.split_once('+')
        {
            let a = format!("{base}@{d}");
            return Ok(users.into_iter().find(|u| u.owns(&a)));
        }
        Ok(None)
    }
    fn create(&self, u: User) -> Result<()> {
        let tx = self.0.begin_write()?;
        ensure!(
            tx.open_table(USERS)?.get(u.email.as_str())?.is_none(),
            "账号已存在"
        );
        validate(&tx, &u)?;
        save(&tx, &u)?;
        Ok(tx.commit()?)
    }
    fn edit(&self, expected: &User, f: impl FnOnce(&mut User) -> Result<()>) -> Result<()> {
        let tx = self.0.begin_write()?;
        let mut u = row(&tx, &expected.email)?;
        ensure!(expected.version == u.version, "账号信息已更新，请刷新");
        f(&mut u)?;
        validate(&tx, &u)?;
        if expected.admin && !expected.disabled && (!u.admin || u.disabled) {
            ensure!(
                self.users()?
                    .iter()
                    .any(|v| v.email != u.email && v.admin && !v.disabled),
                "必须保留一个管理员"
            );
        }
        save(&tx, &u)?;
        Ok(tx.commit()?)
    }
    fn delete_user(&self, u: &User) -> Result<()> {
        let tx = self.0.begin_write()?;
        let mut current = row(&tx, &u.email)?;
        ensure!(
            current.disabled && current.version == u.version,
            "请先停用该账户"
        );
        for m in self.list(u, None)? {
            remove(&tx, &mut current, m.uid)?;
        }
        for j in self.jobs()? {
            if u.owns(&j.from) {
                queue::cancel(&tx, &j.id)?;
            }
        }
        tx.open_table(USERS)?.remove(u.email.as_str())?;
        Ok(tx.commit()?)
    }
    fn folder(&self, u: &User, old: &str, new: &str) -> Result<()> {
        let tx = self.0.begin_write()?;
        let mut cur = row(&tx, &u.email)?;
        cur.check(u)?;
        if !new.is_empty() {
            ensure!(
                new.len() <= 100
                    && new.trim() == new
                    && !new.chars().any(char::is_control)
                    && !new.contains(['*', '%'])
                    && !cur.folders.iter().any(|s| s.eq_ignore_ascii_case(new))
                    && cur.folders.len() < 200,
                "文件夹名称无效或已存在"
            );
            cur.folders.insert(new.into());
        }
        if !old.is_empty() {
            ensure!(
                !FOLDERS.contains(&old) && cur.folders.remove(old),
                "不能修改系统文件夹"
            );
            let messages = self.list(u, Some(old))?;
            ensure!(!new.is_empty() || messages.is_empty(), "请先清空文件夹");
            for mut m in messages {
                m.folder = new.into();
                tx.open_table(META)?
                    .insert((u.email.as_str(), m.uid), to_vec(&m)?.as_slice())?;
            }
        }
        save(&tx, &cur)?;
        Ok(tx.commit()?)
    }
    fn list(&self, u: &User, folder: Option<&str>) -> Result<Vec<Msg>> {
        read_list(&self.0, u, folder)
    }
    fn get(&self, u: &User, id: u32) -> Result<(Msg, Vec<u8>)> {
        read_get(&self.0, u, id)
    }
    fn change(&self, user: &User, ids: &[u32], change: Change<'_>) -> Result<Vec<Msg>> {
        let tx = self.0.begin_write()?;
        let mut u = row(&tx, &user.email)?;
        u.check(user)?;
        if let Change::Move(dest) | Change::Copy(dest) = &change {
            ensure!(u.folders.contains(*dest), "目标文件夹不存在");
        }
        let mut out = vec![];
        for &id in ids {
            let k = (user.email.as_str(), id);
            let mut m: Msg = {
                let t = tx.open_table(META)?;
                let Some(v) = t.get(k)? else { continue };
                from_slice(v.value())?
            };
            match change {
                Change::Flags { set, clear } => {
                    m.flags = (m.flags & !clear) | set;
                    tx.open_table(META)?.insert(k, to_vec(&m)?.as_slice())?;
                }
                Change::Copy(dest) | Change::Move(dest) => {
                    let raw = tx.read_blob(Blob::Message(k))?;
                    if matches!(change, Change::Move(_)) {
                        remove(&tx, &mut u, id)?
                    }
                    m.folder = dest.into();
                    m.uid = add(&tx, &mut u, m.clone(), &raw)?;
                }
                Change::Delete => remove(&tx, &mut u, id)?,
            }
            out.push(m)
        }
        save(&tx, &u)?;
        tx.commit()?;
        Ok(out)
    }
    fn append(
        &self,
        user: &User,
        folder: &str,
        flags: u8,
        raw: &[u8],
        replace: Option<u32>,
    ) -> Result<u32> {
        let mut m = mail::parse(raw, false)?;
        m.folder = folder.into();
        m.flags = flags;
        let tx = self.0.begin_write()?;
        let mut u = row(&tx, &user.email)?;
        u.check(user)?;
        if let Some(id) = replace {
            self.drop_draft(&tx, &mut u, id)?;
        }
        let id = add(&tx, &mut u, m, raw)?;
        save(&tx, &u)?;
        tx.commit()?;
        Ok(id)
    }
    fn deliver(
        &self,
        cfg: &crate::Config,
        source: Delivery<'_>,
        from: &str,
        targets: &[String],
        raw: &[u8],
    ) -> Result<usize> {
        ensure!(
            !targets.is_empty() && targets.len() <= 50,
            "收件人数应为 1–50 人"
        );
        // SMTP already limited DATA before verification. The extra local
        // Authentication-Results field must not count against the sender.
        let auth_size = match &source {
            Delivery::Inbound(Some(check)) => check.header.len(),
            _ => 0,
        };
        ensure!(raw.len() <= cfg.limit() + auth_size, StoreError::TooLarge);
        let submission = matches!(source, Delivery::Submission { .. });
        let mut msg = mail::parse(raw, submission)?;
        let tx = self.0.begin_write()?;
        if let Delivery::Submission { sender: s, draft } = source {
            let mut u = row(&tx, &s.email)?;
            u.check(s)?;
            ensure!(u.owns(from) && u.owns(&msg.from), StoreError::Sender);
            if let Some(id) = draft {
                self.drop_draft(&tx, &mut u, id)?;
            }
            msg.folder = "Sent".into();
            msg.flags = SEEN;
            add(&tx, &mut u, msg.clone(), raw)?;
            save(&tx, &u)?;
        }
        msg.flags = 0;
        msg.folder = "INBOX".into();
        if let Delivery::Inbound(Some(check)) = source {
            msg.auth = Some(check.summary);
            if check.junk {
                msg.folder = "Junk".into();
            }
        }
        let mut recipients = BTreeSet::new();
        let mut queued = 0;
        for addr in targets {
            ensure!(mail::valid(addr), "无效地址: {addr}");
            if cfg.local(addr) {
                let dest = self
                    .resolve(addr)?
                    .context(format!("收件人不存在: {addr}"))?;
                if !recipients.insert(dest.email.clone()) {
                    continue;
                }
                let mut u = row(&tx, &dest.email)?;
                add(&tx, &mut u, msg.clone(), raw)?;
                save(&tx, &u)?;
            } else {
                ensure!(submission && cfg.external(), "尚未启用外发，请联系管理员");
                if !recipients.insert(addr.clone()) {
                    continue;
                }
                let j = Job {
                    id: token(),
                    from: from.into(),
                    to: addr.clone(),
                    created: now(),
                    tries: 0,
                    next: now(),
                    error: String::new(),
                };
                tx.open_table(QUEUE)?
                    .insert(j.id.as_str(), to_vec(&j)?.as_slice())?;
                tx.put_blob(Blob::Spool(&j.id), raw)?;
                queued += 1;
            }
        }
        tx.commit()?;
        Ok(queued)
    }
}
