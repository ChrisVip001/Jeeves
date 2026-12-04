//! Terminal conversation — the path bare `jeeves` takes.
//!
//! A protocol client like the web and desktop shells: it connects to the resident Runtime's
//! `<home>/runtime.sock` and speaks only JSON-RPC. The Runtime owns state.db and the turn loop,
//! so the terminal never opens the database and sees exactly what the other shells see. With
//! no Runtime running it says so and exits; it does not start one.
//!
//! No readline: line-based stdin suffices; arrow-key history is the shell's job.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use jeeves_client::RuntimeClient;
use jeeves_protocol::{ServerNotification, TurnStartParams, TurnStartedNotification, methods};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader, Stdin};

use crate::runtime_conn::Runtime;

/// The long-lived conversation every shell shares.
const MAIN_SESSION: &str = "jeeves-main";

type Input = BufReader<Stdin>;

const HELP: &str = "\nCommands:\n  /memory [term]  see what was remembered recently (with a term: search it)\n  /compact [focus] fold earlier turns into the summary now (the last two turns stay in context)\n  /quit          quit (/exit works too)\nAny other input is sent to Jeeves as a message.\n/goal <condition>   set a goal (it auto-continues while unmet); /goal clear removes it\n/model          see the configured models; /model use <name> switches; /model add <name> <provider> [model] [--env VAR] [--vision] adds one\n/cwd [path]     show or set this session's working directory (/cwd clear clears it); relative paths resolve against it\n/route          see the model routing table; /route auto|fixed switches mode; /route set <tier> <profile> edits the mapping";

/// Enters the terminal conversation with the Runtime serving `home`.
pub async fn run(home: &Path) -> Result<()> {
    let runtime = Runtime::connect(home).await?;
    let _: Value = runtime
        .call(
            methods::SESSION_CAPABILITIES,
            json!({
                "platform": "cli",
                "transport": "unix-socket",
                "clientVersion": env!("CARGO_PKG_VERSION"),
                "protocolVersion": jeeves_protocol::PROTOCOL_VERSION,
                "features": ["streaming", "approval"],
            }),
        )
        .await
        .map_err(anyhow::Error::msg)?;
    let _: Value = runtime
        .call(methods::SESSION_MAIN, json!({}))
        .await
        .map_err(anyhow::Error::msg)?;

    println!("Jeeves — your personal assistant. /help for commands, /quit to leave.");
    println!();

    let session_id = MAIN_SESSION;
    let mut cwd: Option<PathBuf> = None;
    let mut stdin = BufReader::new(tokio::io::stdin());
    let mut line = String::new();

    loop {
        print!("you> ");
        std::io::stdout().flush()?;
        line.clear();
        if stdin.read_line(&mut line).await? == 0 {
            break;
        }
        let input = line.trim().to_string();
        if input.is_empty() {
            continue;
        }

        match input.as_str() {
            "/quit" | "/exit" | "/q" => break,
            "/help" => println!("{HELP}"),
            s if s.starts_with("/memory") => show_memory(&runtime, s).await,
            s if s.starts_with("/compact") => compact(&runtime, session_id, s).await,
            s if s.starts_with("/goal") => set_goal(&runtime, session_id, s).await,
            s if s.starts_with("/cwd") => cwd = set_cwd(cwd, s),
            s if s.starts_with("/model") => models(&runtime, s).await,
            s if s.starts_with("/route") => route_cmd(&runtime, s).await,
            s if s.starts_with('/') => {
                println!("Unknown command {s}. /help lists them.");
            }
            message => chat_turn(&runtime, &mut stdin, session_id, cwd.as_ref(), message).await,
        }
    }
    runtime.close().await?;
    println!("Bye.");
    Ok(())
}

