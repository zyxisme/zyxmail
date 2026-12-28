use super::*;
use accounts::{by_id, counters, lock, resolve_id};
use blobs::Object;
use std::collections::BTreeMap;

pub(super) const READ: &str =
    "SELECT m.metadata::text,m.uid,m.flags,f.name,b.object_key,b.digest,b.size_bytes,m.blob_id
 FROM mailbox_messages m JOIN mailboxes f ON (m.account_id,m.mailbox_id)=(f.account_id,f.id)
 JOIN message_blobs b ON b.id=m.blob_id";

pub(super) fn decode(r: &Row) -> Result<Msg> {
    let mut m: Msg = serde_json::from_str(r.get("metadata"))?;
    m.folder = r.get("name");
    m.uid = r.get::<_, i64>("uid").try_into()?;
    m.flags = r.get::<_, i16>("flags").try_into()?;
    ensure!(
        m.size == u64::try_from(r.get::<_, i64>("size_bytes"))?,
        StoreError::Unavailable
    );
    Ok(m)
}

fn event(tx: &mut Transaction<'_>, id: i64, m: &Msg, kind: &str) -> Result<(i64, i64)> {
    let row = tx.query_one(
        "UPDATE mailboxes SET highest_modseq=highest_modseq+1
        WHERE account_id=$1 AND name=$2 RETURNING id, highest_modseq",
        &[&id, &m.folder],
    )?;
    let (folder, seq): (i64, i64) = (row.get(0), row.get(1));
    tx.execute(
        "INSERT INTO mailbox_events(account_id,mailbox_id,modseq,uid,kind) VALUES($1,$2,$3,$4,$5)",
        &[&id, &folder, &seq, &i64::from(m.uid), &kind],
    )?;
    Ok((folder, seq))
}

pub(super) fn insert(tx: &mut Transaction<'_>, id: i64, m: &Msg, blob: i64) -> Result<()> {
    let (folder, seq) = event(tx, id, m, "add")?;
    tx.execute("INSERT INTO mailbox_messages(account_id,mailbox_id,uid,modseq,flags,received_at,metadata,blob_id)
        VALUES($1,$2,$3,$4,$5,to_timestamp($6::bigint::double precision),$7::text::jsonb,$8)",
        &[&id,&folder,&i64::from(m.uid),&seq,&i16::from(m.flags),&m.at,&serde_json::to_string(m)?,&blob])?;
    Ok(())
}

fn add(tx: &mut Transaction<'_>, id: i64, u: &mut User, m: &mut Msg, blob: i64) -> Result<()> {
    ensure!(
        !u.disabled && u.folders.contains(&m.folder),
        StoreError::Busy
    );
    u.used = u.used.checked_add(m.size).context(StoreError::Quota)?;
    ensure!(u.used <= u.quota_mb * MIB, StoreError::Quota);
    u.count = u.count.checked_add(1).context(StoreError::Quota)?;
    m.uid = u.next;
    u.next = u.next.checked_add(1).context(StoreError::Quota)?;
    insert(tx, id, m, blob)
}

fn remove(tx: &mut Transaction<'_>, id: i64, u: &mut User, m: &Msg) -> Result<()> {
    event(tx, id, m, "remove")?;
    tx.execute(
        "DELETE FROM mailbox_messages WHERE account_id=$1 AND uid=$2",
        &[&id, &i64::from(m.uid)],
    )?;
    u.used = u
        .used
        .checked_sub(m.size)
        .context(StoreError::Unavailable)?;
    u.count = u.count.checked_sub(1).context(StoreError::Unavailable)?;
    Ok(())
}

fn find(tx: &mut Transaction<'_>, id: i64, uid: u32) -> Result<Option<Row>> {
    Ok(tx.query_opt(
        &format!("{READ} WHERE m.account_id=$1 AND m.uid=$2"),
        &[&id, &i64::from(uid)],
    )?)
}

