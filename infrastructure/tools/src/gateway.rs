//! Binds the registry and the host's grants to the current turn.
use super::{ToolCtx, ToolRegistry};
use jeeves_kernel::tool_port::{
    Access, Gateway, Invocation, MutationProbe, Observation, TurnOperations,
};
use jeeves_provider::ToolSchema;
use std::sync::Arc;

struct BoundRegistry {
    registry: ToolRegistry,
    ctx: ToolCtx,
}

impl ToolRegistry {
    pub fn bind(&self, ctx: ToolCtx) -> TurnOperations {
        let probe_ctx = ctx.clone();
        let mutation_probe: MutationProbe =
            Arc::new(move |name, args| super::file_seen::mutation_applied(&probe_ctx, name, args));
        self.bind_with_mutation_probe(ctx, mutation_probe)
    }

    pub fn bind_with_mutation_probe(
        &self,
        ctx: ToolCtx,
        mutation_probe: MutationProbe,
    ) -> TurnOperations {
        TurnOperations {
            session_id: ctx.session_id.clone(),
            spill_dir: ctx.home.join("spill"),
            search_max: ctx.turn_limits.search_max,
            on_uncertain: ctx.on_uncertain.clone(),
            mutation_probe: Some(mutation_probe),
            gateway: Arc::new(BoundRegistry {
                registry: self.clone(),
                ctx,
            }),
        }
    }
}

impl Gateway for BoundRegistry {
    fn schemas(&self) -> Vec<ToolSchema> {
        self.registry.schemas()
    }

    fn contains(&self, name: &str) -> bool {
        self.registry.get(name).is_some()
    }

    fn access(&self, name: &str) -> Access {
        if !self.registry.effect(name).is_read() {
            Access::Mutation
        } else if self.registry.is_exclusive(name) {
            Access::ExclusiveRead
        } else {
            Access::ConcurrentRead
        }
    }

    fn invoke(&self, call: Invocation) -> Observation<'_> {
        let mut ctx = self.ctx.clone();
        ctx.invocation_id = Some(call.id);
        ctx.on_uncertain = Some(call.on_uncertain);
        if call.on_delta.is_some() {
            ctx.on_delta = call.on_delta;
        }
        Box::pin(async move {
            self.registry
                .execute_observed(ctx, &call.name, call.input)
                .await
        })
    }
}
