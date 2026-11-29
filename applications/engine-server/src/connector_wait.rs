//! Read-only polling for explicitly opted-in task input conditions.
#[cfg(test)]
pub use jeeves_assistant::connector_wait::calendar_candidate;
pub use jeeves_assistant::connector_wait::kind;

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Duration, Utc};
    use jeeves_state::external_waits::ExternalWaits;
    use serde_json::json;
    #[test]
    fn calendar_wait_matches_only_upcoming_timed_occurrences() {
        let now = DateTime::parse_from_rfc3339("2026-11-19T08:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let events = jeeves_connector::calendar::events_in_range(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:past\r\nDTSTART:20261119T075900Z\r\nDTEND:20261119T080200Z\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:all-day\r\nDTSTART;VALUE=DATE:20261119\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:later\r\nDTSTART:20261119T081600Z\r\nDTEND:20261119T082000Z\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:wanted\r\nDTSTART:20261119T080500Z\r\nDTEND:20261119T081000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            now - Duration::hours(1),
            now + Duration::hours(1),
            "UTC",
        )
        .unwrap();
        assert_eq!(calendar_candidate(&events, now).unwrap()["uid"], "wanted");
        assert!(kind("connector:email", "all").is_none());
    }

    #[tokio::test]
    async fn mail_baseline_survives_reopen_and_cannot_be_silently_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let pool = jeeves_state::open(&path).await.unwrap();
        let rows = ExternalWaits::new(pool.clone());
        rows.establish_mail_cursor("condition", "account-a", 41, 9)
            .await
            .unwrap();
        drop(rows);
        pool.close().await;
        let rows = ExternalWaits::new(jeeves_state::open(&path).await.unwrap());
        rows.establish_mail_cursor("condition", "account-b", 42, 10)
            .await
            .unwrap();
        assert_eq!(
            rows.mail_cursor("condition").await.unwrap(),
            Some(("account-a".into(), 41, 9))
        );
    }

    #[tokio::test]
    async fn a_calendar_fixture_wakes_only_the_explicitly_waiting_task() {
        use crate::input_wake_tests::{fixture, rpc};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (home, server, _model) = fixture().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/calendar.ics", listener.local_addr().unwrap());
        let start = (Utc::now() + Duration::minutes(5)).format("%Y%m%dT%H%M%SZ");
        let end = (Utc::now() + Duration::minutes(10)).format("%Y%m%dT%H%M%SZ");
        let past = (Utc::now() - Duration::minutes(5)).format("%Y%m%dT%H%M%SZ");
        let mut ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Fixture//EN\r\n".to_string();
        for index in 0..201 {
            ics.push_str(&format!("BEGIN:VEVENT\r\nUID:past-{index}\r\nDTSTART:{past}\r\nDTEND:{end}\r\nEND:VEVENT\r\n"));
        }
        ics.push_str(&format!("BEGIN:VEVENT\r\nUID:fixture-calendar\r\nDTSTAMP:20260101T000000Z\r\nDTSTART:{start}\r\nDTEND:{end}\r\nSUMMARY:Fixture\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"));
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let _ = stream.read(&mut request).await.unwrap();
            stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/calendar\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ics}",ics.len()).as_bytes()).await.unwrap();
        });
        std::fs::write(
            home.path().join("connectors.json"),
            json!({"calendar":{"url":url,"timezone":"UTC"}}).to_string(),
        )
        .unwrap();
        server
            .engine
            .tasks
            .create(jeeves_state::NewTask {
                id: "cal-task",
                session_id: Some("cal-chat"),
                title: "calendar fixture",
                goal_condition: None,
                goal_draft: None,
                acceptance_json: "[]",
                budget_json: "{}",
                cwd: None,
                max_rounds: 3,
                tier: None,
            })
            .await
            .unwrap();
        rpc(&server,"task/wait",json!({"taskId":"cal-task","source":"connector:calendar","eventKey":"upcoming-15m","description":"Wait for a timed occurrence"})).await.unwrap();
        rpc(
            &server,
            "task/start",
            json!({"taskId":"cal-task","message":"Wait for upcoming event"}),
        )
        .await
        .unwrap();
        let rows = ExternalWaits::new(server.engine.pool.clone());
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if rows
                    .get("cal-task")
                    .await
                    .unwrap()
                    .unwrap()
                    .consumed_run_id
                    .is_some()
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        let data = rows
            .get("cal-task")
            .await
            .unwrap()
            .unwrap()
            .payload_json
            .unwrap();
        assert!(data.contains("fixture-calendar"));
        assert!(
            rows.get("input-task")
                .await
                .unwrap()
                .unwrap()
                .event_id
                .is_none()
        );
    }
}
