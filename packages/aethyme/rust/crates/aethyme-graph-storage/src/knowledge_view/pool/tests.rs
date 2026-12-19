use super::super::tests::base;
use super::*;
use std::sync::atomic::AtomicBool;

#[test]
fn knowledge_pool_pins_live_views_and_fences_old_writers() {
    let (key, snap) = base();
    let pool = Pool::new(1);
    let cancel = AtomicBool::new(false);
    let (epoch, empty) = pool.inspect_key(&key).unwrap();
    assert!(empty.is_none());
    let make = || Generation::build(key.clone(), &snap, &cancel).unwrap().0;
    let shared = pool.publish(epoch, make()).unwrap();
    let second = pool.publish(epoch, make()).unwrap();
    assert!(Arc::ptr_eq(&shared, &second));
    let view = shared.session(&key, "a").unwrap();
    drop((shared, second));
    let result = pool.reclaim(1, false).unwrap();
    assert_eq!((result.resident, result.pinned, result.removed), (1, 1, 0));
    drop(view);
    assert_eq!(pool.reclaim(1, true).unwrap().selected, 1);
    assert_eq!(pool.reclaim(0, false).unwrap().removed, 0);
    assert_eq!(pool.reclaim(1, false).unwrap().removed, 1);
    assert!(matches!(pool.publish(epoch, make()), Err(Refusal::Stale)));
    assert!(pool.inspect_key(&key).unwrap().1.is_none());
}

#[test]
fn knowledge_pool_zero_budget_never_accepts_a_generation() {
    let (key, snap) = base();
    let pool = Pool::new(0);
    let (generation, _) = Generation::build(key, &snap, &AtomicBool::new(false)).unwrap();
    assert!(matches!(pool.publish(0, generation), Err(Refusal::Full)));
}

#[test]
fn knowledge_pool_coalesces_thousand_cold_requests_then_pins_one_copy() {
    let (key, snap) = base();
    let pool = Pool::new(1);
    let Admission::Build(first) = pool.prepare(&key).unwrap() else {
        panic!("no first builder")
    };
    for _ in 1..1000 {
        assert!(matches!(pool.prepare(&key), Ok(Admission::Building)));
    }
    let changed = Key {
        repository: "other".into(),
        ..key.clone()
    };
    assert!(matches!(pool.prepare(&changed), Err(Refusal::Full)));
    assert_eq!(pool.reclaim(1, true).unwrap().building, 1);
    drop(first);
    assert_eq!(pool.reclaim(1, true).unwrap().building, 0);
    let Admission::Build(build) = pool.prepare(&key).unwrap() else {
        panic!("abandoned slot was not recycled")
    };
    let (generation, _) = Generation::build(key.clone(), &snap, &AtomicBool::new(false)).unwrap();
    let shared = build.publish(generation).unwrap();
    let mut views = Vec::new();
    for i in 0..1000 {
        let Admission::Hit(pin) = pool.prepare(&key).unwrap() else {
            panic!("rebuild")
        };
        assert!(Arc::ptr_eq(&pin, &shared));
        views.push(pin.session(&key, &i.to_string()).unwrap());
    }
    drop(shared);
    assert_eq!(pool.reclaim(1, false).unwrap().pinned, 1);
    drop(views);
    assert_eq!(pool.reclaim(1, false).unwrap().removed, 1);
}

#[test]
fn knowledge_pool_wrong_generation_and_late_cleanup_release_build_slots() {
    let (key, snap) = base();
    let pool = Pool::new(2);
    let other = Key {
        repository: "other".into(),
        ..key.clone()
    };
    let make = || {
        Generation::build(key.clone(), &snap, &AtomicBool::new(false))
            .unwrap()
            .0
    };
    let Admission::Build(build) = pool.prepare(&other).unwrap() else {
        panic!()
    };
    assert!(matches!(build.publish(make()), Err(Refusal::Stale)));
    let Admission::Build(build) = pool.prepare(&other).unwrap() else {
        panic!()
    };
    pool.publish(0, make()).unwrap();
    assert_eq!(pool.reclaim(1, false).unwrap().removed, 1);
    let candidate = Generation::build(other, &snap, &AtomicBool::new(false))
        .unwrap()
        .0;
    assert!(matches!(build.publish(candidate), Err(Refusal::Stale)));
    assert_eq!(pool.reclaim(1, true).unwrap().building, 0);
}
