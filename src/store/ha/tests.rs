use super::super::tests::{address, config, domain, local, submit};
use super::*;
use std::{
    env,
    net::{IpAddr, Ipv4Addr},
    sync::Barrier,
};

fn remote(b: &Backend) -> &Remote {
    let Backend::Shared(r) = b else {
        unreachable!()
    };
    r
}
fn connect(c: &HaConfig) -> Result<Backend> {
    Ok(Backend::Shared(Remote::open(c)?))
}
fn expired(db: &Backend, table: &str) -> Result<()> {
    assert!(matches!(table, "delivery_jobs" | "pop_leases"));
    remote(db).conn()?.execute(
        &format!("UPDATE {table} SET lease_until=clock_timestamp()-interval '1 second'"),
        &[],
    )?;
    Ok(())
}

#[test]
fn shared_backend_rejects_insecure_or_incomplete_configuration() {
    let mut settings = HaConfig {
        socket_dir: PathBuf::new(),
        port: 0,
        database: String::new(),
        role: String::new(),
        pool_size: 0,
        endpoint: String::new(),
        bucket: String::new(),
        region: String::new(),
    };
    assert!(settings.validate().is_err());
    settings.socket_dir = std::env::temp_dir();
    settings.pool_size = 2;
    assert!(settings.validate().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "only via the isolated disposable-cluster harness"]
async fn isolated_replicas() -> Result<()> {
    ensure!(env::var_os("HA_DISPOSABLE").is_some() && env::temp_dir().join("isolated").is_file());
    let cfg = config();
    let c = HaConfig {
        socket_dir: env::temp_dir(),
        port: env::var("PGPORT")?.parse()?,
        database: env::var("PGDATABASE")?,
        role: env::var("PGUSER")?,
        pool_size: 4,
        endpoint: env::var("HA_ENDPOINT")?,
        bucket: env::var("HA_BUCKET")?,
        region: env::var("HA_REGION")?,
    };
    let source = env::temp_dir().join(token());
    let reverse = env::temp_dir().join(token());
    let (u, dest, raw) = {
        let src = Store::open(&source)?;
        let u = local(&src, &cfg);
        let dest = local(&src, &cfg);
        let alias = address(&cfg.domains[0]);
        src.edit(&dest, |v| {
            v.aliases.push(alias.clone());
            Ok(())
        })?;
        let raw = submit(
            &src,
            &cfg,
            &u,
            &[alias, dest.email.clone(), address(&domain())],
        )?;
        assert_eq!(src.list(&dest, None)?.len(), 1);
        let j = src.jobs()?.pop().unwrap();
        let claim = src.claim(&j.id)?.unwrap();
        src.settle(&claim, Attempt::Temporary)?;
        (u, dest, raw)
    };
    let snapshot = Sha256::digest(fs::read(source.join(DATABASE_FILE))?);
    let (a, b) = tokio::task::block_in_place(|| -> Result<_> {
        let a = connect(&c)?;
        let b = connect(&c)?;
        remote(&a).import(&source)?;
        remote(&b).verify(&source)?;
        assert!(remote(&a).import(&source).is_err());
        assert!(remote(&b).export(&source).is_err());
        Ok((Arc::new(a), Arc::new(b)))
    })?;
    assert!(snapshot == Sha256::digest(fs::read(source.join(DATABASE_FILE))?));
    a.probe()?;
    b.probe()?;
    let m = b.list(&dest, None)?.pop().unwrap();
    assert!(b.get(&dest, m.uid)?.1 == raw);
    let alias = b.user(&dest.email)?.unwrap().aliases.pop().unwrap();
    assert!(a.resolve(&alias)?.unwrap().email == dest.email);
    assert!(
        a.create(User::new(alias, token(), token(), false, 1))
            .is_err()
    );
    let key = token();
    a.save_session(&key, &u, 60)?;
    assert!(b.session(&key)?.is_some());
    b.logout(&key)?;
    assert!(a.session(&key)?.is_none());
    a.save_session(&key, &u, -1)?;
    assert!(b.session(&key)?.is_none());
    a.logout(&key)?;
    let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
    for i in 0..20 {
        assert!(if i % 2 == 0 {
            a.allow_login(ip)?
        } else {
            b.allow_login(ip)?
        });
    }
    assert!(!a.allow_login(ip)?);
    tokio::task::block_in_place(|| {
        remote(&a)
            .conn()?
            .execute(
                "UPDATE login_limits SET expires_at=clock_timestamp()-interval '1 second'",
                &[],
            )
            .map_err(anyhow::Error::from)
    })?;
    assert!(b.allow_login(ip)?);
    let lease = a.pop_acquire(&dest)?;
    assert!(b.pop_acquire(&dest).is_err());
    a.pop_renew(&lease)?;
    tokio::task::block_in_place(|| expired(&b, "pop_leases"))?;
    let next = b.pop_acquire(&dest)?;
    assert!(
        a.pop_change(&lease, &dest, &[m.uid], Change::Delete)
            .is_err()
    );
    a.pop_release(&lease)?;
    b.pop_change(
        &next,
        &dest,
        &[m.uid],
        Change::Flags {
            set: SEEN,
            clear: 0,
        },
    )?;
    b.pop_release(&next)?;

    let j = a.jobs()?.pop().unwrap();
    a.manage(&j.id, QueueAction::Retry)?;
    let gate = Arc::new(Barrier::new(2));
    let race = |db: Arc<Backend>| {
        let gate = gate.clone();
        let id = j.id.clone();
        tokio::task::spawn_blocking(move || {
            gate.wait();
            db.claim(&id)
        })
    };
    let (left, right) = tokio::join!(race(a.clone()), race(b.clone()));
    let mut winners = [left??, right??].into_iter().flatten();
    let old = winners.next().unwrap();
    assert!(winners.next().is_none());
    assert!(b.spool(&old)? == raw);
    assert!(a.manage(&j.id, QueueAction::Cancel).is_err());
    tokio::task::block_in_place(|| expired(&b, "delivery_jobs"))?;
    let current = b.claim(&j.id)?.unwrap();
    assert!(a.spool(&old).is_err() && a.settle(&old, Attempt::Sent).is_err());
    b.settle(&current, Attempt::Temporary)?;
    assert!(a.claim(&j.id)?.is_none());
    a.manage(&j.id, QueueAction::Retry)?;
    let last = b.claim(&j.id)?.unwrap();
    b.settle(&last, Attempt::Permanent)?;
    assert!(a.jobs()?[0].next == 0);
    a.manage(&j.id, QueueAction::Retry)?;
    a.settle(&a.claim(&j.id)?.unwrap(), Attempt::Sent)?;
    assert!(b.jobs()?.is_empty());

    let gate = Arc::new(Barrier::new(2));
    let write = |db: Arc<Backend>, flag: u8| {
        let gate = gate.clone();
        let u = dest.clone();
        tokio::task::spawn_blocking(move || {
            gate.wait();
            db.change(
                &u,
                &[m.uid],
                Change::Flags {
                    set: flag,
                    clear: 0,
                },
            )
        })
    };
    let (left, right) = tokio::join!(write(a.clone(), STAR), write(b.clone(), ANSWERED));
    left??;
    right??;
    assert_eq!(a.get(&dest, m.uid)?.0.flags, SEEN | STAR | ANSWERED);
    let mut over_limit = raw.clone();
    over_limit.resize(MIB as usize + 1, b' ');
    let before = b.user(&dest.email)?.unwrap();
    let err = a.append(&dest, "INBOX", 0, &over_limit, None).unwrap_err();
    assert!(err.downcast_ref::<StoreError>() == Some(&StoreError::Quota));
    let after = b.user(&dest.email)?.unwrap();
    assert!(before.used == after.used && before.count == after.count && before.next == after.next);
    let folder = token();
    a.folder(&dest, "", &folder)?;
    let copy = a
        .change(&dest, &[m.uid], Change::Copy(&folder))?
        .pop()
        .unwrap();
    assert!(b.folder(&dest, &folder, "").is_err());
    let renamed = token();
    b.folder(&dest, &folder, &renamed)?;
    assert!(a.get(&dest, copy.uid)?.0.folder == renamed);
    let moved = b
        .change(&dest, &[copy.uid], Change::Move("INBOX"))?
        .pop()
        .unwrap();
    assert!(moved.uid > copy.uid);
    a.folder(&dest, &renamed, "")?;
    a.change(&dest, &[moved.uid], Change::Delete)?;
    let draft = a.append(&u, "Drafts", DRAFT, &raw, None)?;
    let draft = b.append(&u, "Drafts", DRAFT, &raw, Some(draft))?;
    let submit = |targets: &[String], draft: Option<u32>| {
        a.deliver(
            &cfg,
            Delivery::Submission { sender: &u, draft },
            &u.email,
            targets,
            &raw,
        )
    };
    let missing = address(&cfg.domains[0]);
    assert!(submit(&[dest.email.clone(), missing], Some(draft)).is_err());
    assert!(b.get(&u, draft)?.1 == raw);
    let targets = vec![dest.email.clone(), dest.email.clone(), address(&domain())];
    assert_eq!(submit(&targets, Some(draft))?, 1);
    assert_eq!(submit(&targets, None)?, 1);
    assert_eq!(b.list(&dest, None)?.len(), 3);
    assert_eq!(b.jobs()?.len(), 2);
    assert!(b.get(&u, draft).is_err());
    assert!(tokio::task::block_in_place(|| remote(&b).verify(&source)).is_err());
    tokio::task::block_in_place(|| -> Result<()> {
        let r = remote(&a);
        let record = r.conn()?.query_one(
            "SELECT id::text,request_digest,queued_count FROM deliveries LIMIT 1",
            &[],
        )?;
        assert_eq!(
            r.confirm(record.get(0), record.get(1))?,
            record.get::<_, i32>(2) as usize
        );
        assert!(r.confirm(record.get(0), token().as_bytes()).is_err());
        r.conn()?.batch_execute(
            "UPDATE message_blobs SET changed_at=clock_timestamp()-interval '2 hours'",
        )?;
        assert!(r.collect()? > 0);
        assert_eq!(r.collect()?, 0);
        Ok(())
    })?;
    let gate = Arc::new(Barrier::new(2));
    let append = |db: Arc<Backend>| {
        let gate = gate.clone();
        let u = dest.clone();
        let raw = raw.clone();
        tokio::task::spawn_blocking(move || {
            gate.wait();
            db.append(&u, "INBOX", 0, &raw, None)
        })
    };
    let (left, right) = tokio::join!(append(a.clone()), append(b.clone()));
    assert_ne!(left??, right??);
    assert_eq!(a.list(&dest, None)?.len(), 5);
    let damaged = env::temp_dir().join("damage");
    fs::write(&damaged, [])?;
    assert!(b.get(&dest, m.uid).is_err());
    fs::remove_file(damaged)?;
    assert!(a.get(&dest, m.uid)?.1 == raw);
    a.save_session(&key, &u, 60)?;
    b.edit(&u, |v| {
        v.version = token();
        Ok(())
    })?;
    assert!(a.session(&key)?.is_none());
    assert!(a.append(&u, "Drafts", 0, &raw, None).is_err());
    tokio::task::block_in_place(|| -> Result<()> {
        remote(&b).export(&reverse)?;
        remote(&a).verify(&reverse)?;
        let src = Store::open(&reverse)?;
        assert!(src.user(&dest.email)?.unwrap().validity == dest.validity);
        assert!(src.get(&dest, m.uid)?.1 == raw);
        Ok(())
    })?;
    let admin = User::new(
        env::var("HA_TEST_LOGIN")?,
        token(),
        crate::hash(&env::var("HA_TEST_PASSWORD")?)?,
        true,
        10,
    );
    a.create(admin)?;
    Ok(())
}