/// `/cwd` — this session's working directory (session-level working-directory).
/// Validated in the command (bad paths reported before the turn); every turn carries it.
fn set_cwd(cwd: Option<std::path::PathBuf>, input: &str) -> Option<std::path::PathBuf> {
    let rest = input.trim_start_matches("/cwd").trim();
    if rest.is_empty() {
        return match &cwd {
            Some(path) => {
                println!("This turn's working directory: {}", path.display());
                cwd
            }
            None => {
                println!(
                    "This turn's working directory: unset (Jeeves's own directory when it started). Set one with /cwd <absolute path>."
                );
                cwd
            }
        };
    }
    if rest == "clear" || rest == "reset" {
        println!("Cleared this turn's working directory.");
        return None;
    }
    let path = std::path::PathBuf::from(rest);
    if !path.is_absolute() || !path.is_dir() {
        println!("'{rest}' must be an existing absolute path — nothing was set.");
        return cwd;
    }
    println!("This turn's working directory is now {}", path.display());
    Some(path)
}

/// `/route` — auto-pick a model by task tier (the tier abstraction).
///
/// Same discipline as `/model`: **only humans reach here**. Routing is server-side
/// policy; the model has no model-switching tool; a human pin (profile) wins.
async fn route_cmd(runtime: &Runtime, input: &str) {
    use jeeves_config::routes::{TIERS, routes_path};
    use jeeves_protocol::{ModelProfilesResponse, ModelRoutesResponse, ModelRoutesSaveParams};

    let path = routes_path(&runtime.home);
    let table: ModelRoutesResponse = match runtime.call(methods::MODEL_ROUTES, json!({})).await {
        Ok(table) => table,
        Err(why) => {
            println!("Could not read the routing table: {why}");
            return;
        }
    };
    let rest: Vec<&str> = input.split_whitespace().collect();

    match rest.get(1).copied() {
        None => {
            println!("Mode: {} ({})", table.mode, path.display());
            for tier in TIERS {
                let mapped = table
                    .routes
                    .iter()
                    .find(|route| route.tier == tier)
                    .and_then(|route| route.profile_id.as_deref());
                println!("  {tier:<10} → {}", mapped.unwrap_or("(default chain)"));
            }
            println!(
                "Default chain: reasoning/fast → chat → active; change it with /route set <tier> <profile>."
            );
        }
        Some(mode @ ("auto" | "fixed")) => {
            let save = ModelRoutesSaveParams {
                mode: mode.to_string(),
                routes: table.routes,
            };
            match runtime
                .call::<ModelRoutesResponse>(methods::MODEL_ROUTES_SAVE, save)
                .await
            {
                Ok(saved) => println!(
                    "Switched to {} — re-read every turn, effective immediately.",
                    saved.mode
                ),
                Err(why) => println!("Could not write {}: {why}", path.display()),
            }
        }
        Some("set") => {
            let (Some(tier), Some(profile_id)) = (rest.get(2).copied(), rest.get(3).copied())
            else {
                println!("Usage: /route set <fast|chat|reasoning> <profile> (/model lists them)");
                return;
            };
            if !TIERS.contains(&tier) {
                println!("There are only three tiers: fast / chat / reasoning.");
                return;
            }
            let known = runtime
                .call::<ModelProfilesResponse>(methods::MODEL_PROFILES, json!({}))
                .await
                .map(|r| r.profiles.iter().any(|p| p.id == profile_id))
                .unwrap_or(false);
            if !known {
                println!("There is no model profile named '{profile_id}' — /model lists them.");
                return;
            }
            let mut routes: Vec<_> = table
                .routes
                .into_iter()
                .filter(|route| route.tier != tier)
                .collect();
            routes.push(jeeves_protocol::TierRoute {
                tier: tier.to_string(),
                profile_id: Some(profile_id.to_string()),
            });
            let save = ModelRoutesSaveParams {
                mode: table.mode,
                routes,
            };
            match runtime
                .call::<ModelRoutesResponse>(methods::MODEL_ROUTES_SAVE, save)
                .await
            {
                Ok(_) => {
                    println!("{tier} → {profile_id} (re-read every turn, effective immediately)")
                }
                Err(why) => println!("Could not write {}: {why}", path.display()),
            }
        }
        Some(other) => {
            println!(
                "Unknown subcommand '{other}'. /route shows the table, /route auto|fixed switches mode, /route set <tier> <profile> edits the mapping."
            );
        }
    }
}

