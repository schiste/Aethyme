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
