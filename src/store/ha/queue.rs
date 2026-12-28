use super::super::queue::{LEASE_SECONDS, failure};
use super::*;

pub(super) const JOBS: &str = "SELECT j.id,j.sender,j.recipient,j.tries,j.last_error,
    floor(extract(epoch from j.created_at))::bigint AS created,
    coalesce(floor(extract(epoch from j.next_at))::bigint,0) AS due,
    b.object_key,b.size_bytes,b.digest FROM delivery_jobs j JOIN message_blobs b ON b.id=j.blob_id";

pub(super) fn decode(r: &Row) -> Result<Job> {
    Ok(Job {
        id: r.get("id"),
        from: r.get("sender"),
        to: r.get("recipient"),
        created: r.get("created"),
        tries: r.get::<_, i32>("tries").try_into()?,
        next: r.get("due"),
        error: match r.get::<_, Option<&str>>("last_error") {
            Some("permanent") => failure(Attempt::Permanent),
            Some("temporary") => failure(Attempt::Temporary),
            _ => String::new(),
        },
    })
}

pub(super) fn record(tx: &mut Transaction<'_>, op: &str, digest: &[u8], count: i32) -> Result<()> {
    tx.execute(
        "INSERT INTO deliveries(id,request_digest,queued_count) VALUES($1::text::uuid,$2,$3)",
        &[&op, &digest, &count],
    )?;
    Ok(())
}

fn close(tx: &mut Transaction<'_>, id: &str, outcome: &str) -> Result<()> {
    tx.execute(
        "UPDATE delivery_attempts SET outcome=$2,finished_at=clock_timestamp()
        WHERE fence=(SELECT fence FROM delivery_jobs WHERE id=$1) AND finished_at IS NULL",
        &[&id, &outcome],
    )?;
    Ok(())
}

pub(super) fn manage(tx: &mut Transaction<'_>, id: &str, action: QueueAction) -> Result<()> {
    ensure!(
        tx.query_opt(
            "SELECT id FROM delivery_jobs WHERE id=$1 AND
        (lease_until IS NULL OR lease_until<=clock_timestamp()) FOR UPDATE",
            &[&id]
        )?
        .is_some(),
        StoreError::Busy
    );
    close(tx, id, "unknown")?;
    tx.execute(
        match action {
            QueueAction::Cancel => "DELETE FROM delivery_jobs WHERE id=$1",
            QueueAction::Retry => {
                "UPDATE delivery_jobs SET tries=0,next_at=clock_timestamp(),last_error=NULL,
            fence=NULL,lease_until=NULL WHERE id=$1"
            }
        },
        &[&id],
    )?;
    Ok(())
}

impl Remote {
    pub(super) fn jobs(&self) -> Result<Vec<Job>> {
        self.conn()?
            .query(&format!("{JOBS} ORDER BY j.id"), &[])?
            .iter()
            .map(decode)
            .collect()
    }
    fn candidates(&self) -> Result<Vec<String>> {
        Ok(self.conn()?.query("SELECT id FROM delivery_jobs WHERE next_at<=clock_timestamp()
            AND (lease_until IS NULL OR lease_until<=clock_timestamp()) ORDER BY next_at,id LIMIT 100",
            &[])?.iter().map(|r|r.get(0)).collect())
    }
    pub(super) fn claim(&self, id: &str) -> Result<Option<Claim>> {
        let mut c = self.conn()?;
        let mut tx = c.transaction()?;
        let Some(row)=tx.query_opt(&format!("{JOBS} WHERE j.id=$1 AND j.next_at<=clock_timestamp()
            AND (j.lease_until IS NULL OR j.lease_until<=clock_timestamp()) FOR UPDATE OF j SKIP LOCKED"),&[&id])?
            else {return Ok(None)};
        let job = decode(&row)?;
        close(&mut tx, id, "unknown")?;
        let fence = Uuid::new_v4().to_string();
        tx.execute(
            "UPDATE delivery_jobs SET fence=$2::text::uuid,
            lease_until=clock_timestamp()+$3::bigint*interval '1 second' WHERE id=$1",
            &[&id, &fence, &LEASE_SECONDS],
        )?;
        tx.execute(
            "INSERT INTO delivery_attempts(fence,delivery_id)
            SELECT fence,delivery_id FROM delivery_jobs WHERE id=$1",
            &[&id],
        )?;
        tx.commit()?;
        Ok(Some(Claim { job, fence }))
    }
    pub(super) fn spool(&self, claim: &Claim) -> Result<Vec<u8>> {
        let row = self
            .conn()?
            .query_opt(
                "SELECT b.* FROM delivery_jobs j JOIN message_blobs b ON b.id=j.blob_id
            WHERE j.id=$1 AND j.fence=$2::text::uuid AND j.lease_until>clock_timestamp()",
                &[&claim.job.id, &claim.fence],
            )?
            .context(StoreError::LeaseLost)?;
        let data = self.read_object(&blobs::Object::from_row(&row))?;
        ensure!(
            self.conn()?
                .query_opt(
                    "SELECT 1 FROM delivery_jobs WHERE id=$1 AND fence=$2::text::uuid
            AND lease_until>clock_timestamp()",
                    &[&claim.job.id, &claim.fence]
                )?
                .is_some(),
            StoreError::LeaseLost
        );
        Ok(data)
    }
    pub(super) fn settle(&self, claim: &Claim, result: Attempt) -> Result<()> {
        let mut c = self.conn()?;
        let mut tx = c.transaction()?;
        let id = &claim.job.id;
        let outcome = match result {
            Attempt::Sent => "sent",
            Attempt::Temporary => "temporary",
            Attempt::Permanent => "permanent",
        };
        let n = if result == Attempt::Sent {
            tx.execute(
                "DELETE FROM delivery_jobs WHERE id=$1 AND fence=$2::text::uuid
                AND lease_until>clock_timestamp()",
                &[id, &claim.fence],
            )?
        } else {
            tx.execute(
                "UPDATE delivery_jobs SET fence=NULL,lease_until=NULL,tries=tries+1,last_error=$3,
                next_at=CASE WHEN tries>=11 OR $3='permanent' THEN NULL ELSE
                    clock_timestamp()+(60 << least(tries+1,7))*interval '1 second' END
                WHERE id=$1 AND fence=$2::text::uuid AND lease_until>clock_timestamp()",
                &[id, &claim.fence, &outcome],
            )?
        };
        ensure!(n == 1, StoreError::LeaseLost);
        ensure!(
            tx.execute(
                "UPDATE delivery_attempts SET finished_at=clock_timestamp(),outcome=$2
            WHERE fence=$1::text::uuid AND finished_at IS NULL",
                &[&claim.fence, &outcome]
            )? == 1,
            StoreError::LeaseLost
        );
        Ok(tx.commit()?)
    }
    pub(super) fn manage(&self, id: &str, action: QueueAction) -> Result<()> {
        let mut c = self.conn()?;
        let mut tx = c.transaction()?;
        manage(&mut tx, id, action)?;
        Ok(tx.commit()?)
    }
}

impl Backend {
    pub fn candidates(&self) -> Result<Vec<String>> {
        match self {
            Self::Local(db) => Ok(db
                .jobs()?
                .into_iter()
                .filter(|j| j.next > 0 && j.next <= now())
                .map(|j| j.id)
                .collect()),
            Self::Shared(db) => blocking(|| db.candidates()),
        }
    }
}
