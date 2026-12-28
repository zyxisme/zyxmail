use super::*;
use object_store::{ClientOptions, PutMode, RetryConfig, aws::S3ConditionalPut, path::Path as Key};

pub(super) fn builder(c: &HaConfig) -> AmazonS3Builder {
    AmazonS3Builder::new()
        .with_bucket_name(&c.bucket)
        .with_region(&c.region)
        .with_endpoint(&c.endpoint)
        .with_client_options(
            ClientOptions::new()
                .with_connect_timeout(Duration::from_secs(3))
                .with_timeout(Duration::from_secs(15)),
        )
        .with_retry(RetryConfig {
            max_retries: 2,
            retry_timeout: Duration::from_secs(20),
            ..Default::default()
        })
        .with_conditional_put(S3ConditionalPut::ETagMatch)
}

pub(super) struct Object {
    key: String,
    size: i64,
    digest: Vec<u8>,
}

impl Object {
    fn path(&self) -> Result<Key> {
        ensure!(
            Uuid::parse_str(&self.key)?.to_string() == self.key,
            StoreError::Unavailable
        );
        Ok(Key::from("raw").child(self.key.clone()))
    }
    pub(super) fn from_row(row: &Row) -> Self {
        Self {
            key: row.get("object_key"),
            size: row.get("size_bytes"),
            digest: row.get("digest"),
        }
    }
}

impl Remote {
    pub(super) fn check_objects(&self) -> Result<()> {
        self.runtime.block_on(async {
            self.objects
                .list_with_delimiter(Some(&Key::from("health")))
                .await
        })?;
        Ok(())
    }

    pub(super) fn read_object(&self, obj: &Object) -> Result<Vec<u8>> {
        let path = obj.path()?;
        let bytes = self.runtime.block_on(async {
            let response = self.objects.get(&path).await?;
            ensure!(
                response.meta.size == u64::try_from(obj.size)?,
                StoreError::Unavailable
            );
            response.bytes().await.map_err(anyhow::Error::from)
        })?;
        ensure!(
            bytes.len() as i64 == obj.size && Sha256::digest(&bytes)[..] == obj.digest,
            StoreError::Unavailable
        );
        Ok(bytes.to_vec())
    }

    pub(super) fn stage(&self, raw: &[u8]) -> Result<i64> {
        let obj = Object {
            key: Uuid::new_v4().to_string(),
            size: raw.len().try_into()?,
            digest: Sha256::digest(raw).to_vec(),
        };
        let id=self.conn()?.query_one(
            "INSERT INTO message_blobs(object_key,size_bytes,digest) VALUES($1,$2,$3) RETURNING id",
            &[&obj.key,&obj.size,&obj.digest])?.get(0);
        let path = obj.path()?;
        let _result = self.runtime.block_on(self.objects.put_opts(
            &path,
            raw.to_vec().into(),
            PutMode::Create.into(),
        ));
        // A lost PUT response can be reconciled only by verifying this exact, immutable object.
        self.read_object(&obj)?;
        Ok(id)
    }

    pub(super) fn publish(tx: &mut Transaction<'_>, id: i64) -> Result<()> {
        ensure!(
            tx.execute(
                "UPDATE message_blobs SET state='committed', changed_at=clock_timestamp()
            WHERE id=$1 AND state='staged'",
                &[&id]
            )? == 1,
            StoreError::Unavailable
        );
        Ok(())
    }

    // Mark before DELETE. A stopped worker leaves a retryable tombstone.
    pub(super) fn collect(&self) -> Result<usize> {
        self.conn()?.batch_execute(
            "DELETE FROM login_limits WHERE expires_at<=clock_timestamp();
            DELETE FROM sessions WHERE expires_at<=clock_timestamp() OR revoked_at IS NOT NULL;
            DELETE FROM pop_leases WHERE lease_until<=clock_timestamp()",
        )?;
        let rows = self.conn()?.query(
            "WITH candidates AS (
              SELECT b.id FROM message_blobs b
              WHERE b.changed_at < clock_timestamp()-interval '1 hour'
                AND NOT EXISTS(SELECT FROM mailbox_messages WHERE blob_id=b.id)
                AND NOT EXISTS(SELECT FROM delivery_jobs WHERE blob_id=b.id)
              ORDER BY b.changed_at LIMIT 100 FOR UPDATE SKIP LOCKED)
             UPDATE message_blobs b SET state='deleting',changed_at=clock_timestamp()
             FROM candidates c WHERE b.id=c.id RETURNING b.*",
            &[],
        )?;
        let mut count = 0;
        for row in rows {
            let path = Object::from_row(&row).path()?;
            match self.runtime.block_on(self.objects.delete(&path)) {
                Ok(()) | Err(object_store::Error::NotFound { .. }) => {}
                Err(_) => bail!(StoreError::Unavailable),
            }
            count += self.conn()?.execute(
                "DELETE FROM message_blobs WHERE id=$1 AND state='deleting'",
                &[&row.get::<_, i64>("id")],
            )? as usize;
        }
        Ok(count)
    }
}