/// `/model` — multiple model profiles: list, switch, add, remove.
///
/// Same discipline as `/goal`: **only humans reach here**. The model has no
/// `model/*` tools or keys — if it could rewire Jeeves's provider, it could rehome itself.
async fn models(runtime: &Runtime, input: &str) {
    let rest: Vec<&str> = input.split_whitespace().collect();
    let sub = rest.get(1).copied().unwrap_or("list");

    match sub {
        "list" | "ls" => {
            let response: jeeves_protocol::ModelProfilesResponse =
                match runtime.call(methods::MODEL_PROFILES, json!({})).await {
                    Ok(response) => response,
                    Err(why) => {
                        println!("Could not read the model profiles: {why}");
                        return;
                    }
                };
            if response.profiles.is_empty() {
                println!(
                    "No model is configured yet. Add one with /model add <name> <provider> [model] [--env VAR];\n                     then /model ls and /model use <name> to switch. model/list shows every provider id (including \
                     ones added in <home>/models-catalog.json)."
                );
                return;
            }
            for profile in &response.profiles {
                let mark = if profile.active { "*" } else { " " };
                let model = profile.model.as_deref().unwrap_or("(provider default)");
                let key = profile.key_source.as_deref().unwrap_or("no key needed");
                let vision = match profile.vision {
                    Some(true) => "vision",
                    Some(false) => "text only",
                    None => "follow the provider",
                };
                println!(
                    " {mark} {:<12} {:<12} {:<24} {:<10} key: {key}",
                    profile.id, profile.provider, model, vision
                );
            }
            println!("(* = in effect)");
        }

        "use" => {
            let Some(id) = rest.get(2) else {
                println!("Usage: /model use <name>");
                return;
            };
            match save_model(
                runtime,
                jeeves_protocol::ModelSaveParams {
                    id: id.to_string(),
                    provider: None,
                    model: None,
                    small_model: None,
                    base_url: None,
                    api_key: None,
                    key_env: None,
                    vision: None,
                    capabilities: None,
                    make_active: Some(true),
                },
            )
            .await
            {
                Ok(response) => println!(
                    "Switched to {} ({}).",
                    response.id,
                    response
                        .current
                        .unwrap_or_else(|| "not configured yet".to_string())
                ),
                Err(why) => println!("Could not switch: {why}"),
            }
        }

        "add" => {
            let id = rest.get(2).copied().unwrap_or("").to_string();
            let provider = rest.get(3).map(|s| s.to_string());
            if id.is_empty() || provider.is_none() {
                println!(
                    "Usage: /model add <name> <provider> [model] [--env VAR] [--key KEY] [--url endpoint] \
                     [--vision|--no-vision]\n\
                     e.g. /model add ds deepseek deepseek-v4.1-flash --env DEEPSEEK_API_KEY --vision"
                );
                return;
            }
            let mut model = None;
            let mut key_env = None;
            let mut api_key = None;
            let mut base_url = None;
            let mut vision = None;
            let mut positionals = 0;
            let mut i = 4;
            while i < rest.len() {
                match rest[i] {
                    "--vision" => {
                        vision = Some(true);
                        i += 1;
                    }
                    "--no-vision" => {
                        vision = Some(false);
                        i += 1;
                    }
                    "--env" => {
                        key_env = rest.get(i + 1).map(|s| s.to_string());
                        i += 2;
                    }
                    "--key" => {
                        api_key = rest.get(i + 1).map(|s| s.to_string());
                        i += 2;
                    }
                    "--url" => {
                        base_url = rest.get(i + 1).map(|s| s.to_string());
                        i += 2;
                    }
                    other => {
                        positionals += 1;
                        if positionals == 1 {
                            model = Some(other.to_string());
                        } else {
                            println!(
                                "Unexpected argument '{other}' — for anything else use --key / --env."
                            );
                        }
                        i += 1;
                    }
                }
            }
            match save_model(
                runtime,
                jeeves_protocol::ModelSaveParams {
                    id,
                    provider,
                    model,
                    small_model: None,
                    base_url,
                    api_key,
                    key_env,
                    vision,
                    capabilities: None,
                    make_active: Some(true),
                },
            )
            .await
            {
                Ok(response) => println!(
                    "Saved {} ({}), now in effect. The key is stored in: {}\n\
                     (keychain = the system keychain; file = plaintext fallback, see limitations)",
                    response.id,
                    response
                        .current
                        .unwrap_or_else(|| "not configured yet".to_string()),
                    response.key_stored_in,
                ),
                Err(why) => println!("Could not store it: {why}"),
            }
        }

        "rm" | "remove" => {
            let Some(id) = rest.get(2) else {
                println!("Usage: /model rm <name>");
                return;
            };
            let remove = jeeves_protocol::ModelRemoveParams { id: id.to_string() };
            match runtime
                .call::<jeeves_protocol::ModelRemoveResponse>(methods::MODEL_REMOVE, remove)
                .await
            {
                Ok(response) if response.removed => println!("Deleted {id}."),
                Ok(_) => println!("There is no profile named {id}."),
                Err(why) => println!("Could not remove the profile cleanly: {why}"),
            }
        }

        other => println!(
            "Unknown /model {other}. Options: ls / use <name> / add <name> <provider> [model] / rm <name>"
        ),
    }
}

