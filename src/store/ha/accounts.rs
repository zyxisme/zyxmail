use super::*;

pub(super) const SELECT: &str = "SELECT a.*, n.name,
    ARRAY(SELECT name FROM account_names WHERE account_id=a.id AND NOT is_primary ORDER BY name) AS aliases,
    ARRAY(SELECT name FROM mailboxes WHERE account_id=a.id ORDER BY name) AS folders
    FROM accounts a JOIN account_names n ON n.account_id=a.id AND n.is_primary";

pub(super) fn decode(r: &Row) -> Result<User> {
    let quota: i64 = r.get("quota_bytes");
    ensure!(quota % MIB as i64 == 0, StoreError::Unavailable);
    Ok(User {
        email: r.get("name"),
        name: r.get("display_name"),
        hash: r.get("password_hash"),
        version: r.get("auth_version"),
        admin: r.get("is_admin"),
        disabled: r.get("disabled"),
        quota_mb: u64::try_from(quota)? / MIB,
        used: r.get::<_, i64>("used_bytes").try_into()?,
        count: r.get::<_, i64>("message_count").try_into()?,
        next: r.get::<_, i64>("next_uid").try_into()?,
        validity: r.get::<_, i64>("uid_validity").try_into()?,
        aliases: r.get("aliases"),
        folders: r.get::<_, Vec<String>>("folders").into_iter().collect(),
    })
}

pub(super) fn all(db: &mut impl GenericClient) -> Result<Vec<User>> {
    db.query(&format!("{SELECT} ORDER BY n.name"), &[])?
        .iter()
        .map(decode)
        .collect()
}

pub(super) fn resolve_id(db: &mut impl GenericClient, addr: &str) -> Result<Option<i64>> {
    let exact = |db: &mut _, name: &str| -> Result<Option<i64>> {
        Ok(GenericClient::query_opt(
            db,
            "SELECT account_id FROM account_names WHERE name=$1",
            &[&name],
        )?
        .map(|row| row.get(0)))
    };
    let id = exact(db, addr)?;
    if id.is_none()
        && let Some((local, domain)) = addr.split_once('@')
        && let Some((base, _)) = local.split_once('+')
    {
        return exact(db, &format!("{base}{}{domain}", '@'));
    }
    Ok(id)
}

// Lock first, then take a fresh READ COMMITTED snapshot of names and folders.
pub(super) fn lock(tx: &mut Transaction<'_>, email: &str) -> Result<(i64, User)> {
    let row = tx.query_one(
        "SELECT a.id FROM accounts a JOIN account_names n ON a.id=n.account_id
        WHERE n.is_primary AND n.name=$1 FOR UPDATE OF a",
        &[&email],
    )?;
    let id: i64 = row.get(0);
    Ok((id, by_id(tx, id)?))
}
pub(super) fn by_id(db: &mut impl GenericClient, id: i64) -> Result<User> {
    decode(&db.query_one(&format!("{SELECT} WHERE a.id=$1"), &[&id])?)
}

pub(super) fn counters(tx: &mut Transaction<'_>, id: i64, u: &User) -> Result<()> {
    tx.execute(
        "UPDATE accounts SET used_bytes=$2,message_count=$3,next_uid=$4 WHERE id=$1",
        &[
            &id,
            &i64::try_from(u.used)?,
            &i64::from(u.count),
            &i64::from(u.next),
        ],
    )?;
    Ok(())
}

fn aliases(tx: &mut Transaction<'_>, id: i64, u: &User) -> Result<()> {
    tx.execute(
        "DELETE FROM account_names WHERE account_id=$1 AND NOT is_primary",
        &[&id],
    )?;
    for alias in &u.aliases {
        tx.execute(
            "INSERT INTO account_names(account_id,name) VALUES($1,$2)",
            &[&id, alias],
        )?;
    }
    Ok(())
}

pub(super) fn insert(tx: &mut Transaction<'_>, u: &User) -> Result<i64> {
    validate_fields(u)?;
    ensure!(
        u.next > 0 && u.validity > 0 && FOLDERS.iter().all(|f| u.folders.contains(*f)),
        StoreError::Unavailable
    );
    let id: i64 = tx
        .query_one(
            "INSERT INTO accounts(display_name,password_hash,auth_version,is_admin,disabled,
        quota_bytes,uid_validity) VALUES($1,$2,$3,$4,$5,$6,$7) RETURNING id",
            &[
                &u.name,
                &u.hash,
                &u.version,
                &u.admin,
                &u.disabled,
                &((u.quota_mb * MIB) as i64),
                &i64::from(u.validity),
            ],
        )?
        .get(0);
    tx.execute(
        "INSERT INTO account_names(account_id,name,is_primary) VALUES($1,$2,true)",
        &[&id, &u.email],
    )?;
    aliases(tx, id, u)?;
    for name in &u.folders {
        tx.execute(
            "INSERT INTO mailboxes(account_id,name) VALUES($1,$2)",
            &[&id, name],
        )?;
    }
    counters(tx, id, u)?;
    Ok(id)
}

