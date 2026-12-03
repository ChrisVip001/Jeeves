//! Socket-level accounting across actual provider selection, partial usage and restarts.
use super::{completion, scripted_http};
use crate::turn::meter::{Grouped, for_owner};
use jeeves_provider::{
    CreateRequest, Message, Provider,
    fallback::{Fallback, Target},
};
use std::sync::Arc;

fn request() -> CreateRequest {
    CreateRequest {
        model: "fixture".into(),
        max_tokens: 16,
        messages: vec![Message::user_text("test")],
        system: None,
        reasoning: Default::default(),
        cache_prefix: None,
        tools: vec![],
    }
}

fn target(pool: &sqlx::SqlitePool, base: String, task: Option<&str>) -> Target {
    let resolved = jeeves_provider::resolve(&jeeves_config::Settings {
        provider: "openai".into(),
        api_key: Some("fixture".into()),
        base_url: Some(base),
        model: Some("fixture".into()),
        llm_retries: 0,
        ..Default::default()
    })
    .unwrap();
    let model = for_owner(pool, &resolved, "session", "turn", task, None, "execution");
    Target {
        label: "fixture".into(),
        client: model.client,
        model: model.model,
        small_model: model.small_model,
        vision: false,
        max_output_tokens: None,
        rescue_only: false,
    }
}

#[tokio::test]
async fn a_provider_switch_preserves_one_logical_id_and_each_physical_attempt() {
    let home = tempfile::tempdir().unwrap();
    let pool = jeeves_state::open(&home.path().join("db")).await.unwrap();
    let a = target(&pool, scripted_http(vec![(503, "busy".into())]).await, None);
    let b = target(
        &pool,
        scripted_http(vec![(200, completion("done"))]).await,
        None,
    );
    let chain = Grouped(Arc::new(Fallback::new(a, vec![b])));
    assert_eq!(chain.create(request()).await.unwrap().text(), "done");
    let rows: Vec<(i64,i64,i64,Option<i64>)> = sqlx::query_as("SELECT r.logical_request_id,r.id,a.http_status,a.input_tokens FROM model_requests r JOIN model_attempts a ON a.request_id=r.id ORDER BY a.id").fetch_all(&pool).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], (rows[1].0, rows[0].0, 503, None));
    assert_ne!(rows[0].1, rows[1].1);
    assert_eq!((rows[1].2, rows[1].3), (200, Some(1)));
}

#[tokio::test]
async fn missing_usage_survives_reopen_and_blocks_contact_under_a_token_cap() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("db");
    let pool = jeeves_state::open(&path).await.unwrap();
    sqlx::query(
        "INSERT INTO agent_tasks(id,title,budget_json) VALUES('task','meter','{\"tokens\":10}')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let mut answer: serde_json::Value = serde_json::from_str(&completion("done")).unwrap();
    answer["usage"] = serde_json::json!({"input_tokens":0});
    let first = target(
        &pool,
        scripted_http(vec![(200, answer.to_string())]).await,
        Some("task"),
    );
    assert!(
        first
            .client
            .create(request())
            .await
            .unwrap()
            .usage
            .incomplete
    );
    drop(first);
    pool.close().await;
    let pool = jeeves_state::open(&path).await.unwrap();
    let next = target(
        &pool,
        scripted_http(vec![(200, completion("unexpected"))]).await,
        Some("task"),
    );
    assert!(
        next.client
            .create(request())
            .await
            .unwrap_err()
            .to_string()
            .contains("unknown usage")
    );
    let attempts: Vec<(i64, Option<i64>, Option<i64>)> =
        sqlx::query_as("SELECT http_status,input_tokens,output_tokens FROM model_attempts")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(attempts, [(200, None, None)]);
}
