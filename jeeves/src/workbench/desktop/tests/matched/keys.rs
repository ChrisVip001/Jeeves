//! Same offline pointer and keyboard as the peer. This capability isn't
//! compiled into the Mac app. It cannot name an application or invoke a shell.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Isolated;

impl Controls for Isolated {
    fn action(self) -> Action {
        Action {
            name: "bash".into(),
            description: r#"Control the isolated view in real time. Use pixel coordinates from the current image, top left origin. Send 1–6 in-order inputs, each a short array: ["click",x,y], ["move",x,y], ["down",x,y], ["up",x,y], ["drag",x1,y1,x2,y2], ["stroke",x1,y1,x2,y2,...], ["scroll",x,y,dx,dy], ["press",key], ["type",text]. A key is one letter, digit, arrow direction, space, enter, backspace, shift or tab. A single ["wait",ms] (0–2500) or ["observe"] requests the next view. Each decision already takes time while the scene continues. Keep a short note when facts must survive a change of view. No shell."#.into(),
            parameters:json!({
                "type":"object","additionalProperties":false,"required":["view","actions"],
                "properties":{
                    "view":{"type":"string","maxLength":64},
                    "actions":{"type":"array","minItems":1,"maxItems":6,
                    "items":{"type":"array","minItems":1,"maxItems":193,
                        "items":{"anyOf":[{"type":"integer"},{"type":"string"}]}}},
                    "note":{"type":"string","maxLength":300}
                }
            })
        }
    }

    fn decode(self, args: &Value) -> Option<Value> {
        let d = args.as_object()?;
        if d.keys()
            .any(|k| !matches!(k.as_str(), "view" | "actions" | "note"))
            || d.get("note")
                .is_some_and(|n| n.as_str().is_none_or(|s| s.chars().count() > 300))
        {
            return None;
        }
        let id = d
            .get("view")?
            .as_str()
            .filter(|v| !v.is_empty() && v.len() <= 64)?;
        let inputs = d
            .get("actions")?
            .as_array()
            .filter(|a| (1..=6).contains(&a.len()))?;
        let mut steps = Vec::new();
        for item in inputs {
            let (first, tail) = item.as_array()?.split_first()?;
            let op = first.as_str()?;
            let xy = || {
                let (points, extra) = tail.as_chunks::<2>();
                extra.is_empty()
                    && points.iter().all(|[x, y]| {
                        x.as_u64().is_some_and(|n| n < 1280) && y.as_u64().is_some_and(|n| n < 800)
                    })
            };
            let valid = match op {
                "click" | "move" | "down" | "up" => tail.len() == 2 && xy(),
                "drag" => tail.len() == 4 && xy(),
                "stroke" => (4..=192).contains(&tail.len()) && xy(),
                "scroll" => {
                    tail.len() == 4
                        && tail
                            .iter()
                            .all(|n| n.as_i64().is_some_and(|k| k.unsigned_abs() <= 4096))
                }
                "press" | "type" => {
                    tail.len() == 1
                        && tail[0].as_str().is_some_and(|s| {
                            !s.is_empty()
                                && s.chars().count() <= 2048
                                && !s.chars().any(char::is_control)
                        })
                }
                "wait" => {
                    inputs.len() == 1
                        && tail.len() == 1
                        && tail[0].as_u64().is_some_and(|n| n <= 2500)
                }
                "observe" => tail.is_empty() && inputs.len() == 1,
                _ => false,
            };
            if !valid {
                return None;
            }
            steps.push(json!({"op":op,"args":tail}));
        }
        let mut command = if steps.len() == 1 {
            steps.pop()?
        } else {
            json!({"op":"sequence","steps":steps})
        };
        command["view"] = Value::String(id.to_owned());
        Some(command)
    }
}

#[test]
fn isolated_inputs_cannot_escape_or_grant_native_control() {
    let a = json!({"view":"v1","actions":[["press","1"],["click",5,6]]});
    assert!(Isolated.valid(&a));
    assert!(Isolated.valid(&json!({"view":"v1","actions":[["wait",650]],"note":"pending"})));
    assert!(!Isolated.valid(&json!({"view":"v1","actions":[["wait",300],["wait",100]]})));
    assert!(!Isolated.valid(&json!({"view":"v1","actions":[["wait",600],["click",5,6]]})));
    assert!(
        !action::Access {
            background: false,
            control: true
        }
        .valid(&a)
    );
    for bad in [
        json!(["open_app", "Test"]),
        json!(["click", 1280, 4]),
        json!(["click", 10, 800]),
        json!(["bash", 1]),
    ] {
        assert!(!Isolated.valid(&json!({"view":"v1","actions":[bad]})));
    }
}
