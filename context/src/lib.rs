//! Request projection over unchanged history. The kernel owns the full log.
use agent_kernel::{Exchange, Model, Reply, Request};
use serde_json::Value;
use std::borrow::Cow;

/// Earlier tool results are shortened to this many characters; recent groups
/// and every call/result pairing stay intact.
const KEEP_RECENT_GROUPS: usize = 6;
/// Longer observations should carry their full log reference in the head.
pub const OLD_OUTPUT_LIMIT: usize = 1600;

fn shorten(text: &str) -> String {
    let count = text.chars().count();
    if count <= OLD_OUTPUT_LIMIT {
        return text.to_owned();
    }
    let head = OLD_OUTPUT_LIMIT / 2;
    let tail = OLD_OUTPUT_LIMIT - head;
    let left = text.char_indices().nth(head).unwrap().0;
    let right = text.char_indices().nth_back(tail - 1).unwrap().0;
    let omitted = count - OLD_OUTPUT_LIMIT;
    let marker = format!("\n…[{omitted} chars of earlier output omitted]…\n");
    if right - left <= marker.len() {
        return text.to_owned();
    }
    format!("{}{marker}{}", &text[..left], &text[right..])
}

/// Keep recent tool-result groups verbatim. Older observations may be
/// shortened, but their IDs, calls, order and full original log remain.
pub fn project(history: &[Exchange<Value>]) -> Vec<Exchange<Value>> {
    project_view(history).into_owned()
}

/// Borrow the common case. Copy only when sending a shorter observation.
pub fn project_view(history: &[Exchange<Value>]) -> Cow<'_, [Exchange<Value>]> {
    let Some((end, _)) = history
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, g)| !g.observations.is_empty())
        .nth(KEEP_RECENT_GROUPS)
    else {
        return Cow::Borrowed(history);
    };
    if !history[..=end]
        .iter()
        .flat_map(|g| &g.observations)
        .any(|o| {
            o.output.len() > OLD_OUTPUT_LIMIT && o.output.chars().nth(OLD_OUTPUT_LIMIT).is_some()
        })
    {
        return Cow::Borrowed(history);
    }
    let mut view = Vec::with_capacity(history.len());
    for group in &history[..=end] {
        view.push(Exchange {
            reply: group.reply.clone(),
            observations: group
                .observations
                .iter()
                .map(|o| agent_kernel::Observation {
                    id: o.id.clone(),
                    output: shorten(&o.output),
                })
                .collect(),
        });
    }
    view.extend_from_slice(&history[end + 1..]);
    Cow::Owned(view)
}

/// Presents a compact request view to the same model. Nothing is persisted or hidden.
pub struct WorkingModel<'a, M> {
    inner: &'a mut M,
}

impl<'a, M> WorkingModel<'a, M> {
    pub fn new(inner: &'a mut M) -> Self {
        Self { inner }
    }
}

impl<M> Model for WorkingModel<'_, M>
where
    M: Model<State = Value> + Send,
{
    type State = Value;
    type Error = M::Error;

    fn take_input(&mut self) -> Option<Value> {
        self.inner.take_input()
    }

    async fn complete(&mut self, req: Request<'_, Value>) -> Result<Reply<Value>, M::Error> {
        let view = project_view(req.history);
        self.inner
            .complete(Request {
                history: &view,
                ..req
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_kernel::{Call, Observation, Reply, Usage};
    use serde_json::json;

    fn group(id: &str, output: String) -> Exchange<Value> {
        Exchange {
            reply: Reply {
                text: String::new(),
                calls: vec![Call {
                    id: id.into(),
                    name: "run_command".into(),
                    arguments: json!({"command": "example"}),
                }],
                state: Value::Null,
                usage: Usage::default(),
            },
            observations: vec![Observation {
                id: id.into(),
                output,
            }],
        }
    }

    #[test]
    fn keeps_recent_outputs_and_shortens_only_older_large_ones() {
        let big = format!(
            "exit 0 $JEEVES_OUTPUTS/1/{{stdout,stderr}}\n{}",
            "line\n".repeat(2000)
        );
        let small = "exit 0 $JEEVES_OUTPUTS/2/{stdout,stderr}\nsmall".to_string();
        let history: Vec<_> = (1..=8)
            .map(|i| {
                let output = if i == 1 {
                    big.clone()
                } else if i == 2 {
                    small.clone()
                } else {
                    format!("exit 0 group-{i}")
                };
                group(&i.to_string(), output)
            })
            .collect();
        let view = project(&history);
        assert_eq!(view.len(), history.len());
        assert_eq!(view[0].reply.calls.len(), 1);
        assert_eq!(view[0].observations[0].id, "1");
        assert!(view[0].observations[0].output.chars().count() < 1700);
        assert!(
            view[0].observations[0]
                .output
                .starts_with("exit 0 $JEEVES_OUTPUTS/1/")
        );
        assert!(
            view[0].observations[0]
                .output
                .contains("chars of earlier output omitted")
        );
        assert_eq!(view[0].observations[0].output.lines().last(), Some("line"));
        assert_eq!(view[1].observations[0].output, small);
        for (original, projected) in history[2..].iter().zip(&view[2..]) {
            assert_eq!(
                original.observations[0].output,
                projected.observations[0].output
            );
        }
        assert_eq!(history[0].observations[0].output, big);
    }

    #[test]
    fn a_preview_preserves_unicode_and_never_expands_the_output() {
        let edge = "x".repeat(OLD_OUTPUT_LIMIT + 1);
        assert_eq!(shorten(&edge), edge);
        let text = format!("log\n{}middle{}end", "甲".repeat(900), "乙".repeat(900));
        let preview = shorten(&text);
        assert!(preview.starts_with("log\n甲") && preview.ends_with("乙end"));
        assert!(preview.contains("omitted") && !preview.contains("middle"));
    }

    #[test]
    fn recent_groups_and_user_messages_stay_whole() {
        let large = format!(
            "exit 0 $JEEVES_OUTPUTS/9/{{stdout,stderr}}\n{}",
            "x".repeat(5000)
        );
        let mut history: Vec<_> = (0..6)
            .map(|i| group(&i.to_string(), large.clone()))
            .collect();
        let user = Exchange {
            reply: Reply {
                text: String::new(),
                calls: vec![],
                state: json!({"role":"user","content":"next direction"}),
                usage: Usage::default(),
            },
            observations: vec![],
        };
        history.insert(0, user);
        assert!(matches!(project_view(&history), Cow::Borrowed(_)));
        let view = project(&history);
        assert_eq!(view[0].reply.state["content"], "next direction");
        for exchange in &view[1..] {
            assert_eq!(exchange.observations[0].output, large);
        }
        // A seventh tool-result group moves the oldest group out of the window.
        history.push(group("6", "latest".into()));
        let view = project(&history);
        assert!(
            view[1].observations[0]
                .output
                .contains("earlier output omitted")
        );
        assert_eq!(view[7].observations[0].output, "latest");
    }
}
