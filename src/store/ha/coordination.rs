use super::*;
use std::net::IpAddr;

pub(super) fn renew(tx: &mut Transaction<'_>, id: i64, fence: &str) -> Result<()> {
    ensure!(
        tx.execute(
            "UPDATE pop_leases SET lease_until=clock_timestamp()+interval '90 seconds'
        WHERE account_id=$1 AND fence=$2::text::uuid AND lease_until>clock_timestamp()",
            &[&id, &fence]
        )? == 1,
        StoreError::LeaseLost
    );
    Ok(())
}

impl Backend {
    pub fn shared(&self) -> bool {
        matches!(self, Self::Shared(_))
    }

    pub fn allow_login(&self, ip: IpAddr) -> Result<bool> {
        let Self::Shared(db) = self else {
            return Ok(true);
        };
        blocking(|| {
            let scope = Sha256::digest(ip.to_canonical().to_string()).to_vec();
            let row=db.conn()?.query_opt("INSERT INTO login_limits AS l(scope_digest,attempts,expires_at)
                VALUES($1,1,clock_timestamp()+interval '60 seconds')
                ON CONFLICT(scope_digest) DO UPDATE SET
                  attempts=CASE WHEN l.expires_at<=clock_timestamp() THEN 1 ELSE l.attempts+1 END,
                  expires_at=CASE WHEN l.expires_at<=clock_timestamp() THEN EXCLUDED.expires_at ELSE l.expires_at END
                WHERE l.expires_at<=clock_timestamp() OR l.attempts<20 RETURNING attempts",&[&scope])?;
            Ok(row.is_some())
        })
    }

    pub fn save_session(&self, key: &str, u: &User, seconds: i64) -> Result<()> {
        let Self::Shared(db) = self else {
            bail!(StoreError::Unavailable)
        };
        blocking(|| {
            let digest = Sha256::digest(key.as_bytes()).to_vec();
            ensure!(
                db.conn()?.execute(
                    "INSERT INTO sessions(token_digest,account_id,auth_version,expires_at)
                SELECT $1,a.id,a.auth_version,clock_timestamp()+$4::bigint*interval '1 second'
                FROM accounts a JOIN account_names n ON n.account_id=a.id
                WHERE n.is_primary AND n.name=$2 AND a.auth_version=$3 AND NOT a.disabled",
                    &[&digest, &u.email, &u.version, &seconds]
                )? == 1,
                StoreError::Unavailable
            );
            Ok(())
        })
    }
    pub fn session(&self, key: &str) -> Result<Option<User>> {
        let Self::Shared(db) = self else {
            bail!(StoreError::Unavailable)
        };
        blocking(|| {
            let digest = Sha256::digest(key.as_bytes()).to_vec();
            let row = db.conn()?.query_opt(
                &format!(
                    "{} JOIN sessions s ON s.account_id=a.id
                WHERE s.token_digest=$1 AND s.auth_version=a.auth_version AND NOT a.disabled
                AND s.expires_at>clock_timestamp() AND s.revoked_at IS NULL",
                    accounts::SELECT
                ),
                &[&digest],
            )?;
            row.as_ref().map(accounts::decode).transpose()
        })
    }
    pub fn logout(&self, key: &str) -> Result<()> {
        let Self::Shared(db) = self else {
            bail!(StoreError::Unavailable)
        };
        blocking(|| {
            db.conn()?.execute(
                "DELETE FROM sessions WHERE token_digest=$1",
                &[&Sha256::digest(key.as_bytes()).to_vec()],
            )?;
            Ok(())
        })
    }

    pub fn pop_acquire(&self, u: &User) -> Result<String> {
        let Self::Shared(db) = self else {
            return Ok(String::new());
        };
        blocking(|| {
            let fence = Uuid::new_v4().to_string();
            let n=db.conn()?.execute("INSERT INTO pop_leases AS l(account_id,fence,lease_until)
                SELECT a.id,$3::text::uuid,clock_timestamp()+interval '90 seconds'
                FROM accounts a JOIN account_names n ON n.account_id=a.id
                WHERE n.is_primary AND n.name=$1 AND a.auth_version=$2 AND NOT a.disabled
                ON CONFLICT(account_id) DO UPDATE SET fence=EXCLUDED.fence,lease_until=EXCLUDED.lease_until
                WHERE l.lease_until<=clock_timestamp()",&[&u.email,&u.version,&fence])?;
            ensure!(n == 1, StoreError::Busy);
            Ok(fence)
        })
    }
    pub fn pop_renew(&self, fence: &str) -> Result<()> {
        let Self::Shared(db) = self else {
            return Ok(());
        };
        blocking(|| {
            ensure!(
                db.conn()?.execute(
                    "UPDATE pop_leases SET lease_until=clock_timestamp()+interval '90 seconds'
                WHERE fence=$1::text::uuid AND lease_until>clock_timestamp()",
                    &[&fence]
                )? == 1,
                StoreError::LeaseLost
            );
            Ok(())
        })
    }
    pub fn pop_release(&self, fence: &str) -> Result<()> {
        let Self::Shared(db) = self else {
            return Ok(());
        };
        blocking(|| {
            db.conn()?.execute(
                "DELETE FROM pop_leases WHERE fence=$1::text::uuid",
                &[&fence],
            )?;
            Ok(())
        })
    }
    pub fn pop_change(
        &self,
        fence: &str,
        u: &User,
        ids: &[u32],
        change: Change<'_>,
    ) -> Result<Vec<Msg>> {
        match self {
            Self::Local(db) => db.change(u, ids, change),
            Self::Shared(db) => blocking(|| db.change_fenced(u, ids, change, Some(fence))),
        }
    }
}
