//! Business operations, not individual SQL statements, are the consistency boundary.
//! The local implementation is synchronous; dispatch blocking work off the async executor.
use super::{Change, Delivery, Job, Msg, User};
use anyhow::Result;
use std::fmt;

pub trait MailStore: Send + Sync {
    /// Non-destructive check of the dependencies required to serve traffic.
    fn probe(&self) -> Result<()>;
    fn user(&self, email: &str) -> Result<Option<User>>;
    fn users(&self) -> Result<Vec<User>>;
    fn active(&self, u: &User) -> bool;
    fn resolve(&self, addr: &str) -> Result<Option<User>>;
    fn create(&self, u: User) -> Result<()>;
    fn edit(&self, expected: &User, f: impl FnOnce(&mut User) -> Result<()>) -> Result<()>;
    fn delete_user(&self, u: &User) -> Result<()>;
    fn folder(&self, u: &User, old: &str, new: &str) -> Result<()>;
    fn list(&self, u: &User, folder: Option<&str>) -> Result<Vec<Msg>>;
    fn get(&self, u: &User, id: u32) -> Result<(Msg, Vec<u8>)>;
    fn change(&self, user: &User, ids: &[u32], change: Change<'_>) -> Result<Vec<Msg>>;
    fn append(
        &self,
        user: &User,
        folder: &str,
        flags: u8,
        raw: &[u8],
        replace: Option<u32>,
    ) -> Result<u32>;
    /// Commit submission, all local recipients, quota changes and outbox together.
    /// A successful result is the only point at which SMTP may acknowledge DATA.
    fn deliver(
        &self,
        cfg: &crate::Config,
        source: Delivery<'_>,
        from: &str,
        targets: &[String],
        raw: &[u8],
    ) -> Result<usize>;
}

/// Logical location in a transaction, not a public object name.
#[derive(Clone, Copy)]
pub(super) enum Blob<'a> {
    Message((&'a str, u32)),
    Spool(&'a str),
}

pub(super) trait BlobReader {
    fn read_blob(&self, key: Blob<'_>) -> Result<Vec<u8>>;
}

/// A write transaction owns both the data and its references. A remote adapter must
/// stage durable bytes before publishing a reference, and defer physical deletion.
pub(super) trait BlobStore: BlobReader {
    fn put_blob(&self, key: Blob<'_>, bytes: &[u8]) -> Result<()>;
    fn unlink_blob(&self, key: Blob<'_>) -> Result<()>;
}

pub struct Claim {
    pub(super) job: Job,
    pub(super) fence: String,
}

impl Claim {
    pub fn job(&self) -> &Job {
        &self.job
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Attempt {
    Sent,
    Temporary,
    Permanent,
}

pub enum QueueAction {
    Retry,
    Cancel,
}

pub trait QueueStore: Send + Sync {
    fn jobs(&self) -> Result<Vec<Job>>;
    /// Scans are hints only. Recheck eligibility atomically at acquisition.
    fn claim(&self, id: &str) -> Result<Option<Claim>>;
    fn spool(&self, claim: &Claim) -> Result<Vec<u8>>;
    /// Reject an expired or superseded claim even if the task still exists.
    fn settle(&self, claim: &Claim, result: Attempt) -> Result<()>;
    fn manage(&self, id: &str, action: QueueAction) -> Result<()>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum StoreError {
    Quota,
    Sender,
    TooLarge,
    Busy,
    LeaseLost,
    Unavailable,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Quota => "邮箱空间不足",
            Self::Sender => "发件地址必须属于当前账号",
            Self::TooLarge => "邮件过大",
            Self::Busy => "任务处理中，请稍后重试",
            Self::LeaseLost => "任务租约失效",
            Self::Unavailable => "存储暂不可用",
        })
    }
}
impl std::error::Error for StoreError {}
