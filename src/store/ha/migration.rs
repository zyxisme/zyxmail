use super::*;
use redb::ReadableTableMetadata;
use std::collections::BTreeMap;

fn frozen(dir: &Path) -> Result<redb::ReadOnlyDatabase> {
    // Never initialize a missing source or mutate its schema.
    let path = dir.join(DATABASE_FILE);
    ensure!(path.is_file(), StoreError::Unavailable);
    let local = redb::ReadOnlyDatabase::open(path)?;
    let tx = local.begin_read()?;
    let mut total = 0u64;
    let users = read_users(&local)?;
    ensure!(!users.is_empty(), StoreError::Unavailable);
    for u in users {
        validate_fields(&u)?;
        ensure!(u.validity > 0 && u.next > 0, StoreError::Unavailable);
        let mut used = 0u64;
        let list = read_list(&local, &u, None)?;
        ensure!(list.len() == u.count as usize, StoreError::Unavailable);
        for m in list {
            ensure!(
                m.uid > 0 && m.uid < u.next && u.folders.contains(&m.folder),
                StoreError::Unavailable
            );
            let (saved, raw) = read_get(&local, &u, m.uid)?;
            ensure!(
                to_vec(&saved)? == to_vec(&m)? && raw.len() as u64 == m.size,
                StoreError::Unavailable
            );
            used = used.checked_add(m.size).context(StoreError::Unavailable)?;
        }
        ensure!(used == u.used, StoreError::Unavailable);
        total += u64::from(u.count);
    }
    ensure!(
        tx.open_table(META)?.len()? == total && tx.open_table(RAW)?.len()? == total,
        StoreError::Unavailable
    );
    let jobs = read_jobs(&local)?;
    ensure!(
        tx.open_table(SPOOL)?.len()? == jobs.len() as u64,
        StoreError::Unavailable
    );
    super::super::queue::drained(&tx)?;
    for j in jobs {
        tx.read_blob(Blob::Spool(&j.id))?;
    }
    drop(tx);
    Ok(local)
}

fn freeze(tx: &mut Transaction<'_>) -> Result<()> {
    tx.batch_execute(
        "LOCK TABLE accounts,account_names,mailboxes,mailbox_messages,message_blobs,
        deliveries,delivery_jobs,delivery_attempts,mailbox_events,sessions,pop_leases,login_limits
        IN SHARE ROW EXCLUSIVE MODE NOWAIT",
    )?;
    ensure!(
        tx.query_opt(
            "SELECT 1 FROM delivery_jobs WHERE lease_until>clock_timestamp()
        UNION ALL SELECT 1 FROM pop_leases WHERE lease_until>clock_timestamp() LIMIT 1",
            &[]
        )?
        .is_none(),
        StoreError::Busy
    );
    Ok(())
}
fn empty(c: &mut impl GenericClient) -> Result<()> {
    ensure!(
        c.query_opt(
            "SELECT 1 FROM accounts UNION ALL SELECT 1 FROM deliveries
        UNION ALL SELECT 1 FROM message_blobs WHERE state='committed' LIMIT 1",
            &[]
        )?
        .is_none(),
        StoreError::Busy
    );
    Ok(())
}

fn ordered(mut u: User) -> User {
    u.aliases.sort();
    u
}

