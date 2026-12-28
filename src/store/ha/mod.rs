use super::*;
use crate::Config;
use anyhow::bail;
use object_store::{ObjectStore, aws::AmazonS3Builder};
use r2d2_postgres::{
    PostgresConnectionManager,
    postgres::{self, GenericClient, NoTls, Row, Transaction},
};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, sync::Arc, time::Duration};
use uuid::Uuid;

mod accounts;
mod blobs;
mod coordination;
mod messages;
mod migration;
mod queue;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HaConfig {
    socket_dir: PathBuf,
    port: u16,
    database: String,
    role: String,
    pool_size: u32,
    endpoint: String,
    bucket: String,
    region: String,
}

impl HaConfig {
    fn validate(&self) -> Result<()> {
        let url = url::Url::parse(&self.endpoint)?;
        ensure!(
            self.socket_dir.is_absolute()
                && self.port != 0
                && (2..=64).contains(&self.pool_size)
                && [&self.database, &self.role, &self.bucket, &self.region]
                    .iter()
                    .all(|v| !v.is_empty() && !v.chars().any(char::is_control))
                && self
                    .bucket
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && url.scheme() == "https"
                && url.has_host()
                && url.path() == "/"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "invalid storage settings"
        );
        Ok(())
    }
}

type Manager = PostgresConnectionManager<NoTls>;
type Connection = r2d2::PooledConnection<Manager>;

pub struct Remote {
    pool: Option<r2d2::Pool<Manager>>,
    objects: Arc<dyn ObjectStore>,
    runtime: tokio::runtime::Handle,
}

// Closing the last synchronous postgres client drives its own Tokio runtime.
impl Drop for Remote {
    fn drop(&mut self) {
        let pool = self.pool.take();
        tokio::task::block_in_place(|| drop(pool));
    }
}

impl Remote {
    fn connect(c: &HaConfig, objects: Arc<dyn ObjectStore>) -> Result<Self> {
        c.validate()?;
        let mut pg = postgres::Config::new();
        pg.host_path(&c.socket_dir).port(c.port).dbname(&c.database).user(&c.role)
            .connect_timeout(Duration::from_secs(3))
            .target_session_attrs(postgres::config::TargetSessionAttrs::ReadWrite)
            .options("-c search_path=pg_catalog,mail -c lock_timeout=3000 -c statement_timeout=15000 -c idle_in_transaction_session_timeout=60000");
        let pool = r2d2::Pool::builder()
            .max_size(c.pool_size)
            .min_idle(Some(1))
            .connection_timeout(Duration::from_secs(5))
            .error_handler(Box::new(r2d2::NopErrorHandler))
            .build(Manager::new(pg, NoTls))?;
        Ok(Self {
            pool: Some(pool),
            objects,
            runtime: tokio::runtime::Handle::current(),
        })
    }

    fn open(c: &HaConfig) -> Result<Self> {
        let s3 = blobs::builder(c)
            .with_access_key_id(std::env::var("AWS_ACCESS_KEY_ID")?)
            .with_secret_access_key(std::env::var("AWS_SECRET_ACCESS_KEY")?);
        let s3 = match std::env::var("AWS_SESSION_TOKEN") {
            Ok(v) => s3.with_token(v),
            Err(std::env::VarError::NotPresent) => s3,
            Err(e) => return Err(e.into()),
        };
        Self::connect(c, Arc::new(s3.build()?))
    }

    fn conn(&self) -> Result<Connection> {
        Ok(self.pool.as_ref().context(StoreError::Unavailable)?.get()?)
    }

    fn probe(&self) -> Result<()> {
        {
            let mut c = self.conn()?;
            let mut tx = c.transaction()?;
            tx.batch_execute(
                "SET TRANSACTION ISOLATION LEVEL READ COMMITTED;
                SELECT 1 FROM accounts,account_names,mailboxes,mailbox_messages,mailbox_events,
                    message_blobs,delivery_jobs,delivery_attempts,deliveries,
                    sessions,login_limits,pop_leases LIMIT 0",
            )?;
            ensure!(
                !tx.query_one("SELECT pg_is_in_recovery() OR current_setting('transaction_read_only')::boolean", &[])?
                    .get::<_, bool>(0),
                StoreError::Unavailable
            );
            tx.rollback()?;
        }
        self.check_objects()
    }
}

// The legacy synchronous contracts are called from a multithread Tokio server.
// Hand off its scheduler core before any pool wait, database call or S3 I/O.
fn blocking<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    tokio::task::block_in_place(f).map_err(|e| {
        if e.is::<StoreError>() {
            e
        } else {
            StoreError::Unavailable.into()
        }
    })
}

pub enum Backend {
    Local(Store),
    Shared(Remote),
}

impl Backend {
    pub fn open(cfg: &Config) -> Result<Self> {
        match &cfg.ha {
            None => Ok(Self::Local(Store::open(&cfg.data_dir)?)),
            Some(c) => blocking(|| {
                let db = Remote::open(c)?;
                db.probe()?;
                Ok(Self::Shared(db))
            }),
        }
    }

    pub fn maintenance(&self, cfg: &Config, action: &str) -> Result<()> {
        let Self::Shared(db) = self else {
            bail!("shared backend required")
        };
        blocking(|| match action {
            "ha-import" => db.import(&cfg.data_dir),
            "ha-verify" => db.verify(&cfg.data_dir),
            "ha-export" => db.export(&cfg.data_dir),
            "ha-gc" => db.collect().map(|_| ()),
            "ha-check" => db.probe(),
            _ => bail!("unsupported maintenance operation"),
        })
    }
}

macro_rules! forward {
    ($($name:ident($($arg:ident : $ty:ty),*) -> $ret:ty;)+) => {
        $(fn $name(&self,$($arg:$ty),*)->Result<$ret>{
            match self {
                Self::Local(s)=>s.$name($($arg),*),
                Self::Shared(s)=>blocking(||s.$name($($arg),*)),
            }
        })+
    }
}

impl MailStore for Backend {
    fn active(&self, u: &User) -> bool {
        self.user(&u.email)
            .ok()
            .flatten()
            .is_some_and(|v| v.check(u).is_ok())
    }
    forward! {
        probe()->();
        user(email:&str)->Option<User>;
        users()->Vec<User>;
        resolve(addr:&str)->Option<User>;
        create(u:User)->();
        edit(expected:&User,f:impl FnOnce(&mut User)->Result<()>)->();
        delete_user(u:&User)->();
        folder(u:&User,old:&str,new:&str)->();
        list(u:&User,folder:Option<&str>)->Vec<Msg>;
        get(u:&User,id:u32)->(Msg,Vec<u8>);
        change(u:&User,ids:&[u32],change:Change<'_>)->Vec<Msg>;
        append(u:&User,folder:&str,flags:u8,raw:&[u8],replace:Option<u32>)->u32;
        deliver(cfg:&Config,source:Delivery<'_>,from:&str,targets:&[String],raw:&[u8])->usize;
    }
}
impl QueueStore for Backend {
    forward! {
        jobs()->Vec<Job>;
        claim(id:&str)->Option<Claim>;
        spool(claim:&Claim)->Vec<u8>;
        settle(claim:&Claim,result:Attempt)->();
        manage(id:&str,action:QueueAction)->();
    }
}

#[cfg(test)]
mod tests;
