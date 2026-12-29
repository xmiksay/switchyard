use super::*;

fn info(name: &str, labels: &[&str], capacity: usize) -> ConnInfo {
    ConnInfo {
        name: name.to_owned(),
        scope: Scope::Space,
        labels: labels.iter().map(|s| (*s).to_owned()).collect(),
        capacity,
        k8s: false,
    }
}

fn job(labels: &[&str]) -> Placement {
    Placement {
        scope: Scope::Space,
        labels: labels.iter().map(|s| (*s).to_owned()).collect(),
        runner: None,
        image: None,
    }
}

#[test]
fn jobs_wait_fifo_and_a_released_slot_takes_the_next() {
    let hub = Hub::default();
    let (tx, _rx) = mpsc::unbounded_channel();
    let (_, mut first) = hub.enqueue(job(&["a"]));
    let (_, mut second) = hub.enqueue(job(&["a"]));
    let runner = Uuid::new_v4();
    hub.connect(runner, info("r", &["a"], 1), tx).unwrap();
    let assigned = first.try_recv().expect("the oldest job is assigned");
    assert_eq!(assigned.runner.id, runner);
    assert!(second.try_recv().is_err(), "capacity 1");
    hub.release(assigned.runner.lease, false);
    assert!(second.try_recv().is_ok());
}

#[test]
fn the_least_busy_eligible_runner_wins_and_labels_filter() {
    let hub = Hub::default();
    let (tx, _rx) = mpsc::unbounded_channel();
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    hub.connect(a, info("a", &["x"], 2), tx.clone()).unwrap();
    hub.connect(b, info("b", &["x", "y"], 2), tx.clone())
        .unwrap();
    let (_, mut r1) = hub.enqueue(job(&["x"]));
    let (_, mut r2) = hub.enqueue(job(&["x"]));
    let (_, mut r3) = hub.enqueue(job(&["y"]));
    assert_eq!(r1.try_recv().unwrap().runner.id, a, "tie broken by name");
    assert_eq!(r2.try_recv().unwrap().runner.id, b, "least busy");
    assert_eq!(r3.try_recv().unwrap().runner.id, b, "only b has y");
    let (_, mut r4) = hub.enqueue(job(&["z"]));
    assert!(r4.try_recv().is_err());
    assert!(
        hub.connect(a, info("a", &[], 1), tx).is_none(),
        "already connected"
    );
}

#[test]
fn a_lease_is_the_runners_not_the_connections() {
    let hub = Hub::default();
    let (tx, _rx) = mpsc::unbounded_channel();
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    let conn = hub.connect(a, info("a", &[], 1), tx.clone()).unwrap();
    hub.connect(b, info("b", &["other"], 1), tx.clone())
        .unwrap();
    let (_, mut rx) = hub.enqueue(job(&[]));
    let mut assigned = rx.try_recv().unwrap();
    let lease = assigned.runner.lease;
    assert_eq!(assigned.runner.id, a);
    assert_eq!(
        hub.route(b, lease, LeaseMsg::Started),
        Route::Unknown { foreign: true }
    );
    hub.disconnect(a, conn);
    hub.connect(a, info("a", &[], 1), tx).unwrap();
    assert_eq!(hub.route(a, lease, LeaseMsg::Started), Route::Delivered);
    assert!(matches!(assigned.msgs.try_recv(), Ok(LeaseMsg::Started)));
    let (held, unknown) = hub.held(a, &BTreeSet::from([lease, Uuid::new_v4()]));
    assert_eq!((held.len(), unknown.len()), (1, 1));
    hub.lost(lease, "runner_lost");
    assert!(matches!(
        assigned.msgs.try_recv(),
        Ok(LeaseMsg::Lost("runner_lost"))
    ));
    assert_eq!(hub.route(a, lease, LeaseMsg::Started), Route::Ended);
    assert_eq!(
        hub.route(b, lease, LeaseMsg::Started),
        Route::Unknown { foreign: false },
        "ended for its own runner only"
    );
}

#[test]
fn a_cancelled_lease_is_ended_for_a_while_then_unknown() {
    let hub = Hub::new(std::time::Duration::from_millis(50));
    let (tx, mut conn_rx) = mpsc::unbounded_channel();
    let a = Uuid::new_v4();
    hub.connect(a, info("a", &[], 1), tx).unwrap();
    let (_, mut rx) = hub.enqueue(job(&[]));
    let lease = rx.try_recv().unwrap().runner.lease;
    hub.release(lease, true);
    assert!(matches!(
        conn_rx.try_recv(),
        Ok(ConnMsg::Frame(ServerFrame::Cancel { lease: l })) if l == lease
    ));
    let event = || LeaseMsg::Event {
        stream: crate::exec::Stream::Stdout,
        line: "late".into(),
    };
    assert_eq!(hub.route(a, lease, event()), Route::Ended);
    std::thread::sleep(std::time::Duration::from_millis(60));
    assert_eq!(
        hub.route(a, lease, event()),
        Route::Unknown { foreign: false }
    );
}

