//! Durable human controls and wake decisions for an admitted general task.
use anyhow::{Context, Result, ensure};
use jeeves_infra::provider::Message;
use jeeves_state::{
    CheckpointRow, Checkpoints, TaskRow, TaskStatus, Tasks,
    external_waits::{ExternalWaits, INPUT_WAIT_REASON, InputCondition, InputWait},
    human_pauses::HumanPauses,
    waits::{JOB_WAIT_REASON, JobWait, JobWaits},
};
use sqlx::SqlitePool;

#[derive(Clone)]
pub enum Wake {
    Jobs(JobWait),
    Input(InputWait),
}

pub enum Poll {
    Inactive,
    Pending,
    AwaitInput(InputCondition),
    Ready(CheckpointRow),
    Reviewed(String),
}

impl Wake {
    pub fn checkpoint_status(&self) -> &'static str {
        match self {
            Self::Jobs(_) => "waiting_jobs",
            Self::Input(_) => "waiting_input",
        }
    }
    pub fn task_id(&self) -> &str {
        match self {
            Self::Jobs(w) => &w.task_id,
            Self::Input(w) => &w.task_id,
        }
    }
    pub fn run_id(&self) -> &str {
        match self {
            Self::Jobs(w) => &w.run_id,
            Self::Input(w) => &w.run_id,
        }
    }
    pub fn session_id(&self) -> &str {
        match self {
            Self::Jobs(w) => &w.session_id,
            Self::Input(w) => &w.session_id,
        }
    }
    fn turn_id(&self) -> &str {
        match self {
            Self::Jobs(w) => &w.turn_id,
            Self::Input(w) => &w.turn_id,
        }
    }
    pub async fn claim(&self, pool: &SqlitePool, messages: &str) -> Result<bool> {
        match self {
            Self::Jobs(w) => JobWaits::new(pool.clone()).claim(w, messages).await,
            Self::Input(w) => ExternalWaits::new(pool.clone()).claim(w, messages).await,
        }
    }
    pub async fn pending(pool: &SqlitePool, task: &TaskRow) -> Result<Option<Self>> {
        if task.status != TaskStatus::Suspended
            || HumanPauses::new(pool.clone()).is_paused(&task.id).await?
        {
            return Ok(None);
        }
        let wait = match task.suspend_reason.as_deref() {
            Some(JOB_WAIT_REASON) => JobWaits::new(pool.clone())
                .get(&task.id)
                .await?
                .filter(|w| w.state == "waiting")
                .map(Self::Jobs),
            Some(INPUT_WAIT_REASON) => ExternalWaits::new(pool.clone())
                .waiting(&task.id)
                .await?
                .filter(|w| w.state == "waiting")
                .map(Self::Input),
            _ => return Ok(None),
        };
        Ok(Some(
            wait.context("Missing durable wait for suspended task")?,
        ))
    }

    pub async fn poll(&self, pool: &SqlitePool, worktree: bool) -> Result<Poll> {
        let Some(task) = Tasks::new(pool.clone()).get(self.task_id()).await? else {
            return Ok(Poll::Inactive);
        };
        let Some(current) = Self::pending(pool, &task).await? else {
            return Ok(Poll::Inactive);
        };
        if current.run_id() != self.run_id()
            || current.turn_id() != self.turn_id()
            || current.session_id() != self.session_id()
            || current.checkpoint_status() != self.checkpoint_status()
        {
            return Ok(Poll::Inactive);
        }
        let mut row = Checkpoints::new(pool.clone())
            .get(self.turn_id())
            .await?
            .context("Missing waiting checkpoint")?;
        if row.status != self.checkpoint_status()
            || row.run_id.as_deref() != Some(self.run_id())
            || row.session_id != self.session_id()
        {
            return Ok(Poll::Inactive);
        }
        let mut messages = match known_messages(&row) {
            Ok(messages) => messages,
            Err(error) => return self.review(pool, &error.to_string()).await,
        };
        let note = match self {
            Self::Input(w) => {
                let inputs = ExternalWaits::new(pool.clone());
                let input = inputs
                    .get(&task.id)
                    .await?
                    .context("Missing input condition")?;
                ensure!(
                    input.condition_id == w.condition_id,
                    "Input wait identity changed"
                );
                if inputs.expired(&task.id).await? {
                    return self.review(pool, "Expected input did not arrive before its deadline; human review is required").await;
                }
                if input.event_id.is_none() {
                    return Ok(Poll::AwaitInput(input));
                }
                match crate::input::input_message(&input) {
                    Ok(message) => message,
                    Err(error) => {
                        return self
                            .review(pool, &format!("Invalid external input: {error}"))
                            .await;
                    }
                }
            }
            Self::Jobs(_) => {
                let jobs = JobWaits::new(pool.clone()).jobs(&task.id).await?;
                if jobs.iter().any(|j| j.status == "running") {
                    return Ok(Poll::Pending);
                }
                if worktree && jobs.iter().any(|j| j.status == "failed") {
                    return self.review(pool, "The coding executor failed; review the worktree and job log before continuing").await;
                }
                if jobs.is_empty()
                    || jobs
                        .iter()
                        .any(|j| matches!(j.status.as_str(), "interrupted" | "killed"))
                {
                    return self.review(pool, "A background job was interrupted or stopped; reconcile before continuing").await;
                }
                let summary = jobs
                    .iter()
                    .map(|j| {
                        format!(
                            "{}: {}, exit {:?}; output {}",
                            j.id,
                            j.status,
                            j.exit_code,
                            j.log_path.as_deref().unwrap_or("unavailable")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                Message::user_text(format!(
                    "The background jobs for this authorized task have finished. Review the actual output and verify the task before claiming completion. Do not relaunch a completed command merely because this turn resumed.\n{summary}"
                ))
            }
        };
        messages.push(note);
        row.messages_json = serde_json::to_string(&messages)?;
        Ok(Poll::Ready(row))
    }
    async fn review(&self, pool: &SqlitePool, reason: &str) -> Result<Poll> {
        let changed = Checkpoints::new(pool.clone())
            .review_wait(
                self.turn_id(),
                self.run_id(),
                self.checkpoint_status(),
                reason,
            )
            .await?;
        Ok(if changed {
            Poll::Reviewed(reason.into())
        } else {
            Poll::Inactive
        })
    }
}
fn known_messages(row: &CheckpointRow) -> Result<Vec<Message>> {
    let messages: Vec<Message> = serde_json::from_str(&row.messages_json)
        .context("Waiting checkpoint has unreadable working memory")?;
    crate::lifecycle::require_known_messages(&messages)?;
    Ok(messages)
}

pub async fn pause(pool: &SqlitePool, task: &str, reason: &str) -> Result<()> {
    Tasks::new(pool.clone()).suspend(task, Some(reason)).await
}

pub async fn resume_checkpoint(
    pool: &SqlitePool,
    task: &str,
    cp: &mut CheckpointRow,
) -> Result<()> {
    let expected = cp.messages_json.clone();
    if cp.start_input_json.is_none() {
        let mut messages = known_messages(cp)?;
        let input = ExternalWaits::new(pool.clone()).get(task).await?;
        messages.push(match input.filter(|condition|condition.event_id.is_some()) {
            Some(input)=>crate::input::input_message(&input)?,
            None=>Message::user_text("The human authorized continuing this existing task. Preserve completed work, do not repeat completed external actions, and verify the original acceptance conditions."),
        });
        cp.messages_json = serde_json::to_string(&messages)?;
    }
    crate::lifecycle::authorize_resume(pool, task, cp, &expected).await
}

/// Restore an interrupted wait under human authority without starting execution.
pub async fn resumed_wait(pool: &SqlitePool, task: &TaskRow) -> Result<Option<Wake>> {
    HumanPauses::new(pool.clone())
        .release_wait(&task.id)
        .await?;
    let current = Tasks::new(pool.clone())
        .get(&task.id)
        .await?
        .context("Missing task")?;
    Wake::pending(pool, &current).await
}
