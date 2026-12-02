//! Standalone Engine SDK — creates, runs, and recovers agent tasks independently of Assistant.

use std::path::Path;

use anyhow::Result;
pub use jeeves_harness::harness::{
    HybridHarness, ReActHarness, WorkflowDefinition, WorkflowHarness, WorkflowNode,
};
use jeeves_kernel::domain::{AgentDefinition, AgentInstance, Task};
use jeeves_kernel::strategy::{
    CapabilityPackSpec, DrainControl, DrainReceipt, ExecutionStrategy, IdleSnapshot, PrepareDrain,
    VerifierContract,
};
use jeeves_research_pack::capability_pack::CapabilityPackRegistry;
pub use jeeves_runtime::runtime_engine::{RunOutcome, RuntimeEngine, ToolDispatcher};
use sqlx::SqlitePool;

/// Standalone embedded Engine host owning `state.db` without Assistant or UI dependencies.
pub struct EngineSdk {
    runtime: RuntimeEngine,
    home: std::path::PathBuf,
}

impl EngineSdk {
    pub async fn open(home: &Path) -> Result<Self> {
        let pool = jeeves_state::open(&home.join("state.db")).await?;
        Ok(Self {
            runtime: RuntimeEngine::new(pool),
            home: home.to_path_buf(),
        })
    }

    pub fn from_pool(home: &Path, pool: SqlitePool) -> Self {
        Self {
            runtime: RuntimeEngine::new(pool),
            home: home.to_path_buf(),
        }
    }

    pub fn pool(&self) -> &SqlitePool {
        self.runtime.pool()
    }

    pub fn capability_packs(&self) -> Vec<CapabilityPackSpec> {
        CapabilityPackRegistry::entries(&self.home)
            .into_iter()
            .filter_map(|entry| match entry {
                Ok(spec) => Some(spec),
                Err(e) => {
                    eprintln!("(jeeves) could not list capability pack: {e:#}");
                    None
                }
            })
            .collect()
    }

    pub fn resolve_pack(&self, id: &str) -> Result<CapabilityPackSpec> {
        CapabilityPackRegistry::resolve(&self.home, id)
    }

    pub async fn register_agent(
        &self,
        def: &AgentDefinition,
        instance: Option<&AgentInstance>,
    ) -> Result<()> {
        self.runtime.register_agent(def, instance).await
    }

    pub async fn create_task(&self, task: &Task) -> Result<()> {
        self.runtime.create_task(task).await
    }

    pub async fn approve_checkpoint(&self, run_id: &str) -> Result<()> {
        self.runtime.approve_checkpoint(run_id).await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn run(
        &self,
        task_id: &str,
        run_id: &str,
        available_packs: &[String],
        strategy: &dyn ExecutionStrategy,
        dispatcher: &dyn ToolDispatcher,
        verifier: Option<&dyn VerifierContract>,
        max_steps: usize,
    ) -> Result<RunOutcome> {
        self.runtime
            .run_strategy(
                task_id,
                run_id,
                available_packs,
                strategy,
                dispatcher,
                verifier,
                max_steps,
            )
            .await
    }

    pub async fn idle_snapshot(&self) -> Result<IdleSnapshot> {
        self.runtime.idle_snapshot_async().await
    }

    pub fn prepare_drain(&self, epoch: i32, drain_timeout_secs: i32) -> Result<DrainReceipt> {
        self.runtime.prepare_drain(PrepareDrain {
            epoch,
            drain_timeout_secs,
        })
    }
}
