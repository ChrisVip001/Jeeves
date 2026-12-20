use super::{Simulator, Source, invalid};
use jeeves_kernel::{Action, Call, Dispatch, Environment, Observation};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io;

#[derive(Deserialize)]
#[serde(tag = "verb", rename_all = "lowercase", deny_unknown_fields)]
enum Intent {
    Observe {
        operation: String,
    },
    Submit {
        skill: String,
        object: String,
        destination: String,
        observation: String,
    },
    Cancel {
        operation: String,
    },
    Result {
        operation: String,
    },
}

impl Simulator {
    fn parse(&self, args: &Value) -> Option<Intent> {
        let intent: Intent = serde_json::from_value(args.clone()).ok()?;
        let allowed = match &intent {
            Intent::Submit {
                skill,
                object,
                destination,
                observation,
            } => {
                skill == "handoff"
                    && *object == self.grant.parcel
                    && *destination == self.grant.destination
                    && !observation.is_empty()
            }
            Intent::Observe { operation }
            | Intent::Cancel { operation }
            | Intent::Result { operation } => *operation == self.grant.operation,
        };
        allowed.then_some(intent)
    }

    fn perform(&self, intent: Intent) -> io::Result<Value> {
        Ok(match intent {
            Intent::Observe { operation } => json!(self.observe(&operation)?),
            Intent::Cancel { operation } => json!(self.cancel(&operation)?),
            Intent::Result { operation } => json!(self.result(&operation)?),
            Intent::Submit { observation, .. } => {
                let world = self.snapshot()?;
                if !world.can_read() || !world.authorized {
                    return Err(super::denied());
                }
                let reading = world
                    .latest
                    .filter(|r| r.observation == observation)
                    .ok_or_else(|| invalid("observe the scene again"))?;
                // submit rechecks the observation and grant under the receiver's lock.
                json!(self.submit(&reading)?)
            }
        })
    }
}

impl Environment for Simulator {
    fn action(&self) -> Option<Action> {
        let w = self.snapshot().ok().filter(|w| w.can_read())?;
        let mut choices = vec![json!({
            "type":"object",
            "properties":{
                "verb":{"type":"string","enum":["observe","cancel","result"]},
                "operation":{"type":"string","enum":[self.grant.operation]}
            },
            "required":["verb","operation"], "additionalProperties":false
        })];
        if w.can_submit() {
            choices.push(json!({
                "type":"object",
                "properties":{
                    "verb":{"type":"string","enum":["submit"]},
                    "skill":{"type":"string","enum":["handoff"]},
                    "object":{"type":"string","enum":[self.grant.parcel]},
                    "destination":{"type":"string","enum":[self.grant.destination]},
                    "observation":{"type":"string","minLength":1}
                },
                "required":["verb","skill","object","destination","observation"],
                "additionalProperties":false
            }));
        }
        Some(Action {
            name: "act".into(),
            description: format!(
                "Simulation on {}. Observe before submit. Cancel requests a stop. Query result by original operation after uncertainty.",
                self.grant.device
            ),
            parameters: json!({"type":"object","oneOf":choices}),
        })
    }

    fn accepts(&self, args: &Value) -> bool {
        let Some(intent) = self.parse(args) else {
            return false;
        };
        self.snapshot().is_ok_and(|w| {
            w.can_read() && (!matches!(intent, Intent::Submit { .. }) || w.can_submit())
        })
    }

    async fn dispatch(&mut self, calls: &[Call]) -> Dispatch {
        let intents = calls
            .iter()
            .map(|call| self.parse(&call.arguments))
            .collect::<Option<Vec<_>>>();
        let Some(intents) = intents.filter(|_| calls.iter().all(|c| c.name == "act")) else {
            return Dispatch::Pending;
        };
        let mut results = Vec::with_capacity(calls.len());
        for (call, intent) in calls.iter().zip(intents) {
            let value = match self.perform(intent) {
                Ok(value) => value,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::InvalidInput | io::ErrorKind::PermissionDenied
                    ) =>
                {
                    json!({"source":Source::Simulation,"error":e.to_string()})
                }
                // Storage failure may follow acceptance. Never retry the group.
                Err(_) => return Dispatch::Pending,
            };
            results.push(Observation {
                id: call.id.clone(),
                output: value.to_string(),
            });
        }
        Dispatch::Complete(results)
    }
}
