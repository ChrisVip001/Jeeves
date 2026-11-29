//! Rebuild durable task context from normalized records, independently of chat summaries.
use crate::Server;
use jeeves_protocol::ErrorObject;

pub(crate) async fn load(
    server: &Server,
    turn_id: &str,
    session_id: &str,
) -> Result<String, ErrorObject> {
    jeeves_runtime::task_handoff::load(server, turn_id, session_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn missing_constraints_or_foreign_execution_context_are_rejected() {
        let home = tempfile::tempdir().unwrap();
        let pool = jeeves_state::open(&home.path().join("state.db"))
            .await
            .unwrap();
        let server = Server::boot(
            pool.clone(),
            jeeves_config::Settings {
                home: home.path().into(),
                ..Default::default()
            },
        )
        .await;
        server
            .engine
            .tasks
            .create(jeeves_state::NewTask {
                id: "task",
                session_id: Some("owner"),
                title: "contract",
                goal_condition: None,
                goal_draft: None,
                acceptance_json: "[]",
                budget_json: "{}",
                cwd: None,
                max_rounds: 1,
                tier: None,
            })
            .await
            .unwrap();
        server
            .engine
            .runs
            .start("run", "task", Some("work"), Some("execution"))
            .await
            .unwrap();
        assert!(load(&server, "execution", "another-work").await.is_err());
        assert!(
            load(&server, "ordinary-chat", "owner")
                .await
                .unwrap()
                .is_empty()
        );
        let before = load(&server, "execution", "work").await.unwrap();
        assert!(before.contains("Durable task handoff"));
        server
            .engine
            .events
            .append(
                "task",
                Some("run"),
                "edit_check",
                Some("[check build] exit 1"),
            )
            .await
            .unwrap();
        for (id, tool, input) in [
            ("edit-op", "edit", r#"{"path":"src/lib.rs"}"#),
            (
                "todo-op",
                "todo_write",
                r#"{"todos":[{"content":"finish tests","status":"pending"}]}"#,
            ),
        ] {
            sqlx::query("INSERT INTO tool_operations(id,task_id,run_id,turn_id,session_id,round_id,execution_key,tool_use_id,tool,input_json,input_digest,status,output_preview) VALUES(?, 'task', 'run', 'execution', 'work', 'round', ?, ?, ?, ?, 'digest', 'succeeded', 'recorded')")
                .bind(id).bind(format!("legacy:{id}")).bind(id).bind(tool).bind(input).execute(&pool).await.unwrap();
        }
        let restored = load(&server, "execution", "work").await.unwrap();
        assert!(restored.contains("[check build] exit 1"));
        assert!(restored.contains("src/lib.rs"));
        assert!(restored.contains("finish tests"));
        server
            .engine
            .runs
            .start("ambiguous", "task", Some("work"), Some("execution"))
            .await
            .unwrap();
        assert!(load(&server, "execution", "work").await.is_err());
        sqlx::query("DELETE FROM task_runs WHERE id='ambiguous'")
            .execute(&pool)
            .await
            .unwrap();
        for (acceptance, budget) in [
            ("null", "{}"),
            (r#"[{"kind":"fileExist","path":"report.md"}]"#, "{}"),
            ("[]", r#"{"tokens":-1}"#),
            ("[]", r#"{"tokens":"ten"}"#),
        ] {
            sqlx::query("UPDATE agent_tasks SET acceptance_json=?,budget_json=? WHERE id='task'")
                .bind(acceptance)
                .bind(budget)
                .execute(&pool)
                .await
                .unwrap();
            assert!(
                load(&server, "execution", "work").await.is_err(),
                "invalid contract: {acceptance} {budget}"
            );
        }
        sqlx::query("UPDATE agent_tasks SET acceptance_json='invalid JSON' WHERE id='task'")
            .execute(&pool)
            .await
            .unwrap();
        let error = load(&server, "execution", "work").await.unwrap_err();
        assert!(error.message.contains("execution stopped"));
    }
}
