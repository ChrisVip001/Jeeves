use crate::bundle::Bundle;
use jeeves_state::{Chat, Episodes, Facts};
use tempfile::TempDir;

pub(super) async fn stores() -> (TempDir, Facts, Episodes, Chat) {
    let home = tempfile::tempdir().unwrap();
    let pool = jeeves_state::open(&home.path().join("state.db"))
        .await
        .unwrap();
    (
        home,
        Facts::new(pool.clone()),
        Episodes::new(pool.clone()),
        Chat::new(pool),
    )
}

pub(super) async fn bundle_store(name: &str) -> (TempDir, Facts, Bundle) {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join(name);
    let pool = jeeves_state::open(&root.join("state.db")).await.unwrap();
    (home, Facts::new(pool), Bundle::new(&root))
}
