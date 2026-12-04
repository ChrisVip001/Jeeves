//! The live hook set: loading, reloading, and running handlers.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::config::{Config, Event, FILE, Handler, Transport, parse};
use crate::outcome::{Outcome, Reply};

struct State {
    digest: Option<u64>,
    rejected: Option<u64>,
    config: Arc<Config>,
}

/// The live hook set of one home.
pub struct Hooks {
    path: PathBuf,
    home: PathBuf,
    state: Mutex<State>,
    http: LazyLock<reqwest::Client>,
}

fn read(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot read {}: {error}", path.display())),
    }
}

fn digest(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

impl Hooks {
    /// Load `<home>/hooks.json`; a missing file means no hooks, an invalid one is an error.
    pub fn load(home: &Path) -> Result<Self, String> {
        let path = home.join(FILE);
        let text = read(&path)?;
        let config = match &text {
            Some(text) => parse(text).map_err(|why| format!("{}: {why}", path.display()))?,
            None => Config::default(),
        };
        if text.is_some() {
            eprintln!(
                "(jeeves) lifecycle hooks from {}: {}",
                path.display(),
                config.summary()
            );
        }
        Ok(Self {
            state: Mutex::new(State {
                digest: text.as_deref().map(digest),
                rejected: None,
                config: Arc::new(config),
            }),
            home: home.to_owned(),
            path,
            http: LazyLock::new(reqwest::Client::new),
        })
    }

    /// Like [`Hooks::load`], but an unusable file starts with no hooks (said on stderr) and
    /// is picked up once it is fixed. For hosts that already validated at startup.
    pub fn watch(home: &Path) -> Self {
        Self::load(home).unwrap_or_else(|why| {
            eprintln!("(jeeves) lifecycle hooks are off until the file is fixed: {why}");
            let path = home.join(FILE);
            let rejected = read(&path).ok().flatten().as_deref().map(digest);
            Self {
                state: Mutex::new(State {
                    digest: None,
                    rejected,
                    config: Arc::default(),
                }),
                home: home.to_owned(),
                path,
                http: LazyLock::new(reqwest::Client::new),
            }
        })
    }

    /// The current set, re-read when the file's content changed.
    pub(crate) fn current(&self) -> Arc<Config> {
        let text = read(&self.path);
        let mut state = self
            .state
            .lock()
            .expect("the hooks lock should not be poisoned");
        let text = match text {
            Ok(text) => text,
            Err(why) => {
                eprintln!("(jeeves) {why}; the previous hooks stay active");
                return state.config.clone();
            }
        };
        let now = text.as_deref().map(digest);
        if now == state.digest || (now.is_some() && now == state.rejected) {
            return state.config.clone();
        }
        match text {
            None => {
                eprintln!(
                    "(jeeves) {} was removed; lifecycle hooks are off",
                    self.path.display()
                );
                state.config = Arc::default();
                state.digest = None;
                state.rejected = None;
            }
            Some(text) => match parse(&text) {
                Ok(config) => {
                    eprintln!(
                        "(jeeves) {} changed; now {}",
                        self.path.display(),
                        config.summary()
                    );
                    state.config = Arc::new(config);
                    state.digest = now;
                    state.rejected = None;
                }
                Err(why) => {
                    eprintln!(
                        "(jeeves) {} changed but is invalid ({why}); the previous hooks stay active",
                        self.path.display()
                    );
                    state.rejected = now;
                }
            },
        }
        state.config.clone()
    }

    /// Run every handler that matches; they run in parallel and merge in file order.
    pub async fn fire(
        &self,
        event: Event,
        subject: &str,
        cwd: Option<&Path>,
        mut payload: Value,
    ) -> Outcome {
        let config = self.current();
        let mut outcome = Outcome::default();
        if config.disabled {
            return outcome;
        }
        let Some(groups) = config.groups.get(&event) else {
            return outcome;
        };
        let handlers: Vec<&Handler> = groups
            .iter()
            .filter(|group| group.matcher.matches(subject))
            .flat_map(|group| group.handlers.iter())
            .collect();
        if handlers.is_empty() {
            return outcome;
        }
        payload["hook_event_name"] = json!(event.name());
        let body = payload.to_string();
        let replies = futures_util::future::join_all(
            handlers.iter().map(|handler| self.run(handler, &body, cwd)),
        )
        .await;
        for (handler, reply) in handlers.into_iter().zip(replies) {
            outcome.absorb(event, handler, reply);
        }
        outcome
    }
    async fn run(&self, handler: &Handler, body: &str, cwd: Option<&Path>) -> Reply {
        let work = async {
            match &handler.transport {
                Transport::Command { program, args } => {
                    self.run_command(program, args, body, cwd).await
                }
                Transport::Http { url, headers } => self.run_http(url, headers, body).await,
            }
        };
        match tokio::time::timeout(handler.timeout, work).await {
            Ok(reply) => reply,
            Err(_) => Reply::Failed(format!(
                "no answer within {} seconds",
                handler.timeout.as_secs()
            )),
        }
    }

    async fn run_command(
        &self,
        program: &str,
        args: &[String],
        body: &str,
        cwd: Option<&Path>,
    ) -> Reply {
        let mut command = tokio::process::Command::new(program);
        command
            .args(args)
            .current_dir(cwd.filter(|dir| dir.is_dir()).unwrap_or(&self.home))
            .env("JEEVES_HOME", &self.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => return Reply::Failed(format!("could not start: {error}")),
        };
        if let Some(mut stdin) = child.stdin.take() {
            let body = body.to_owned();
            tokio::spawn(async move {
                if stdin.write_all(body.as_bytes()).await.is_ok() {
                    let _ = stdin.shutdown().await;
                }
            });
        }
        match child.wait_with_output().await {
            Ok(output) => Reply::Answered {
                code: output.status.code().unwrap_or(-1),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            },
            Err(error) => Reply::Failed(format!("did not finish: {error}")),
        }
    }

    async fn run_http(
        &self,
        url: &str,
        headers: &[(reqwest::header::HeaderName, reqwest::header::HeaderValue)],
        body: &str,
    ) -> Reply {
        let mut request = self
            .http
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.to_owned());
        for (name, value) in headers {
            request = request.header(name.clone(), value.clone());
        }
        match request.send().await {
            Err(error) => Reply::Failed(format!("request failed: {error}")),
            Ok(response) => {
                let status = response.status();
                let text = response.text().await.unwrap_or_default();
                if status.is_success() {
                    Reply::Answered {
                        code: 0,
                        stdout: text,
                        stderr: String::new(),
                    }
                } else {
                    Reply::Failed(format!("HTTP {status}"))
                }
            }
        }
    }
}
