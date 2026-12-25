use super::*;
use std::fs;

struct Case {
    dir: tempfile::TempDir,
    host: GeneralHost,
    session: String,
    path: PathBuf,
}

impl Case {
    async fn open(name: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("private");
        fs::create_dir_all(home.join("general")).unwrap();
        fs::write(
            home.join("general/config.json"),
            json!({"api_base":"http://127.0.0.1:0","auth":"none"}).to_string(),
        )
        .unwrap();
        let host = GeneralHost::open(home).unwrap();
        let cwd = dir.path().join("work");
        fs::create_dir_all(cwd.join("src")).unwrap();
        let path = cwd.join(name);
        fs::write(&path, "original").unwrap();
        let session = host.create_session(&cwd, None).await.unwrap().meta.id;
        Self {
            dir,
            host,
            session,
            path,
        }
    }
    fn command(&self, value: Value) -> io::Result<Value> {
        self.host.follow_at(serde_json::from_value(value)?, 10)
    }
    fn create(&self) -> Value {
        let path = self.path.canonicalize().unwrap();
        let snap = self
            .command(json!({"action":"inspect","session":self.session,"path":path}))
            .unwrap();
        json!({"action":"create","session":self.session,"id":"work-1","title":"Review",
        "path":snap["path"],"version":snap["version"],"due_at":15})
    }
    fn edit(&self, change: Value) -> io::Result<Value> {
        self.command(json!({"action":"change","id":"work-1","revision":1,"change":change}))
    }
}

#[tokio::test]
async fn two_kinds_of_deliverables_eight_paths_each() {
    for name in ["src/code.rs", "quote.md"] {
        for case in [
            "same",
            "changed",
            "rescheduled",
            "revoked",
            "offline",
            "concurrent",
            "missing",
            "conflict",
        ] {
            let c = Case::open(name).await;
            assert!(
                !c.host.have_work().unwrap(),
                "ordinary session must stay on its original path"
            );
            let request = c.create();
            c.command(request.clone()).unwrap();
            assert!(c.command(request).is_err());
            assert!(c.host.delete_session(&c.session).await.is_err());
            assert!(c.host.purge_session(&c.session).await.is_err());
            assert_eq!(c.host.wake_at(14).unwrap(), 0);
            if case != "same" {
                fs::write(&c.path, "different").unwrap();
            }
            match case {
                "revoked" => {
                    c.edit(json!({"edit":"revoke"})).unwrap();
                }
                "rescheduled" | "conflict" => {
                    c.edit(json!({"edit":"reschedule","due_at":17})).unwrap();
                    assert_eq!(c.host.wake_at(15).unwrap(), 0);
                    if case == "conflict" {
                        assert!(c.edit(json!({"edit":"revoke"})).is_err());
                        assert!(
                            !c.host
                                .owner_account()
                                .unwrap()
                                .check_work("work-1", 1, 15, 15, |_, _| panic!(
                                    "stale occurrence must not touch the source"
                                ))
                                .unwrap()
                        );
                    }
                }
                "concurrent" => std::thread::scope(|scope| {
                    let other = GeneralHost::open(c.host.home()).unwrap();
                    let second = scope.spawn(|| c.host.wake_at(15).unwrap());
                    let first = other.wake_at(15).unwrap();
                    assert_eq!(first + second.join().unwrap(), 1);
                }),
                "missing" => fs::remove_file(&c.path).unwrap(),
                _ => {}
            }
            let at = match case {
                "rescheduled" | "conflict" => 17,
                "offline" => 120,
                _ => 15,
            };
            let reopened = GeneralHost::open(c.dir.path().join("private")).unwrap();
            reopened.wake_at(at).unwrap();
            assert_eq!(reopened.wake_at(at).unwrap(), 0);
            let view = reopened.follow_view(at).unwrap();
            let item = &view["items"][0];
            let checks = item["checks"].as_array().unwrap();
            let inbox = reopened.owner_account().unwrap().outbox().unwrap();
            assert_eq!(checks.len(), usize::from(case != "revoked"));
            assert_eq!(
                inbox.len(),
                usize::from(!matches!(case, "revoked" | "same"))
            );
            if case == "revoked" {
                assert_eq!(item["status"], "Revoked");
                reopened.delete_session(&c.session).await.unwrap();
                continue;
            }
            assert_eq!(checks[0]["at"], at);
            assert_eq!(
                checks[0]["finding"],
                match case {
                    "same" => "same",
                    "missing" => "unavailable",
                    _ => "changed",
                }
            );
            if !inbox.is_empty() {
                assert_eq!(checks[0]["notice"], inbox[0].id);
                assert_eq!(inbox[0].revision, if at == 17 { 2 } else { 1 });
                assert_eq!(inbox[0].due_at, if at == 17 { 17 } else { 15 });
            }
            assert_eq!(item["unread"], !inbox.is_empty());
        }
    }
}

