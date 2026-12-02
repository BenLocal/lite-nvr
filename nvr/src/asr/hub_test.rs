use tokio_util::sync::CancellationToken;

use super::AsrHub;

/// A hub with a `'static` lifetime, as `tap_guard` requires. Leaked on purpose:
/// each test needs its own isolated hub, and the global `OnceLock` one can only
/// be installed once per process.
fn leaked_hub() -> &'static AsrHub {
    Box::leak(Box::new(AsrHub::new_for_test()))
}

#[test]
fn register_and_unregister_tap_frees_slot_for_restart() {
    let hub = leaked_hub();
    let epoch = hub
        .register("cam1", CancellationToken::new())
        .expect("first register");
    assert!(hub.is_running("cam1"));
    assert!(hub.register("cam1", CancellationToken::new()).is_none());

    assert!(hub.unregister_tap("cam1", epoch));
    assert!(!hub.is_running("cam1"));
    assert!(hub.register("cam1", CancellationToken::new()).is_some());
}

#[test]
fn stale_epoch_unregister_does_not_evict_replacement_tap() {
    let hub = leaked_hub();
    let epoch1 = hub
        .register("cam1", CancellationToken::new())
        .expect("epoch1");
    assert!(hub.unregister("cam1"));

    let epoch2 = hub
        .register("cam1", CancellationToken::new())
        .expect("epoch2");
    assert_ne!(epoch1, epoch2);

    assert!(
        !hub.unregister_tap("cam1", epoch1),
        "stale epoch must not evict replacement tap"
    );
    assert!(hub.is_running("cam1"));

    assert!(hub.unregister_tap("cam1", epoch2));
    assert!(!hub.is_running("cam1"));
}

#[test]
fn tap_guard_unregisters_on_drop_and_ignores_replaced_tap() {
    let hub = leaked_hub();
    let epoch1 = hub
        .register("cam1", CancellationToken::new())
        .expect("epoch1");
    let guard1 = hub.tap_guard("cam1".to_string(), epoch1);
    drop(guard1);
    assert!(!hub.is_running("cam1"));

    // Simulate a panic unwinding while a TapGuard is held.
    let epoch_panic = hub
        .register("cam1", CancellationToken::new())
        .expect("epoch_panic");
    let guard_panic = hub.tap_guard("cam1".to_string(), epoch_panic);
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _guard = guard_panic;
        panic!("simulated tap panic");
    }));
    assert!(panicked.is_err());
    assert!(!hub.is_running("cam1"));

    // Simulate `/stop` + restart while an older tap still holds its guard.
    let epoch2 = hub
        .register("cam1", CancellationToken::new())
        .expect("epoch2");
    let stale_guard = hub.tap_guard("cam1".to_string(), epoch2);
    assert!(hub.unregister("cam1"));
    let epoch3 = hub
        .register("cam1", CancellationToken::new())
        .expect("epoch3");
    let _active_guard = hub.tap_guard("cam1".to_string(), epoch3);

    drop(stale_guard);
    assert!(
        hub.is_running("cam1"),
        "dropping a stale guard must not unregister replacement tap"
    );
}