fn draft(tx: &mut Transaction<'_>, id: i64, u: &mut User, replace: Option<u32>) -> Result<()> {
    if let Some(uid) = replace {
        let m = decode(&find(tx, id, uid)?.context(StoreError::Busy)?)?;
        ensure!(m.folder == "Drafts", StoreError::Busy);
        remove(tx, id, u, &m)?;
    }
    Ok(())
}

impl Remote {
    pub(super) fn list(&self, u: &User, folder: Option<&str>) -> Result<Vec<Msg>> {
        let sql = format!(
            "{READ} JOIN accounts a ON a.id=m.account_id
            JOIN account_names n ON n.account_id=a.id AND n.is_primary
            WHERE n.name=$1 AND a.auth_version=$2 AND NOT a.disabled
            AND ($3::text IS NULL OR f.name=$3) ORDER BY m.uid"
        );
        self.conn()?
            .query(&sql, &[&u.email, &u.version, &folder])?
            .iter()
            .map(decode)
            .collect()
    }

    pub(super) fn get(&self, u: &User, uid: u32) -> Result<(Msg, Vec<u8>)> {
        let sql = format!(
            "{READ} JOIN accounts a ON a.id=m.account_id
            JOIN account_names n ON n.account_id=a.id AND n.is_primary
            WHERE n.name=$1 AND a.auth_version=$2 AND NOT a.disabled AND m.uid=$3"
        );
        let row = self
            .conn()?
            .query_one(&sql, &[&u.email, &u.version, &i64::from(uid)])?;
        Ok((decode(&row)?, self.read_object(&Object::from_row(&row))?))
    }

    pub(super) fn change(&self, user: &User, ids: &[u32], change: Change<'_>) -> Result<Vec<Msg>> {
        self.change_fenced(user, ids, change, None)
    }
    pub(super) fn change_fenced(
        &self,
        user: &User,
        ids: &[u32],
        change: Change<'_>,
        pop: Option<&str>,
    ) -> Result<Vec<Msg>> {
        let mut c = self.conn()?;
        let mut tx = c.transaction()?;
        let (id, mut u) = lock(&mut tx, &user.email)?;
        u.check(user)?;
        if let Some(fence) = pop {
            coordination::renew(&mut tx, id, fence)?;
        }
        let mut out = Vec::new();
        for uid in ids {
            let Some(row) = find(&mut tx, id, *uid)? else {
                continue;
            };
            let mut m = decode(&row)?;
            match change {
                Change::Flags { set, clear } => {
                    m.flags = (m.flags & !clear) | set;
                    let (_, seq) = event(&mut tx, id, &m, "flags")?;
                    tx.execute("UPDATE mailbox_messages SET flags=$3, modseq=$4 WHERE account_id=$1 AND uid=$2",
                        &[&id,&i64::from(m.uid),&i16::from(m.flags),&seq])?;
                }
                Change::Move(dest) | Change::Copy(dest) => {
                    if matches!(change, Change::Move(_)) {
                        remove(&mut tx, id, &mut u, &m)?;
                    }
                    m.folder = dest.into();
                    add(&mut tx, id, &mut u, &mut m, row.get("blob_id"))?;
                }
                Change::Delete => remove(&mut tx, id, &mut u, &m)?,
            }
            out.push(m);
        }
        counters(&mut tx, id, &u)?;
        if let Some(fence) = pop {
            coordination::renew(&mut tx, id, fence)?;
        }
        tx.commit()?;
        Ok(out)
    }

    pub(super) fn append(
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
        let blob = self.stage(raw)?;
        let mut c = self.conn()?;
        let mut tx = c.transaction()?;
        let (id, mut u) = lock(&mut tx, &user.email)?;
        u.check(user)?;
        draft(&mut tx, id, &mut u, replace)?;
        Self::publish(&mut tx, blob)?;
        add(&mut tx, id, &mut u, &mut m, blob)?;
        counters(&mut tx, id, &u)?;
        tx.commit()?;
        Ok(m.uid)
    }