async fn save_model(
    runtime: &Runtime,
    params: jeeves_protocol::ModelSaveParams,
) -> Result<jeeves_protocol::ModelSaveResponse, String> {
    runtime.call(methods::MODEL_SAVE, params).await
}

/// `/goal <condition>` attaches the condition to this session's task (creating the task if
/// there is none); `/goal clear` (or bare `/goal`) takes it off, and the task stays behind as a
/// single-turn one.
///
/// Goals are **human-only**: the model cannot see this path, so "the model
/// assigning itself work" isn't forbidden here — it simply doesn't exist. There is no separate
/// goal record any more (0.17): the condition is a column on the task row, so the card and the
/// loop read exactly what this command wrote.
async fn set_goal(runtime: &Runtime, session_id: &str, input: &str) {
    let condition = input.trim_start_matches("/goal").trim();
    let cleared = condition.is_empty() || condition.eq_ignore_ascii_case("clear");
    let params = jeeves_protocol::TaskGoalSetParams {
        session_id: session_id.to_string(),
        condition: (!cleared).then(|| condition.to_string()),
    };
    let row: jeeves_protocol::TaskGoalSetResponse =
        match runtime.call(methods::TASK_GOAL_SET, params).await {
            Ok(row) => row,
            Err(why) => {
                println!("Could not change the goal: {why}");
                return;
            }
        };

    let Some(goal) = row.goal_condition else {
        println!("Goal cleared (this session has no goal now).");
        return;
    };
    println!(
        "Goal set: {goal}\n(up to {} automatic continuations; the reason it stops is printed here every time;\n  /goal clear removes it at any point)",
        row.max_rounds.unwrap_or_default()
    );
}