impl Remote {
    pub(super) fn user(&self, email: &str) -> Result<Option<User>> {
        self.conn()?
            .query_opt(&format!("{SELECT} WHERE n.name=$1"), &[&email])?
            .as_ref()
            .map(decode)
            .transpose()
    }
    pub(super) fn users(&self) -> Result<Vec<User>> {
        all(&mut *self.conn()?)
    }
    pub(super) fn resolve(&self, addr: &str) -> Result<Option<User>> {
        let mut c = self.conn()?;
        let mut tx = c
            .build_transaction()
            .isolation_level(postgres::IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()?;
        let user = resolve_id(&mut tx, addr)?
            .map(|id| by_id(&mut tx, id))
            .transpose()?;
        tx.commit()?;
        Ok(user)
    }
    pub(super) fn create(&self, u: User) -> Result<()> {
        let mut c = self.conn()?;
        let mut tx = c.transaction()?;
        tx.batch_execute("LOCK TABLE account_names IN SHARE ROW EXCLUSIVE MODE")?;
        insert(&mut tx, &u)?;
        Ok(tx.commit()?)
    }
    pub(super) fn edit(
        &self,
        expected: &User,
        f: impl FnOnce(&mut User) -> Result<()>,
    ) -> Result<()> {
        let mut c = self.conn()?;
        let mut tx = c.transaction()?;
        // Serialize namespace edits and last-administrator decisions.
        tx.batch_execute("LOCK TABLE account_names IN SHARE ROW EXCLUSIVE MODE")?;
        let (id, mut u) = lock(&mut tx, &expected.email)?;
        ensure!(u.version == expected.version, StoreError::Busy);
        let was_admin = u.admin && !u.disabled;
        f(&mut u)?;
        ensure!(u.email == expected.email, StoreError::Busy);
        validate_fields(&u)?;
        if was_admin && (!u.admin || u.disabled) {
            ensure!(
                tx.query_opt(
                    "SELECT 1 FROM accounts WHERE id<>$1 AND is_admin AND NOT disabled LIMIT 1",
                    &[&id]
                )?
                .is_some(),
                StoreError::Busy
            );
        }
        tx.execute(
            "UPDATE accounts SET display_name=$2,password_hash=$3,auth_version=$4,is_admin=$5,
            disabled=$6,quota_bytes=$7 WHERE id=$1",
            &[
                &id,
                &u.name,
                &u.hash,
                &u.version,
                &u.admin,
                &u.disabled,
                &((u.quota_mb * MIB) as i64),
            ],
        )?;
        aliases(&mut tx, id, &u)?;
        tx.execute(
            "DELETE FROM sessions WHERE account_id=$1 AND auth_version<>$2",
            &[&id, &u.version],
        )?;
        Ok(tx.commit()?)
    }
    pub(super) fn delete_user(&self, u: &User) -> Result<()> {
        let mut c = self.conn()?;
        let mut tx = c.transaction()?;
        tx.batch_execute("LOCK TABLE account_names IN SHARE ROW EXCLUSIVE MODE")?;
        let (id, cur) = lock(&mut tx, &u.email)?;
        ensure!(cur.disabled && cur.version == u.version, StoreError::Busy);
        for r in tx.query(
            "SELECT id FROM delivery_jobs WHERE account_id=$1 ORDER BY id FOR UPDATE",
            &[&id],
        )? {
            queue::manage(&mut tx, r.get(0), QueueAction::Cancel)?;
        }
        tx.execute("DELETE FROM accounts WHERE id=$1", &[&id])?;
        Ok(tx.commit()?)
    }
    pub(super) fn folder(&self, u: &User, old: &str, new: &str) -> Result<()> {
        let mut c = self.conn()?;
        let mut tx = c.transaction()?;
        let (id, cur) = lock(&mut tx, &u.email)?;
        cur.check(u)?;
        if !new.is_empty() {
            ensure!(
                new.len() <= 100
                    && new.trim() == new
                    && !new.chars().any(char::is_control)
                    && !new.contains(['*', '%'])
                    && !cur.folders.iter().any(|s| s.eq_ignore_ascii_case(new))
                    && cur.folders.len() < 200,
                StoreError::Busy
            );
        }
        if !old.is_empty() {
            ensure!(
                !FOLDERS.contains(&old) && cur.folders.contains(old),
                StoreError::Busy
            );
            if new.is_empty() {
                ensure!(tx.execute("DELETE FROM mailboxes b WHERE account_id=$1 AND name=$2
                    AND NOT EXISTS(SELECT FROM mailbox_messages WHERE account_id=$1 AND mailbox_id=b.id)",
                    &[&id,&old])?==1,StoreError::Busy);
            } else {
                tx.execute(
                    "UPDATE mailboxes SET name=$3 WHERE account_id=$1 AND name=$2",
                    &[&id, &old, &new],
                )?;
            }
        } else if !new.is_empty() {
            tx.execute(
                "INSERT INTO mailboxes(account_id,name) VALUES($1,$2)",
                &[&id, &new],
            )?;
        }
        Ok(tx.commit()?)
    }
}