#[tokio::test]
async fn approvals_bind_versions_and_scope_and_cannot_follow_links() {
    use std::os::unix::fs::symlink;
    let c = Case::open("src/note.md").await;
    let request = c.create();
    fs::write(&c.path, "changed after review").unwrap();
    assert!(c.command(request).is_err());
    let outside = c.dir.path().join("private");
    fs::write(outside.join("note.md"), "secret").unwrap();
    let root = c.dir.path().join("work");
    symlink(&outside, root.join("link")).unwrap();
    fs::hard_link(outside.join("note.md"), root.join("hard")).unwrap();
    for path in [
        "../private/note.md",
        "link/note.md",
        "hard",
        "/etc/hosts",
        "src",
        "./.git/config",
    ] {
        assert!(
            c.command(json!({"action":"inspect","session":c.session,"path":path}))
                .is_err()
        );
    }
    c.command(c.create()).unwrap();
    fs::rename(root.join("src"), root.join("moved")).unwrap();
    symlink(outside, root.join("src")).unwrap();
    c.host.wake_at(15).unwrap();
    let item = &c.host.follow_view(15).unwrap()["items"][0];
    assert_eq!(item["status"], "Paused");
    assert!(item["checks"][0]["observed"].is_null());
    assert_eq!(item["checks"][0]["finding"], "unavailable");
}

#[tokio::test]
async fn pause_and_acknowledge_do_not_lose_or_repost_notices() {
    let c = Case::open("quote.md").await;
    c.command(json!({"action":"create","id":"work-1","title":"Call","due_at":15}))
        .unwrap();
    c.edit(json!({"edit":"pause"})).unwrap();
    assert_eq!(c.host.wake_at(16).unwrap(), 0);
    let owner = c.host.owner_account().unwrap();
    owner
        .change_work("work-1", 2, Change::Reschedule { due_at: 17 }, 16)
        .unwrap();
    assert!(owner.outbox().unwrap().is_empty());
    assert_eq!(c.host.wake_at(17).unwrap(), 1);
    owner
        .change_work("work-1", 3, Change::Seen { through: 1 }, 17)
        .unwrap();
    assert_eq!(c.host.follow_view(17).unwrap()["items"][0]["unread"], false);
    assert_eq!(c.host.wake_at(18).unwrap(), 0);
    assert_eq!(owner.outbox().unwrap().len(), 1);
}

impl Case {
    fn react(&self, response: Value) -> Value {
        let mut request = self.create();
        request["options"] = json!({"on_change":true,"response":response});
        request
    }
    fn draft(&self) -> Value {
        let plan = self.host.draft_route(&self.session).unwrap().1;
        self.react(json!({"expires_at":minute()+120,"draft":{"instruction":"Update this","route":plan["route"]}}))
    }
    fn plan_now(&self, mut request: Value) {
        request["due_at"] = json!(minute() + 60);
        self.host.follow_request(request).unwrap();
        assert_eq!(self.host.wake_at(minute()).unwrap(), 0);
        fs::write(&self.path, "changed").unwrap();
        assert_eq!(self.host.wake_at(minute()).unwrap(), 1);
        assert_eq!(self.host.wake_at(minute()).unwrap(), 0);
    }
    fn result(&self) -> Value {
        self.host.follow_view(minute()).unwrap()["items"][0]["result"].clone()
    }
}

