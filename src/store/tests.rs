use super::*;
use crate::Config;
use std::{path::PathBuf, sync::Barrier, thread};

struct Scratch(PathBuf);

impl Scratch {
    fn create() -> Self {
        let dir = std::env::temp_dir().join(token());
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

pub(super) fn label() -> String {
    getrandom::u64().unwrap().to_string()
}

pub(super) fn domain() -> String {
    [label(), label()].join(".")
}

pub(super) fn address(domain: &str) -> String {
    [label(), domain.to_owned()].join("@")
}

pub(super) fn local(db: &Store, cfg: &Config) -> User {
    let u = User::new(address(&cfg.domains[0]), token(), token(), false, 1);
    db.create(u.clone()).unwrap();
    u
}

pub(super) fn config() -> Config {
    Config {
        domains: vec![domain()],
        direct_mx: true,
        ..Config::default()
    }
}

pub(super) fn submit(
    db: &Store,
    cfg: &Config,
    sender: &User,
    targets: &[String],
) -> Result<Vec<u8>> {
    // Exercise the write path only. No listeners, worker, DNS or transport.
    let raw = mail_builder::MessageBuilder::new()
        .from(sender.email.as_str())
        .text_body(token())
        .write_to_vec()?;
    db.deliver(
        cfg,
        Delivery::Submission {
            sender,
            draft: None,
        },
        &sender.email,
        targets,
        &raw,
    )?;
    Ok(raw)
}

fn enqueue(db: &Store) -> (Job, Vec<u8>) {
    let cfg = config();
    let sender = local(db, &cfg);
    let raw = submit(db, &cfg, &sender, &[address(&domain())]).unwrap();
    let mut jobs = db.jobs().unwrap();
    assert_eq!(jobs.len(), 1);
    (jobs.pop().unwrap(), raw)
}

#[test]
fn delivery_rolls_back_all_recipients_and_preserves_original_bytes() {
    let dir = Scratch::create();
    let db = Store::open(&dir.0).unwrap();
    db.probe().unwrap();
    let cfg = config();
    let sender = local(&db, &cfg);
    let dest = local(&db, &cfg);
    let mut targets = vec![
        dest.email.clone(),
        address(&domain()),
        address(&cfg.domains[0]),
    ];
    assert!(submit(&db, &cfg, &sender, &targets).is_err());
    assert!(db.list(&sender, None).unwrap().is_empty());
    assert!(db.list(&dest, None).unwrap().is_empty());
    assert!(db.jobs().unwrap().is_empty());
    let tx = db.0.begin_read().unwrap();
    assert!(tx.open_table(RAW).unwrap().iter().unwrap().next().is_none());
    assert!(
        tx.open_table(SPOOL)
            .unwrap()
            .iter()
            .unwrap()
            .next()
            .is_none()
    );
    drop(tx);

    targets.pop();
    targets.push(dest.email.clone());
    let raw = submit(&db, &cfg, &sender, &targets).unwrap();
    assert_eq!(db.jobs().unwrap().len(), 1);
    assert_eq!(db.list(&dest, None).unwrap().len(), 1);
    let uid = db.list(&dest, None).unwrap()[0].uid;
    let copied = db.change(&dest, &[uid], Change::Copy(FOLDERS[3])).unwrap();
    let moved = db.change(&dest, &[uid], Change::Move(FOLDERS[5])).unwrap();
    assert!(uid < copied[0].uid && copied[0].uid < moved[0].uid);
    assert!(db.get(&dest, uid).is_err());
    assert!(db.get(&dest, copied[0].uid).unwrap().1 == raw);
    db.change(&dest, &[copied[0].uid], Change::Delete).unwrap();
    drop(db);
    let db = Store::open(&dir.0).unwrap();
    assert!(db.get(&dest, moved[0].uid).unwrap().1 == raw);
    assert_eq!(
        db.user(&dest.email).unwrap().unwrap().used,
        raw.len() as u64
    );
}

#[test]
fn competing_claims_are_exclusive_and_admin_cannot_race() {
    let dir = Scratch::create();
    let db = Store::open(&dir.0).unwrap();
    let (j, raw) = enqueue(&db);
    let start = Barrier::new(2);
    let claim = thread::scope(|scope| {
        let run = || {
            start.wait();
            db.claim(&j.id).unwrap()
        };
        let a = scope.spawn(run);
        let b = scope.spawn(run);
        match (a.join().unwrap(), b.join().unwrap()) {
            (Some(c), None) | (None, Some(c)) => c,
            _ => panic!("expected one lease holder"),
        }
    });
    assert!(db.spool(&claim).unwrap() == raw);
    for action in [QueueAction::Retry, QueueAction::Cancel] {
        assert!(matches!(
            db.manage(&j.id, action)
                .unwrap_err()
                .downcast_ref::<StoreError>(),
            Some(StoreError::Busy)
        ));
    }
    db.settle(&claim, Attempt::Sent).unwrap();
    assert!(db.jobs().unwrap().is_empty());
    assert!(db.claim(&j.id).unwrap().is_none());
    assert!(db.settle(&claim, Attempt::Sent).is_err());
    assert!(
        db.0.begin_read()
            .unwrap()
            .read_blob(Blob::Spool(&j.id))
            .is_err()
    );
}

#[test]
fn expired_owner_cannot_commit_even_after_restart_or_takeover() {
    let dir = Scratch::create();
    let db = Store::open(&dir.0).unwrap();
    let (j, _) = enqueue(&db);
    let first = db.claim(&j.id).unwrap().unwrap();
    drop(db);
    let db = Store::open(&dir.0).unwrap();
    assert!(db.claim(&j.id).unwrap().is_none());
    // Advance only the persisted deadline, never the host clock.
    let tx = db.0.begin_write().unwrap();
    {
        let mut leases = tx.open_table(queue::LEASES).unwrap();
        let mut value: serde_json::Value =
            from_slice(leases.get(j.id.as_str()).unwrap().unwrap().value()).unwrap();
        value["until"] = now().into();
        leases
            .insert(j.id.as_str(), to_vec(&value).unwrap().as_slice())
            .unwrap();
    }
    tx.commit().unwrap();
    assert!(db.spool(&first).is_err());
    assert!(db.settle(&first, Attempt::Sent).is_err());
    let second = db.claim(&j.id).unwrap().unwrap();
    assert!(db.settle(&first, Attempt::Temporary).is_err());
    assert!(db.spool(&second).is_ok());
    db.settle(&second, Attempt::Sent).unwrap();
}

#[test]
fn backoff_terminal_and_manual_retry_remain_distinct() {
    let dir = Scratch::create();
    let db = Store::open(&dir.0).unwrap();
    let (j, _) = enqueue(&db);
    let claim = db.claim(&j.id).unwrap().unwrap();
    db.settle(&claim, Attempt::Temporary).unwrap();
    let after = db.jobs().unwrap().pop().unwrap();
    assert!(after.next > now() && after.tries == 1);
    assert!(db.claim(&j.id).unwrap().is_none());
    db.manage(&j.id, QueueAction::Retry).unwrap();
    let next = db.claim(&j.id).unwrap().unwrap();
    assert_eq!(next.job().tries, 0);
    db.settle(&next, Attempt::Permanent).unwrap();
    assert_eq!(db.jobs().unwrap()[0].next, 0);
    assert!(db.claim(&j.id).unwrap().is_none());
    db.manage(&j.id, QueueAction::Cancel).unwrap();
    assert!(db.jobs().unwrap().is_empty());
}

#[test]
fn quota_failure_is_typed_and_atomic() {
    let dir = Scratch::create();
    let db = Store::open(&dir.0).unwrap();
    let cfg = config();
    let sender = local(&db, &cfg);
    let dest = local(&db, &cfg);
    db.edit(&dest, |u| {
        u.used = u.quota_mb * MIB;
        Ok(())
    })
    .unwrap();
    let Err(err) = submit(&db, &cfg, &sender, &[dest.email]) else {
        panic!("expected quota failure");
    };
    assert_eq!(err.downcast_ref::<StoreError>(), Some(&StoreError::Quota));
    assert!(db.list(&sender, None).unwrap().is_empty());
}

#[test]
fn legacy_queue_survives_lease_table_creation_and_probes_do_not_repair() {
    let dir = Scratch::create();
    let db = Store::open(&dir.0).unwrap();
    let (j, raw) = enqueue(&db);
    let tx = db.0.begin_write().unwrap();
    tx.delete_table(queue::LEASES).unwrap();
    tx.commit().unwrap();
    for _ in 0..2 {
        assert_eq!(
            db.probe().unwrap_err().downcast_ref::<StoreError>(),
            Some(&StoreError::Unavailable)
        );
    }
    drop(db);

    let db = Store::open(&dir.0).unwrap();
    db.probe().unwrap();
    let claim = db.claim(&j.id).unwrap().unwrap();
    assert!(db.spool(&claim).unwrap() == raw);
    db.settle(&claim, Attempt::Sent).unwrap();
}