/// Asks for one approval: print a preview, read a line of answer, send it back.
///
/// Ambiguous answers (empty line, mashing keys) all count as refusal — same rule
/// as the whole approval mechanism: only one source of yes, an explicit "yes".
async fn ask_approval(
    runtime: &Runtime,
    stdin: &mut Input,
    ask: jeeves_protocol::ApprovalRequestedNotification,
) {
    println!("…needs approval: {}", ask.args_preview);
    println!("  why it asks: {}", ask.reason);
    print!(
        "  Run it? (y = this once / s = always allow in this session / a = remember this one / anything else = deny):"
    );
    std::io::stdout().flush().ok();

    let mut line = String::new();
    let _ = stdin.read_line(&mut line).await;
    let answer = line.trim().to_lowercase();
    let approved = matches!(
        answer.as_str(),
        "y" | "yes" | "s" | "session" | "a" | "always"
    );
    let remember = match answer.as_str() {
        "s" | "session" => jeeves_protocol::RememberScope::Session,
        "a" | "always" => jeeves_protocol::RememberScope::Always,
        _ => jeeves_protocol::RememberScope::Once,
    };

    let answer = jeeves_protocol::ApprovalRespondParams {
        turn_id: ask.turn_id.clone(),
        request_id: ask.request_id.clone(),
        approved,
        remember,
        version: Some(ask.version),
        actor: None,
    };
    let accepted = match runtime
        .call::<jeeves_protocol::ApprovalRespondResponse>(methods::APPROVAL_RESPOND, answer)
        .await
    {
        Ok(response) => response.accepted,
        Err(why) => {
            println!("…the answer was not delivered: {why}");
            return;
        }
    };
    if !accepted {
        println!("…that question has expired (the turn is no longer waiting)");
    } else if approved {
        println!(
            "…allowed{}",
            match remember {
                jeeves_protocol::RememberScope::Once => "",
                jeeves_protocol::RememberScope::Session => ", and this session will not ask again",
                jeeves_protocol::RememberScope::Always => ", and written to settings.json",
            }
        );
    } else {
        println!("…denied");
    }
}

