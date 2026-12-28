use super::{
    Attempt, Blob, BlobReader, BlobStore, Claim, Job, QUEUE, QueueAction, QueueStore, Store,
    StoreError, now, token,
};
use anyhow::{Context, Result, ensure};
use redb::{ReadableDatabase, ReadableTable, TableDefinition, WriteTransaction};
use serde::{Deserialize, Serialize};
use serde_json::{from_slice, to_vec};

// Keep lease ownership out of Job: old records remain readable and the management
// API never serializes a worker's fence. Keep the attempt timeout below the TTL.
pub(super) const LEASES: TableDefinition<&str, &[u8]> = TableDefinition::new("queue_leases");
pub(super) const LEASE_SECONDS: i64 = 150;

#[derive(Serialize, Deserialize)]
struct Lease {
    fence: String,
    until: i64,
}

impl Lease {
    fn check(lease: Option<&Self>, claim: &Claim) -> Result<()> {
        ensure!(
            lease.is_some_and(|l| l.until > now() && l.fence == claim.fence),
            StoreError::LeaseLost
        );
        Ok(())
    }
}

fn lease(tx: &WriteTransaction, id: &str) -> Result<Option<Lease>> {
    Ok(tx
        .open_table(LEASES)?
        .get(id)?
        .map(|v| from_slice(v.value()))
        .transpose()?)
}

fn job(tx: &WriteTransaction, id: &str) -> Result<Option<Job>> {
    Ok(tx
        .open_table(QUEUE)?
        .get(id)?
        .map(|v| from_slice(v.value()))
        .transpose()?)
}

fn remove(tx: &WriteTransaction, id: &str) -> Result<()> {
    tx.open_table(QUEUE)?.remove(id)?.context("队列项不存在")?;
    tx.unlink_blob(Blob::Spool(id))?;
    tx.open_table(LEASES)?.remove(id)?;
    Ok(())
}

pub(super) fn cancel(tx: &WriteTransaction, id: &str) -> Result<()> {
    ensure!(
        lease(tx, id)?.is_none_or(|l| l.until <= now()),
        StoreError::Busy
    );
    remove(tx, id)
}

impl QueueStore for Store {
    fn jobs(&self) -> Result<Vec<Job>> {
        super::read_jobs(&self.0)
    }

    fn claim(&self, id: &str) -> Result<Option<Claim>> {
        let tx = self.0.begin_write()?;
        let Some(job) = job(&tx, id)? else {
            return Ok(None);
        };
        let t = now();
        if job.next <= 0 || job.next > t || lease(&tx, id)?.is_some_and(|l| l.until > t) {
            return Ok(None);
        }
        let lease = Lease {
            fence: token(),
            until: t + LEASE_SECONDS,
        };
        tx.open_table(LEASES)?
            .insert(id, to_vec(&lease)?.as_slice())?;
        tx.commit()?;
        Ok(Some(Claim {
            job,
            fence: lease.fence,
        }))
    }

    fn spool(&self, claim: &Claim) -> Result<Vec<u8>> {
        let tx = self.0.begin_read()?;
        let id = claim.job.id.as_str();
        let lease = tx
            .open_table(LEASES)?
            .get(id)?
            .map(|v| from_slice(v.value()))
            .transpose()?;
        Lease::check(lease.as_ref(), claim)?;
        tx.read_blob(Blob::Spool(id))
    }

    fn settle(&self, claim: &Claim, result: Attempt) -> Result<()> {
        let tx = self.0.begin_write()?;
        let id = claim.job.id.as_str();
        Lease::check(lease(&tx, id)?.as_ref(), claim)?;
        if result == Attempt::Sent {
            remove(&tx, id)?;
        } else {
            let mut j = job(&tx, id)?.context(StoreError::LeaseLost)?;
            j.tries = j.tries.saturating_add(1);
            j.error = failure(result);
            j.next = if j.tries >= 12 || result == Attempt::Permanent {
                0
            } else {
                now() + (60_i64 << j.tries.min(7))
            };
            tx.open_table(QUEUE)?.insert(id, to_vec(&j)?.as_slice())?;
            tx.open_table(LEASES)?.remove(id)?;
        }
        Ok(tx.commit()?)
    }

    fn manage(&self, id: &str, action: QueueAction) -> Result<()> {
        let tx = self.0.begin_write()?;
        match action {
            QueueAction::Cancel => cancel(&tx, id)?,
            QueueAction::Retry => {
                ensure!(
                    lease(&tx, id)?.is_none_or(|l| l.until <= now()),
                    StoreError::Busy
                );
                let mut j = job(&tx, id)?.context("队列项不存在")?;
                j.tries = 0;
                j.next = now();
                j.error.clear();
                tx.open_table(QUEUE)?.insert(id, to_vec(&j)?.as_slice())?;
                tx.open_table(LEASES)?.remove(id)?;
            }
        }
        Ok(tx.commit()?)
    }
}

pub(super) fn failure(result: Attempt) -> String {
    if result == Attempt::Permanent {
        "永久失败"
    } else {
        "临时失败"
    }
    .into()
}

pub(super) fn drained(tx: &redb::ReadTransaction) -> Result<()> {
    match tx.open_table(LEASES) {
        Ok(t) => {
            for row in t.iter()? {
                let l: Lease = from_slice(row?.1.value())?;
                ensure!(l.until <= now(), StoreError::Busy);
            }
        }
        Err(redb::TableError::TableDoesNotExist(_)) => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}