#[tokio::test]
async fn event_and_dispatch_require_current_grants_and_never_replay() {
    for case in ["expired", "lost", "revoke", "stale", "route", "held"] {
        let c = Case::open("report.md").await;
        let owner = c.host.owner_account().unwrap();
        let mut request = c.draft();
        let mut bad = request.clone();
        bad["options"]["response"]["draft"]["route"] = json!("another-model");
        assert!(c.command(bad).is_err());
        if case == "expired" {
            request["options"]["response"]["expires_at"] = json!(16);
            c.command(request).unwrap();
            fs::write(&c.path, "change").unwrap();
            assert_eq!(c.host.wake_at(11).unwrap(), 1);
        } else {
            c.plan_now(request);
        }
        assert_eq!(c.result()["outcome"], "queued");
        match case {
            "revoke" => owner
                .change_work("work-1", 1, Change::Revoke, minute())
                .unwrap(),
            "lost" => {
                assert!(owner.claim_response("work-1", 1).unwrap());
            }
            "held" => {
                let _leader = owner.worker_fence().unwrap().unwrap();
                assert!(owner.claim_response("work-1", 1).unwrap());
                assert_eq!(c.host.process_events().await.unwrap(), 0);
                assert_eq!(c.result()["outcome"], "running");
                owner
                    .change_work("work-1", 1, Change::Revoke, minute())
                    .unwrap();
                assert!(
                    owner
                        .response_input::<()>("work-1", 1, minute(), |_, _| panic!())
                        .is_err()
                );
            }
            "route" => {
                let path = c.host.session_path(&c.session).unwrap();
                let mut session: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                session["config"]["reasoning"] = json!("high");
                fs::write(path, session.to_string()).unwrap();
            }
            "stale" => fs::write(&c.path, "changed after observation").unwrap(),
            _ => {}
        }
        let expected = match case {
            "lost" | "held" => "unknown",
            "stale" => "stale",
            "revoke" => "cancelled",
            _ => "blocked",
        };
        assert_eq!(
            c.host.process_events().await.unwrap(),
            usize::from(case != "revoke")
        );
        let result = c.result();
        assert_eq!(result["outcome"], expected, "{case} {result}");
        assert_eq!(result["requests"], 0);
        assert!(c.host.read_artifact("work-1").is_err());
        assert_eq!(c.host.process_events().await.unwrap(), 0);
        assert_eq!(owner.outbox().unwrap().len(), 1);
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn isolated_check_uses_only_the_bound_copy_and_skips_model_on_success() {
    for (script, outcome) in [
        (
            "test \"$(cat src/code.rs)\" = changed && test -z \"$JEEVES_HOME\" && ! cat ../private/personal/account.db",
            "passed",
        ),
        ("echo mutated >src/code.rs", "blocked"),
        ("jeeves_nonexistent_check", "blocked"),
        ("echo 'sandbox-exec: quoted sample'", "passed"),
        ("exit 9", "failed"),
    ] {
        let c = Case::open("src/code.rs").await;
        let mut request = c.draft();
        let plan = &mut request["options"]["response"];
        plan["verify"] = json!(format!(
            "if cat '{}' >/dev/null 2>&1; then exit 13; fi; {script}",
            c.path.display()
        ));
        if outcome == "failed" {
            plan["draft"] = Value::Null;
        }
        c.plan_now(request);
        c.host.process_events().await.unwrap();
        let result = c.result();
        assert_eq!(result["outcome"], outcome, "{result}");
        assert_eq!(result["requests"], 0);
        assert_eq!(fs::read_to_string(&c.path).unwrap(), "changed");
    }
}

#[tokio::test]
async fn same_account_reconciles_weekly_plans_preferences_and_grant_changes() {
    let c = Case::open("report.md").await;
    let other = GeneralHost::open(c.host.home()).unwrap();
    let owner = c.host.owner_account().unwrap();
    owner
        .preference("private", 0, Some(("hidden", "elsewhere")), 10)
        .unwrap();
    let publish = |version: u64, requires: Value| {
        json!({"action":"publish","name":"review",
        "skill":{"message":format!("review {version}"),"version":version,"requires":requires}})
    };
    c.command(publish(1, json!([]))).unwrap();
    for (id, follow) in [("work-1", "Pinned"), ("other", "Live")] {
        let mut request = c.create();
        request["id"] = json!(id);
        request["options"] = json!({"weekly":{"name":"review","version":1,"follow":follow}});
        c.command(request).unwrap();
    }
    let view = other.follow_view(10).unwrap();
    assert_eq!(view["conflicts"][0]["ids"], json!(["other", "work-1"]));
    assert_eq!(view["preferences"], json!({}));
    let pref = json!({"action":"preference","key":"conflicts","revision":0,"value":"off"});
    assert_eq!(c.command(pref.clone()).unwrap()["conflicts"], json!([]));
    assert!(
        other
            .follow_at(serde_json::from_value(pref).unwrap(), 10)
            .is_err()
    );
    let cleared = c
        .command(json!({"action":"preference","key":"conflicts","revision":1,"value":null}))
        .unwrap();
    assert!(cleared["preferences"]["conflicts"]["source"].is_null());
    assert_eq!(cleared["conflicts"].as_array().unwrap().len(), 1);
    let policy = json!({"action":"policy","revision":0,"policy":{"utc_offset":0,"quiet":[17,19],"vacation_until":17}});
    c.command(policy.clone()).unwrap();
    assert!(
        other
            .follow_at(serde_json::from_value(policy).unwrap(), 10)
            .is_err()
    );
    c.command(publish(2, json!(["report"]))).unwrap();
    let view = other.follow_view(10).unwrap();
    assert_eq!(view["items"][0]["status"], "NeedsApproval");
    assert_eq!(view["items"][1]["status"], "Waiting");
    assert_eq!(other.wake_at(18).unwrap(), 0);
    fs::write(&c.path, "new").unwrap();
    assert_eq!(other.wake_at(19).unwrap(), 1);
    let approve = json!({"action":"change","id":"other","revision":1,"change":{"edit":"approve","version":2}});
    c.host
        .follow_at(serde_json::from_value(approve).unwrap(), 19)
        .unwrap();
    assert_eq!(c.host.wake_at(19).unwrap(), 1);
    let after = other.follow_view(19).unwrap();
    assert_eq!(after["items"][0]["checks"][0]["skill_version"], 2);
    assert_eq!(after["items"][1]["checks"][0]["skill_version"], 1);
    assert_eq!(after["metrics"]["late"], 2);
    assert_eq!(after["items"][1]["due_at"], 15 + 7 * 1440);
    assert_eq!(after["metrics"]["notices"], 2);
    assert_eq!(
        owner.view().unwrap().preferences["private"]
            .value
            .as_deref(),
        Some("hidden")
    );
}
