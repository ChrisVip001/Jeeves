//! Browser rows become protocol views here; the lease writes that accompany a session change stay
//! with the Runtime, while the SQL itself lives in `jeeves_state::browser`.
use anyhow::{Result, ensure};
use jeeves_protocol::{BrowserProviderKind, BrowserSessionView, ControlLeaseRef};
pub(super) use jeeves_state::browser::{self, Row};
use sqlx::SqlitePool;

/// One stored row → one protocol view. The lease is derived from the row id, never stored twice.
pub(super) fn view(row: Row) -> Result<BrowserSessionView> {
    let lease_id = crate::control_lease::browser_lease_id(&row.id);
    let handoff_reason = matches!(row.status.as_str(), "human" | "needsAttention").then(|| {
        row.error
            .clone()
            .unwrap_or_else(|| "Browser control changed".to_string())
    });
    Ok(BrowserSessionView {
        id: row.id,
        task_id: row.task_id,
        status: row.status,
        generation: row.generation,
        origins: serde_json::from_str(&row.origins_json)?,
        url: row.url,
        title: row.title,
        observed_at: row.observed_at,
        error: row.error,
        provider: match row.provider.as_str() {
            "chrome" => Some(BrowserProviderKind::Chrome),
            "cdpAttach" => Some(BrowserProviderKind::CdpAttach),
            _ => None,
        },
        profile_id: row.profile_id,
        lease: Some(ControlLeaseRef {
            lease_id,
            epoch: row.generation,
        }),
        handoff_reason,
    })
}
pub(super) async fn get(pool: &SqlitePool, task: &str) -> Result<Option<Row>> {
    browser::get(pool, task).await
}
pub(super) async fn list(pool: &SqlitePool, owner: &str) -> Result<Vec<Row>> {
    browser::list(pool, owner).await
}
pub(super) async fn create(
    pool: &SqlitePool,
    task: &str,
    owner: &str,
    origins: &[String],
    url: &str,
    profile_id: Option<&str>,
    provider: BrowserProviderKind,
) -> Result<Row> {
    let provider = match provider {
        BrowserProviderKind::Local => "local",
        BrowserProviderKind::CdpAttach => "cdpAttach",
        BrowserProviderKind::Chrome => "chrome",
    };
    let row = browser::insert(
        pool,
        task,
        owner,
        url,
        profile_id,
        provider,
        &serde_json::to_string(origins)?,
    )
    .await?;
    ensure!(
        row.status == "starting",
        "Close the existing browser before starting another"
    );
    crate::control_lease::upsert(
        pool,
        &crate::control_lease::browser_lease_id(&row.id),
        task,
        Some(owner),
        "browser",
        row.generation,
        &row.status,
        row.error.as_deref(),
    )
    .await?;
    Ok(row)
}
pub(super) async fn update(pool: &SqlitePool, row: &Row, expected: i32) -> Result<bool> {
    let changed = browser::update(pool, row, expected).await?;
    if changed {
        let owner = browser::owner_of(pool, &row.task_id, &row.id).await?;
        crate::control_lease::upsert(
            pool,
            &crate::control_lease::browser_lease_id(&row.id),
            &row.task_id,
            owner.as_deref(),
            "browser",
            row.generation,
            &row.status,
            row.error.as_deref(),
        )
        .await?;
    }
    Ok(changed)
}
pub(super) async fn hold_get(pool: &SqlitePool, task: &str) -> Result<Option<browser::Hold>> {
    browser::hold_get(pool, task).await
}
pub(super) async fn hold_clear(
    pool: &SqlitePool,
    task: &str,
    session: &str,
    generation: i32,
) -> Result<()> {
    ensure!(
        browser::hold_clear(pool, task, session, generation).await?,
        "Browser control changed before the fresh observation"
    );
    Ok(())
}
pub(super) async fn hold_capture(pool: &SqlitePool) -> Result<Vec<String>> {
    browser::hold_capture(pool).await
}
pub(crate) async fn is_held(pool: &SqlitePool, task: &str) -> Result<bool> {
    Ok(hold_get(pool, task).await?.is_some())
}
/// Origin only: a page URL can carry a token in its query, and this text reaches the UI.
pub(super) fn origin_of(url: &str) -> String {
    reqwest::Url::parse(url)
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_default()
}
