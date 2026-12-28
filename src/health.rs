//! Readiness is a recent successful check, not proof that the next commit will succeed.
//! Keep a single probe in flight: a stuck writer must not create a blocking task per GET.
use crate::{
    App,
    store::{Attempt, MailStore},
};
use serde_json::{Value, json};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(5);
const MAX_AGE: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct Health {
    draining: std::sync::atomic::AtomicBool,
    last_ok: Mutex<Option<Instant>>,
    checks: AtomicU64,
    failures: AtomicU64,
    sent: AtomicU64,
    temporary: AtomicU64,
    permanent: AtomicU64,
}

impl Health {
    pub fn drain(&self) {
        self.draining
            .store(true, std::sync::atomic::Ordering::Release);
    }
    pub fn draining(&self) -> bool {
        self.draining.load(std::sync::atomic::Ordering::Acquire)
    }
    pub fn ready(&self) -> bool {
        if self.draining() {
            return false;
        }
        self.last_ok
            .lock()
            .unwrap()
            .is_some_and(|at| at.elapsed() < MAX_AGE)
    }

    fn record_probe(&self, start: Instant, ok: bool) {
        let healthy = ok && start.elapsed() < MAX_AGE;
        *self.last_ok.lock().unwrap() = healthy.then_some(start);
        self.checks.fetch_add(1, Relaxed);
        if !healthy {
            self.failures.fetch_add(1, Relaxed);
        }
    }

    pub fn record_attempt(&self, result: Attempt) {
        match result {
            Attempt::Sent => &self.sent,
            Attempt::Temporary => &self.temporary,
            Attempt::Permanent => &self.permanent,
        }
        .fetch_add(1, Relaxed);
    }

    /// Aggregate process counters only; not part of the public probes.
    pub fn metrics(&self) -> Value {
        json!({
            "ready": self.ready(),
            "checks": self.checks.load(Relaxed),
            "failed_checks": self.failures.load(Relaxed),
            "outbound_sent": self.sent.load(Relaxed),
            "outbound_temporary": self.temporary.load(Relaxed),
            "outbound_permanent": self.permanent.load(Relaxed),
        })
    }
}

pub async fn monitor(a: App) {
    while !a.health.draining() {
        let app = a.clone();
        let start = Instant::now();
        let ok = matches!(
            tokio::task::spawn_blocking(move || app.db.probe()).await,
            Ok(Ok(()))
        );
        a.health.record_probe(start, ok);
        tokio::time::sleep(INTERVAL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draining_cannot_be_undone_by_a_late_probe() {
        let h = Health::default();
        h.record_probe(Instant::now(), true);
        assert!(h.ready());
        h.drain();
        h.record_probe(Instant::now(), true);
        assert!(!h.ready());
    }

    #[test]
    fn fails_closed_on_startup_failure_and_staleness() {
        let h = Health::default();
        assert!(!h.ready());
        h.record_probe(Instant::now(), true);
        assert!(h.ready());
        h.record_probe(Instant::now(), false);
        assert!(!h.ready());
        h.record_probe(Instant::now() - MAX_AGE, true);
        assert!(!h.ready());
        h.record_probe(Instant::now(), true);
        assert!(h.ready());
        *h.last_ok.lock().unwrap() = Some(Instant::now() - MAX_AGE);
        assert!(!h.ready());
        assert_eq!(h.checks.load(Relaxed), 4);
        assert_eq!(h.failures.load(Relaxed), 2);
    }
}
