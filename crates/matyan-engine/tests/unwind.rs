//! A panic inside an engine operation leaves no lock held and no operation counted, so a
//! long-lived process (the MCP server, the TUI) that catches it can go on (review part 8).

mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use common::Fixture;
use matyan_engine::clock::Clock;
use matyan_engine::{CreateRequest, TestClock};

/// A clock that panics on its next reading once armed.
#[derive(Debug)]
struct PanicClock {
    inner: TestClock,
    armed: Arc<AtomicBool>,
}

impl Clock for PanicClock {
    fn now_ms(&self) -> u64 {
        if self.armed.swap(false, Ordering::SeqCst) {
            panic!("test clock panic");
        }
        self.inner.now_ms()
    }
}

#[test]
fn a_panic_in_an_operation_leaves_no_lock_and_no_open_operation() {
    let f = Fixture::dir_mode();
    let armed = Arc::new(AtomicBool::new(false));
    let mut opts = f.options(None);
    opts.env.matyan_lock_timeout = Some("2".into());
    opts.clock = Arc::new(PanicClock {
        inner: f.clock.clone(),
        armed: armed.clone(),
    });
    let mut e = matyan_engine::Engine::open(opts).expect("open");
    let id = e
        .create(&CreateRequest {
            title: "Panics".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;

    armed.store(true, Ordering::SeqCst);
    let r = catch_unwind(AssertUnwindSafe(|| e.comment(&id, "never written", None)));
    assert!(r.is_err(), "the clock panicked inside the operation");
    assert!(!armed.load(Ordering::SeqCst), "the clock was read");

    // Another writer gets the lock at once (a held lock would end in E_LOCKED after 2 s).
    let mut human = f.human();
    human
        .comment(&id, "from the human", None)
        .expect("lock is free");
    // The engine that panicked runs its next operation in full: its refresh sees the human's
    // note (a counted operation would skip the refresh), and it can write again.
    let notes = e.ticket(&id).unwrap().notes;
    assert!(
        notes.iter().any(|n| n.body == "from the human"),
        "{notes:?}"
    );
    e.comment(&id, "after the panic", None)
        .expect("writes again");
}