impl Remote {
    pub(super) fn import(&self, dir: &Path) -> Result<()> {
        let local = frozen(dir)?;
        empty(&mut *self.conn()?)?;
        // Stage without holding a remote transaction. Only metadata and object IDs stay in memory.
        let mut messages = Vec::new();
        let users = read_users(&local)?;
        for u in &users {
            for m in read_list(&local, u, None)? {
                let raw = read_get(&local, u, m.uid)?.1;
                messages.push((u.email.clone(), m, self.stage(&raw)?));
            }
        }
        let mut jobs = Vec::new();
        for j in read_jobs(&local)? {
            let raw = local.begin_read()?.read_blob(Blob::Spool(&j.id))?;
            let digest = Sha256::digest(&raw).to_vec();
            let owner = users
                .iter()
                .find(|u| u.owns(&j.from))
                .context(StoreError::Sender)?;
            jobs.push((j, owner.email.clone(), self.stage(&raw)?, digest));
        }
        let mut c = self.conn()?;
        let mut tx = c.transaction()?;
        freeze(&mut tx)?;
        empty(&mut tx)?;
        let mut ids = BTreeMap::new();
        for u in users {
            let id = accounts::insert(&mut tx, &u)?;
            ids.insert(u.email, id);
        }
        for (email, m, blob) in messages {
            Self::publish(&mut tx, blob)?;
            messages::insert(&mut tx, ids[&email], &m, blob)?;
        }
        for (j, email, blob, digest) in jobs {
            Self::publish(&mut tx, blob)?;
            let op = Uuid::new_v4().to_string();
            queue::record(&mut tx, &op, &digest, 1)?;
            let last = if j.error.is_empty() {
                None
            } else if j.error == super::super::queue::failure(Attempt::Permanent) {
                Some("permanent")
            } else if j.error == super::super::queue::failure(Attempt::Temporary) {
                Some("temporary")
            } else {
                bail!(StoreError::Unavailable)
            };
            tx.execute("INSERT INTO delivery_jobs(id,delivery_id,account_id,sender,recipient,blob_id,tries,
                created_at,next_at,last_error) VALUES($1,$2::text::uuid,$3,$4,$5,$6,$7,
                to_timestamp($8::bigint::double precision),to_timestamp($9::bigint::double precision),$10)",
                &[&j.id,&op,&ids[&email],&j.from,&j.to,&blob,&i32::try_from(j.tries)?,
                &j.created,&(j.next>0).then_some(j.next),&last])?;
        }
        self.compare(&local, &mut tx)?;
        Ok(tx.commit()?)
    }

    fn compare(&self, local: &redb::ReadOnlyDatabase, tx: &mut Transaction<'_>) -> Result<()> {
        let users = accounts::all(tx)?;
        ensure!(
            users.len() == read_users(local)?.len(),
            StoreError::Unavailable
        );
        let mut total = 0_i64;
        for u in users {
            let source = read_user(local, &u.email)?.context(StoreError::Unavailable)?;
            ensure!(
                to_vec(&ordered(source.clone()))? == to_vec(&ordered(u.clone()))?,
                StoreError::Unavailable
            );
            let id = accounts::resolve_id(tx, &u.email)?.context(StoreError::Unavailable)?;
            let rows = tx.query(
                &format!("{} WHERE m.account_id=$1 ORDER BY m.uid", messages::READ),
                &[&id],
            )?;
            ensure!(rows.len() == source.count as usize, StoreError::Unavailable);
            for row in rows {
                let m = messages::decode(&row)?;
                let (orig, bytes) = read_get(local, &source, m.uid)?;
                ensure!(
                    to_vec(&orig)? == to_vec(&m)?
                        && bytes == self.read_object(&blobs::Object::from_row(&row))?,
                    StoreError::Unavailable
                );
                total += 1;
            }
        }
        ensure!(
            tx.query_one("SELECT count(*) FROM accounts", &[])?
                .get::<_, i64>(0)
                == read_users(local)?.len() as i64
                && tx
                    .query_one("SELECT count(*) FROM mailbox_messages", &[])?
                    .get::<_, i64>(0)
                    == total,
            StoreError::Unavailable
        );
        let jobs: BTreeMap<_, _> = read_jobs(local)?
            .into_iter()
            .map(|j| (j.id.clone(), j))
            .collect();
        let rows = tx.query(queue::JOBS, &[])?;
        ensure!(rows.len() == jobs.len(), StoreError::Unavailable);
        for row in rows {
            let j = queue::decode(&row)?;
            let source = jobs.get(&j.id).context(StoreError::Unavailable)?;
            let raw = local.begin_read()?.read_blob(Blob::Spool(&j.id))?;
            ensure!(
                to_vec(&j)? == to_vec(source)?
                    && raw == self.read_object(&blobs::Object::from_row(&row))?,
                StoreError::Unavailable
            );
        }
        Ok(())
    }

    pub(super) fn verify(&self, dir: &Path) -> Result<()> {
        let local = frozen(dir)?;
        let mut c = self.conn()?;
        let mut tx = c.transaction()?;
        freeze(&mut tx)?;
        self.compare(&local, &mut tx)?;
        Ok(tx.rollback()?)
    }

    pub(super) fn export(&self, dir: &Path) -> Result<()> {
        use std::os::unix::fs::DirBuilderExt;
        let mut c = self.conn()?;
        let mut tx = c.transaction()?;
        freeze(&mut tx)?;
        // Reserve a new directory exclusively. Publish the validated database by hard link
        // so neither existing snapshots nor a concurrently created destination can be replaced.
        fs::DirBuilder::new().mode(0o700).create(dir)?;
        let staging = dir.join(token());
        let export = (|| -> Result<()> {
            {
                let local = Store::open(&staging)?;
                let w = local.0.begin_write()?;
                for u in accounts::all(&mut tx)? {
                    save(&w, &u)?;
                    let id = accounts::resolve_id(&mut tx, &u.email)?
                        .context(StoreError::Unavailable)?;
                    for r in
                        tx.query(&format!("{} WHERE m.account_id=$1", messages::READ), &[&id])?
                    {
                        let m = messages::decode(&r)?;
                        let key = (u.email.as_str(), m.uid);
                        w.open_table(META)?.insert(key, to_vec(&m)?.as_slice())?;
                        w.put_blob(
                            Blob::Message(key),
                            &self.read_object(&blobs::Object::from_row(&r))?,
                        )?;
                    }
                }
                for row in tx.query(queue::JOBS, &[])? {
                    let j = queue::decode(&row)?;
                    w.open_table(QUEUE)?
                        .insert(j.id.as_str(), to_vec(&j)?.as_slice())?;
                    w.put_blob(
                        Blob::Spool(&j.id),
                        &self.read_object(&blobs::Object::from_row(&row))?,
                    )?;
                }
                w.commit()?;
            }
            self.compare(&frozen(&staging)?, &mut tx)?;
            tx.rollback()?;
            fs::hard_link(staging.join(DATABASE_FILE), dir.join(DATABASE_FILE))?;
            fs::File::open(dir)?.sync_all()?;
            Ok(())
        })();
        let _ = fs::remove_dir_all(staging);
        if export.is_err() {
            let _ = fs::remove_dir(dir);
        }
        export
    }
}