#[test]
fn an_assignment_nobody_took_frees_its_slot() {
    let hub = Hub::default();
    let (tx, _rx) = mpsc::unbounded_channel();
    let (_, gone) = hub.enqueue(job(&[]));
    drop(gone);
    let (_, mut first) = hub.enqueue(job(&[]));
    hub.connect(Uuid::new_v4(), info("r", &[], 1), tx).unwrap();
    let a = first.try_recv().expect("assigned");
    drop(a);
    let (_, mut next) = hub.enqueue(job(&[]));
    assert!(
        next.try_recv().is_ok(),
        "the abandoned lease's slot is free again"
    );
}

#[test]
fn kicking_a_runner_loses_its_leases_and_closes_it() {
    let hub = Hub::default();
    let (tx, mut conn_rx) = mpsc::unbounded_channel();
    let a = Uuid::new_v4();
    hub.connect(a, info("a", &[], 2), tx).unwrap();
    let (_, mut rx) = hub.enqueue(job(&[]));
    let mut assigned = rx.try_recv().unwrap();
    assert_eq!(hub.kick(a, ErrorCode::Revoked, "runner_revoked").len(), 1);
    assert!(matches!(
        assigned.msgs.try_recv(),
        Ok(LeaseMsg::Lost("runner_revoked"))
    ));
    assert!(matches!(
        conn_rx.try_recv(),
        Ok(ConnMsg::Close(ErrorCode::Revoked, _))
    ));
    assert_eq!(hub.status(a), (false, 0));
}

#[test]
fn a_relabelled_runner_dispatches_by_its_new_labels_and_name() {
    let hub = Hub::default();
    let (tx, _rx) = mpsc::unbounded_channel();
    let runner = Uuid::new_v4();
    hub.connect(runner, info("old", &["a", "b"], 2), tx)
        .unwrap();
    hub.update(runner, "new", &BTreeSet::from(["a".to_owned()]));
    let (_, mut on_b) = hub.enqueue(job(&["b"]));
    assert!(on_b.try_recv().is_err(), "label b is gone");
    let (_, mut on_a) = hub.enqueue(job(&["a"]));
    assert_eq!(on_a.try_recv().unwrap().runner.name, "new");
    hub.update(
        runner,
        "new",
        &BTreeSet::from(["a".to_owned(), "b".to_owned()]),
    );
    assert!(
        on_b.try_recv().is_ok(),
        "a waiting job is dispatched at once"
    );
}

#[test]
fn input_goes_only_to_the_runner_holding_the_lease() {
    let hub = Hub::default();
    let (tx_a, mut rx_a) = mpsc::unbounded_channel();
    let (tx_b, mut rx_b) = mpsc::unbounded_channel();
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    hub.connect(a, info("a", &["x"], 1), tx_a).unwrap();
    hub.connect(b, info("b", &["y"], 1), tx_b).unwrap();
    let (_, mut rx) = hub.enqueue(job(&["x"]));
    let assigned = rx.try_recv().unwrap();
    let lease = assigned.runner.lease;
    assert!(hub.send_input(lease, 1, "hi".into()));
    assert!(matches!(
        rx_a.try_recv(),
        Ok(ConnMsg::Frame(ServerFrame::Input { seq: 1, .. }))
    ));
    assert!(rx_b.try_recv().is_err(), "never another runner");
    assert!(
        !hub.send_input(Uuid::new_v4(), 2, "x".into()),
        "unknown lease"
    );
    hub.release(lease, false);
    assert!(!hub.send_input(lease, 3, "x".into()), "ended lease");
    // A turn of a foreign runner is unknown; of the holder delivered.
    let (_, mut rx) = hub.enqueue(job(&["y"]));
    let mut assigned = rx.try_recv().unwrap();
    let lease = assigned.runner.lease;
    let turn = || LeaseMsg::Turn(TurnReport::default());
    assert_eq!(
        hub.route(a, lease, turn()),
        Route::Unknown { foreign: true }
    );
    assert_eq!(hub.route(b, lease, turn()), Route::Delivered);
    assert!(matches!(assigned.msgs.try_recv(), Ok(LeaseMsg::Turn(_))));
    // So is a setup step's end (protocol v4).
    let setup = || {
        LeaseMsg::Setup(crate::runner::protocol::SetupReport {
            step: 0,
            exit_code: Some(0),
            timed_out: false,
            duration_ms: 1,
            commit: None,
        })
    };
    assert_eq!(
        hub.route(a, lease, setup()),
        Route::Unknown { foreign: true }
    );
    assert_eq!(hub.route(b, lease, setup()), Route::Delivered);
    assert!(matches!(assigned.msgs.try_recv(), Ok(LeaseMsg::Setup(_))));
}

#[test]
fn the_k8s_pool_takes_image_jobs_and_names_their_job() {
    let hub = Hub::default();
    let (tx, _rx) = mpsc::unbounded_channel();
    let pool = Uuid::new_v4();
    let mut k8s = info("k8s", &[], 1);
    k8s.k8s = true;
    hub.connect(pool, k8s, tx).unwrap();
    let (_, mut plain) = hub.enqueue(job(&[]));
    assert!(
        plain.try_recv().is_err(),
        "a job without an image waits for a daemon"
    );
    let mut boxed = job(&[]);
    boxed.image = Some("busybox".into());
    let (_, mut rx) = hub.enqueue(boxed);
    let assigned = rx.try_recv().expect("the pool takes it");
    assert_eq!(assigned.runner.id, pool);
    assert_eq!(
        assigned.runner.job,
        Some(crate::k8s::spec::job_name(assigned.runner.lease))
    );
}
