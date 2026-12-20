//! An offline, in-memory run. Replace either implementation without changing the loop.
use jeeves_kernel::{
    Action, Agent, Call, Dispatch, Environment, Model, Observation, Reply, Request, Status, Usage,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::convert::Infallible;

// A read-only snapshot of explicitly shared fields. No filesystem or provider access.
struct Snapshot(BTreeMap<String, String>);

fn bind<M: Model>(model: M, fields: BTreeMap<String, String>, prompt: &str) -> Agent<M, Snapshot> {
    Agent::new(model, Snapshot(fields), prompt)
}

impl Environment for Snapshot {
    fn action(&self) -> Option<Action> {
        if self.0.is_empty() {
            return None;
        }
        Some(Action {
            name: "lookup".into(),
            description: "Read a shared field".into(),
            parameters: json!({"type":"object","properties":{"field":{"type":"string","enum":self.0.keys().collect::<Vec<_>>()}},
                "required":["field"],"additionalProperties":false}),
        })
    }
    fn accepts(&self, args: &Value) -> bool {
        args.as_object().is_some_and(|o| o.len() == 1)
            && args["field"]
                .as_str()
                .is_some_and(|k| self.0.contains_key(k))
    }
    async fn dispatch(&mut self, calls: &[Call]) -> Dispatch {
        let mut results = Vec::new();
        for call in calls.iter().rev() {
            let Some(value) = call.arguments["field"].as_str().and_then(|k| self.0.get(k)) else {
                return Dispatch::Cancelled;
            };
            results.push(Observation {
                id: call.id.clone(),
                output: value.clone(),
            });
        }
        Dispatch::Complete(results)
    }
}

// A scripted model makes the example reproducible without an API key.
struct Script;

impl Model for Script {
    type State = ();
    type Error = Infallible;

    async fn complete(&mut self, req: Request<'_, ()>) -> Result<Reply<()>, Infallible> {
        let mut reply = Reply {
            text: String::new(),
            calls: vec![],
            state: (),
            usage: Usage::default(),
        };
        if let Some(exchange) = req.history.last() {
            let count: u32 = exchange
                .observations
                .iter()
                .map(|item| item.output.parse::<u32>().expect("numeric inventory"))
                .product();
            reply.text = format!("{count} units");
        } else {
            // Ask the environment for both fields in one decision.
            let action = req.action.expect("inventory lookup");
            for field in ["boxes", "units"] {
                reply.calls.push(Call {
                    name: action.name.clone(),
                    id: field.to_owned(),
                    arguments: json!({"field":field}),
                });
            }
        }
        Ok(reply)
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let inventory = [("boxes".into(), "7".into()), ("units".into(), "12".into())].into();
    let mut agent = bind(Script, inventory, "How many items are in stock?");
    assert_eq!(agent.run().await.unwrap(), Status::Answered);
    assert_eq!(agent.answer(), Some("84 units"));
    println!("{}", agent.answer().unwrap());
}
