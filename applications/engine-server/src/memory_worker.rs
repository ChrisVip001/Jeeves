//! Host wiring for the memory-owned background worker.

use jeeves_memory::worker::MemoryMeter;
use jeeves_provider::Resolved;

pub(crate) use jeeves_memory::worker::{Deps, MemoryWorker};

struct RuntimeMemoryMeter {
    pool: sqlx::sqlite::SqlitePool,
}

impl MemoryMeter for RuntimeMemoryMeter {
    fn metered(&self, resolved: &Resolved, purpose: &str, turn_id: &str) -> Resolved {
        jeeves_runtime::meter::metered(&self.pool, resolved, purpose, turn_id, None, "memory")
    }

    fn new_turn_id(&self) -> String {
        jeeves_runtime::turn_lifecycle::new_turn_id()
    }
}

pub(crate) fn runtime_meter(pool: sqlx::sqlite::SqlitePool) -> std::sync::Arc<dyn MemoryMeter> {
    std::sync::Arc::new(RuntimeMemoryMeter { pool })
}
