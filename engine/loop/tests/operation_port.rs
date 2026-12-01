//! A host supplies a single capability in memory with no tool registry, database or network.
use jeeves_kernel::evidence::ToolOutput;
use jeeves_kernel::tool_port::{Access, Gateway, Invocation, Observation, TurnOperations};
use jeeves_loop::{Turn, run};
use jeeves_provider::{ToolSchema, mock::Mock};
use serde_json::json;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Inventory(Mutex<Vec<String>>);

impl Gateway for Inventory {
    fn schemas(&self) -> Vec<ToolSchema> {
        vec![ToolSchema {
            name: "shelf_count".into(),
            description: "Count items on a shelf".into(),
            input_schema: json!({"type":"object"}),
        }]
    }

    fn contains(&self, name: &str) -> bool {
        name == "shelf_count"
    }

    fn access(&self, _: &str) -> Access {
        Access::ConcurrentRead
    }

    fn invoke(&self, call: Invocation) -> Observation<'_> {
        assert_eq!(call.name, "shelf_count");
        assert_eq!(call.input, json!({"shelf":"D"}));
        self.0.lock().unwrap().push(call.id);
        Box::pin(async { (ToolOutput::success("17".to_owned()), None) })
    }
}

#[tokio::test]
async fn harness_reasons_over_a_host_supplied_observation() {
    let model = Mock::new(vec![
        Mock::tool_use("count", "shelf_count", json!({"shelf":"D"})),
        Mock::text("Shelf D holds 17 items."),
    ]);
    let host = Arc::new(Inventory::default());
    let result = run(Turn {
        client: &model,
        model: "inventory",
        system_prefix: None,
        system: String::new(),
        history: vec![],
        user_message: "Count the items on shelf D".into(),
        user_images: vec![],
        operations: TurnOperations {
            gateway: host.clone(),
            session_id: "inventory".into(),
            spill_dir: Default::default(),
            search_max: 1,
            on_uncertain: None,
            mutation_probe: None,
        },
        run_limits: None,
        context_budget: None,
        context_window: None,
        max_tokens: 512,
        token_budget: None,
        tool_result_budget: Default::default(),
        observer: None,
        on_text: None,
        interrupt: None,
        checkpoint: None,
        revisions: None,
        steering: None,
        resume: None,
    })
    .await
    .unwrap();
    assert_eq!(result.reply, "Shelf D holds 17 items.");
    assert_eq!(result.tool_calls[0].output, "17");
    assert_eq!(
        *host.0.lock().unwrap(),
        [format!("{}:step:1:0", result.round_id)]
    );
}
