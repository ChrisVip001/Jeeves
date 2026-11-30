use super::*;

fn store() -> (SettingsStore, tokio::sync::watch::Receiver<()>) {
    let (tx, rx) = tokio::sync::watch::channel(());
    let boot = Settings {
        max_concurrent_turns: 2,
        ..Settings::default()
    };
    (SettingsStore::new(boot.clone(), boot, tx), rx)
}

#[test]
fn a_write_is_seen_by_every_clone_and_boot_stays_as_started() {
    let (store, _rx) = store();
    let other = store.clone();
    store.update(|s| s.max_concurrent_turns = 5);
    assert_eq!(other.read(|s| s.max_concurrent_turns), 5);
    assert_eq!(other.shared().read().unwrap().max_concurrent_turns, 5);
    assert_eq!(store.boot().max_concurrent_turns, 2);
}

#[test]
fn home_reads_the_live_value() {
    let (store, _rx) = store();
    store.update(|s| s.home = PathBuf::from("/elsewhere"));
    assert_eq!(store.home(), PathBuf::from("/elsewhere"));
    assert_eq!(store.snapshot().home, PathBuf::from("/elsewhere"));
}

#[tokio::test]
async fn every_change_wakes_capacity_waiters() {
    let (store, mut rx) = store();
    rx.mark_unchanged();
    store.replace(Settings::default());
    rx.changed().await.unwrap();
    store.update(|s| s.max_concurrent_turns = 1);
    rx.changed().await.unwrap();
}