    pub(super) fn deliver(
        &self,
        cfg: &Config,
        source: Delivery<'_>,
        from: &str,
        targets: &[String],
        raw: &[u8],
    ) -> Result<usize> {
        ensure!(!targets.is_empty() && targets.len() <= 50, StoreError::Busy);
        let auth = match &source {
            Delivery::Inbound(Some(check)) => check.header.len(),
            _ => 0,
        };
        ensure!(raw.len() <= cfg.limit() + auth, StoreError::TooLarge);
        let submission = matches!(source, Delivery::Submission { .. });
        let mut msg = mail::parse(raw, submission)?;
        let op = Uuid::new_v4().to_string();
        let sender = match &source {
            Delivery::Submission { sender, draft } => Some((&sender.email, draft)),
            _ => None,
        };
        let mut hash = Sha256::new();
        hash.update(to_vec(&(sender, from, targets))?);
        hash.update(raw);
        let digest = hash.finalize().to_vec();
        let blob = self.stage(raw)?;
        let mut c = self.conn()?;
        let mut tx = c.transaction()?;
        // Hold the namespace stable until all primary and alias destinations are locked.
        tx.batch_execute("LOCK TABLE account_names IN SHARE MODE")?;
        let mut local = BTreeSet::new();
        let mut external = BTreeSet::new();
        for addr in targets {
            ensure!(mail::valid(addr), StoreError::Sender);
            if cfg.local(addr) {
                local.insert(resolve_id(&mut tx, addr)?.context(StoreError::Busy)?);
            } else {
                ensure!(submission && cfg.external(), StoreError::Sender);
                external.insert(addr);
            }
        }
        let mut ids = local.clone();
        let origin = if let Delivery::Submission { sender, .. } = &source {
            let id = resolve_id(&mut tx, &sender.email)?.context(StoreError::Sender)?;
            ids.insert(id);
            Some(id)
        } else {
            None
        };
        let mut users = BTreeMap::new();
        for id in ids {
            tx.query_one("SELECT id FROM accounts WHERE id=$1 FOR UPDATE", &[&id])?;
            users.insert(id, by_id(&mut tx, id)?);
        }
        Self::publish(&mut tx, blob)?;
        let queued = i32::try_from(external.len())?;
        queue::record(&mut tx, &op, &digest, queued)?;
        if let Delivery::Submission {
            sender,
            draft: replace,
        } = source
        {
            let id = origin.context(StoreError::Sender)?;
            let u = users.get_mut(&id).context(StoreError::Sender)?;
            u.check(sender)?;
            ensure!(
                sender.email == u.email && u.owns(from) && u.owns(&msg.from),
                StoreError::Sender
            );
            draft(&mut tx, id, u, replace)?;
            msg.folder = "Sent".into();
            msg.flags = SEEN;
            add(&mut tx, id, u, &mut msg, blob)?;
            for target in external {
                tx.execute("INSERT INTO delivery_jobs(id,delivery_id,account_id,sender,recipient,blob_id,next_at)
                    VALUES($1,$2::text::uuid,$3,$4,$5,$6,clock_timestamp())",
                    &[&token(),&op,&id,&from,target,&blob])?;
            }
        }
        msg.flags = 0;
        msg.folder = "INBOX".into();
        if let Delivery::Inbound(Some(check)) = source {
            msg.auth = Some(check.summary);
            if check.junk {
                msg.folder = "Junk".into();
            }
        }
        for id in local {
            add(
                &mut tx,
                id,
                users.get_mut(&id).context(StoreError::Busy)?,
                &mut msg,
                blob,
            )?;
        }
        for (id, u) in users {
            counters(&mut tx, id, &u)?;
        }
        if tx.commit().is_err() {
            drop(c);
            return self.confirm(&op, &digest);
        }
        Ok(queued as usize)
    }

    pub(super) fn confirm(&self, op: &str, digest: &[u8]) -> Result<usize> {
        let r = self
            .conn()?
            .query_opt(
                "SELECT queued_count FROM deliveries WHERE id=$1::text::uuid AND request_digest=$2",
                &[&op, &digest],
            )?
            .context(StoreError::Unavailable)?;
        Ok(r.get::<_, i32>(0).try_into()?)
    }
}