/// One chat turn: stream-render text; gate and tool activity each get a small line.
async fn chat_turn(
    runtime: &Runtime,
    stdin: &mut Input,
    session_id: &str,
    cwd: Option<&PathBuf>,
    message: &str,
) {
    let request = format!(
        "cli-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    );
    let own_turn = jeeves_protocol::interaction_turn_id(&format!("turn-{request}"), false);
    let params = TurnStartParams {
        local_source_scope: None,
        session_id: Some(session_id.to_string()),
        request_id: Some(request),
        message: message.to_string(),
        stream: Some(true),
        cwd: cwd.map(|p| p.display().to_string()),
        attachments: None,
        tier: None,
    };
    let mut notes = runtime.client.subscribe();
    let client = Arc::clone(&runtime.client);
    let mut turn = tokio::spawn(async move {
        let params = serde_json::to_value(params).unwrap_or_default();
        client.request(methods::TURN_START, params).await
    });

    let mut streamed = 0usize;
    use tokio::sync::broadcast::error::{RecvError, TryRecvError};
    let mut outcome = None;
    loop {
        let notification = if outcome.is_some() {
            match notes.try_recv() {
                Ok(note) => note,
                Err(TryRecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        } else {
            tokio::select! {
                biased;
                note = notes.recv() => match note {
                    Ok(note) => note,
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                },
                done = &mut turn => {
                    outcome = Some(done);
                    continue;
                }
            }
        };
        if !mine(&notification, &own_turn) {
            continue;
        }
        match notification {
            ServerNotification::TextDelta(delta) => {
                print!("{}", delta.delta);
                std::io::stdout().flush().ok();
                streamed += delta.delta.chars().count();
            }
            ServerNotification::TurnStarted(TurnStartedNotification { .. }) => {}
            ServerNotification::ApprovalRequested(ask) => {
                end_streamed_line(&mut streamed);
                ask_approval(runtime, stdin, ask).await;
            }
            ServerNotification::GoalRound(round) => {
                end_streamed_line(&mut streamed);
                match round.status.as_str() {
                    "continuing" => println!(
                        "…goal not met yet (round {}/{}): {}",
                        round.round, round.max_rounds, round.reason
                    ),
                    "satisfied" => println!("…goal met (round {}): {}", round.round, round.reason),
                    "impossible" => {
                        println!(
                            "…goal cannot be done (round {}): {}",
                            round.round, round.reason
                        )
                    }
                    "round-limit" => println!(
                        "…hit the round limit ({}), stopping here: {}",
                        round.max_rounds, round.reason
                    ),
                    other => println!("…goal loop stopped ({other}): {}", round.reason),
                }
            }
            ServerNotification::Retry(retry) => {
                end_streamed_line(&mut streamed);
                println!(
                    "…the model {}; retrying in {}ms (attempt {})",
                    retry.reason, retry.delay_ms, retry.attempt
                );
            }
            ServerNotification::ToolDelta(_) => {}
            ServerNotification::ToolStarted(started) => {
                end_streamed_line(&mut streamed);
                println!("…calling {}…", started.tool);
            }
            ServerNotification::ToolCompleted(done) => {
                let status = if done.status == jeeves_protocol::ToolStatus::Ok {
                    "ok"
                } else {
                    "error"
                };
                println!(
                    "…{} done ({}, {}ms)",
                    done.tool,
                    status,
                    done.duration_ms.unwrap_or(0)
                );
            }
            ServerNotification::ConsolidationCompleted(done) => {
                println!("…distilled {} new facts", done.new_facts);
            }
            ServerNotification::TurnCompleted(completed) => {
                end_streamed_line(&mut streamed);
                if streamed == 0 {
                    println!("{}", completed.reply);
                }
                let usage = completed
                    .usage
                    .map(|u| format!("token {}+{}", u.input_tokens, u.output_tokens))
                    .unwrap_or_default();
                println!(
                    "— {}{} turns · {}ms{}{}",
                    completed
                        .meta
                        .model
                        .as_deref()
                        .map(|name| format!("{name} · "))
                        .unwrap_or_default(),
                    completed.iterations,
                    completed.meta.latency_ms,
                    if usage.is_empty() { "" } else { " · " },
                    usage,
                );
                if completed.meta.interrupted {
                    println!("(this turn was interrupted.)");
                }
                if completed.meta.guard_hits > 0 {
                    println!(
                        "…loop guard tripped {} times (the model kept repeating itself)",
                        completed.meta.guard_hits
                    );
                }
                break;
            }
            ServerNotification::TaskUpdated(updated) => {
                end_streamed_line(&mut streamed);
                println!(
                    "…task \"{}\": {} ({} turns){}",
                    updated.task_id,
                    updated.status,
                    updated.rounds_used,
                    updated
                        .reason
                        .as_deref()
                        .map(|reason| format!("—— {reason}"))
                        .unwrap_or_default()
                );
            }
            ServerNotification::TurnResumed(resumed) => {
                end_streamed_line(&mut streamed);
                println!(
                    "…resuming from the interruption ({} turns done; finished tools do not run again)",
                    resumed.from_iterations
                );
            }
            ServerNotification::TurnSteered(steered) => {
                end_streamed_line(&mut streamed);
                println!("…added a line (effective next turn): {}", steered.message);
            }
            ServerNotification::TurnSuspended(suspended) => {
                end_streamed_line(&mut streamed);
                println!(
                    "…this turn is paused ({}); it will not continue by itself",
                    suspended.reason
                );
            }
            ServerNotification::PermissionChanged(policy) => {
                end_streamed_line(&mut streamed);
                println!(
                    "…session {} permissions: {:?} (revision {})",
                    policy.session_id, policy.mode, policy.revision
                );
            }
            ServerNotification::TurnCheckpointed(_) | ServerNotification::Error(_) => {}
        }
    }

    let outcome = match outcome {
        Some(outcome) => outcome,
        None => turn.await,
    };
    match outcome {
        Ok(Err(error)) => println!("Something went wrong: {}", error.message),
        Err(error) => println!("Something went wrong: {error}"),
        Ok(Ok(_)) => {}
    }
    println!();
}

/// Is this notification part of the turn this terminal started? Other shells share the
/// Runtime and its main session, so their turns stream past here too and are skipped.
/// Session-level pushes without a turn id (permission changes, task updates, consolidation)
/// are shown as before.
fn mine(notification: &ServerNotification, own_turn: &str) -> bool {
    use ServerNotification as N;
    let turn = match notification {
        N::TurnStarted(n) => &n.turn_id,
        N::TextDelta(n) => &n.turn_id,
        N::Retry(n) => &n.turn_id,
        N::ApprovalRequested(n) => &n.turn_id,
        N::GoalRound(n) => &n.turn_id,
        N::ToolStarted(n) => &n.turn_id,
        N::ToolDelta(n) => &n.turn_id,
        N::ToolCompleted(n) => &n.turn_id,
        N::TurnCompleted(n) => &n.turn_id,
        N::TurnCheckpointed(n) => &n.turn_id,
        N::TurnResumed(n) => &n.turn_id,
        N::TurnSteered(n) => &n.turn_id,
        N::TurnSuspended(n) => &n.turn_id,
        N::PermissionChanged(_)
        | N::TaskUpdated(_)
        | N::ConsolidationCompleted(_)
        | N::Error(_) => {
            return true;
        }
    };
    turn == own_turn
}

/// When streamed text is mid-line, break first so small lines don't stick to the reply.
fn end_streamed_line(streamed: &mut usize) {
    if *streamed > 0 {
        println!();
        *streamed = 0;
    }
}

/// `/compact [focus]` — fold the older turns in **now**.
///
/// The same `session/compact` the dashboard's button sends: a second implementation would
/// drift, and "compacted here but not there" is exactly the kind of difference nobody reports
/// until a long session is already broken.
async fn compact(runtime: &Runtime, session_id: &str, input: &str) {
    let focus = input.trim_start_matches("/compact").trim();
    let params = jeeves_protocol::SessionCompactParams {
        session_id: session_id.to_string(),
        focus: (!focus.is_empty()).then(|| focus.to_string()),
    };
    match runtime
        .call::<jeeves_protocol::SessionCompactResponse>(methods::SESSION_COMPACT, params)
        .await
    {
        Ok(answer) if answer.covered_turns == 0 => {
            println!("Nothing older to fold — the summary is caught up.")
        }
        Ok(answer) => println!(
            "Compacted: the summary now covers {} turns (about {} tokens).",
            answer.covered_turns, answer.summary_tokens
        ),
        Err(error) => println!("Compaction failed: {error}"),
    }
}

/// `/memory [word]`: no word lists the ten newest facts and five newest episodes; a word
/// searches both (five facts, and the episode hits the server returns).
async fn show_memory(runtime: &Runtime, input: &str) {
    use jeeves_protocol::{MemoryListEpisodesResponse, MemoryListResponse, MemorySearchResponse};

    let query = input.trim_start_matches("/memory").trim();
    let (facts, episodes) = if query.is_empty() {
        let facts = runtime
            .call::<MemoryListResponse>(methods::MEMORY_LIST, json!({"limit": 10}))
            .await
            .map(|r| r.data);
        let episodes = runtime
            .call::<MemoryListEpisodesResponse>(methods::MEMORY_LIST_EPISODES, json!({"limit": 5}))
            .await
            .map(|r| r.data);
        (facts, episodes)
    } else {
        match runtime
            .call::<MemorySearchResponse>(
                methods::MEMORY_SEARCH,
                json!({"query": query, "topK": 5}),
            )
            .await
        {
            Ok(response) => (Ok(response.facts), Ok(response.episodes)),
            Err(error) => {
                println!("Could not read memory: {error}");
                return;
            }
        }
    };
    for error in [facts.as_ref().err(), episodes.as_ref().err()]
        .into_iter()
        .flatten()
    {
        println!("Could not read memory: {error}");
    }
    if facts.as_ref().is_ok_and(Vec::is_empty) && episodes.as_ref().is_ok_and(Vec::is_empty) {
        println!(
            "Memory{} is still empty. Tell Jeeves something about yourself and it will remember (state.db lives in the home directory).",
            if query.is_empty() {
                String::new()
            } else {
                format!(" about “{query}”")
            }
        );
        return;
    }
    for fact in facts.into_iter().flatten() {
        println!(
            "- **{}**: {}（{}）",
            fact.subject, fact.content, fact.source
        );
    }
    for episode in episodes.into_iter().flatten() {
        println!("- ({}) {}", episode.happened_at, episode.summary);
    }
}
