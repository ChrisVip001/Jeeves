//! Real local stores and an isolated home for tool behavior tests.
use crate::ToolCtx;

pub(crate) async fn ctx(session: &str) -> ToolCtx {
    let dir = tempfile::tempdir().expect("temp dir");
    let home = dir.path().to_path_buf();
    let pool = jeeves_state::open(&home.join("state.db"))
        .await
        .expect("open the store");
    let _ = dir.keep();
    ToolCtx::fixture(pool, home, session)
}
