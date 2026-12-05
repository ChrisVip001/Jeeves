//! The memory center preserves readable data and reports a failed authoritative read.

#[tokio::test]
async fn manual_memory_reads_distinguish_absence_from_failed_storage() {
    use jeeves_protocol::methods;
    let home = tempfile::tempdir().unwrap();
    let pool = jeeves_state::open(&home.path().join("state.db"))
        .await
        .unwrap();
    let server = crate::Server::boot(
        pool,
        jeeves_config::Settings {
            home: home.path().into(),
            ..Default::default()
        },
    )
    .await;
    let index = home.path().join("memory/index.md");
    if index.is_file() {
        std::fs::remove_file(&index).unwrap();
    }
    let rpc = |method| crate::memory_center::handle(&server, method, None);
    assert_eq!(
        rpc(methods::MEMORY_INDEX).await.unwrap().unwrap()["catalog"],
        ""
    );
    std::fs::create_dir_all(&index).unwrap();
    assert!(rpc(methods::MEMORY_INDEX).await.unwrap().is_err());
    assert!(rpc(methods::SKILL_STATS).await.unwrap().is_ok());
    std::fs::create_dir(home.path().join("skill-hits.jsonl")).unwrap();
    assert!(rpc(methods::SKILL_STATS).await.unwrap().is_err());
    sqlx::query("ALTER TABLE context_rollups RENAME TO fixture_unavailable")
        .execute(&server.engine.pool)
        .await
        .unwrap();
    assert!(
        crate::memory_center::compact_session(&server, "default", None)
            .await
            .is_err()
    );
}
