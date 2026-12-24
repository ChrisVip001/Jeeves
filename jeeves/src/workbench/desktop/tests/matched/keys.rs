//! Same offline pointer and keyboard as the peer. This capability isn't
//! compiled into the Mac app. It cannot name an application or invoke a shell.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Isolated;

impl Controls for Isolated {
    fn action(self) -> Action {
        Action {
            name: "bash".into(),
            description: format!(
                r#"Use pixels from the current view, top left origin. Copy the current view ID to view. Supply 1–6 ordered steps in actions. Each step is an array: ["click",x,y], ["move",x,y], ["down",x,y], ["up",x,y], ["drag",x1,y1,x2,y2], ["stroke",x1,y1,x2,y2,...], ["scroll",x,y,dx,dy], ["press",key] (optional third item hold ms), ["type",text]. Key: letter, digit, arrow, space, enter, backspace, shift or tab. Alone or last: ["wait",ms] (0–2500) or ["observe"] for the next view. To react faster than a model turn, arm one future keypress within 8s: ["on",key,kind,...] with space or a letter/digit, and kind,... from {} or {}. Keep a short note for facts that must survive a change of view. No shell."#,
                action::PIXEL,
                action::TUNE
            ),
            parameters: json!({
                "type":"object","additionalProperties":false,"required":["view","actions"],
                "properties":{
                    "view":{"type":"string","minLength":1,"maxLength":64},
                    "actions":{"type":"array","minItems":1,"maxItems":6,
                    "items":{"type":"array","minItems":1,"maxItems":193,
                        "items":{"anyOf":[{"type":"integer"},{"type":"string"}]}}},
                    "note":{"type":"string","maxLength":300}
                }
            }),
        }
    }

    fn valid(self, args: &Value) -> bool {
        let decoded = self.decode(args);
        if std::env::var_os("JEEVES_TEST_OPENING").is_some() {
            // Only record structure. No typed text, coordinates or images.
            fn tag(v: &Value, depth: u8) -> Value {
                let label = match v {
                    Value::Array(a) if depth < 2 => {
                        return Value::Array(a.iter().take(6).map(|s| tag(s, depth + 1)).collect());
                    }
                    Value::Array(_) => "array",
                    Value::String(s) if s == "v1" => "first-id",
                    Value::String(s) if s == "click" => "click",
                    Value::String(s) if s == "wait" => "wait",
                    Value::String(s) if s == "observe" => "observe",
                    Value::String(s) if s.parse::<u64>().is_ok() => "numeric-text",
                    Value::String(s) if s.starts_with('[') => "array-text",
                    Value::String(_) => "text",
                    Value::Number(n) if n.is_u64() => "integer",
                    Value::Number(_) => "number",
                    Value::Null => "null",
                    _ => "other",
                };
                json!(label)
            }
            println!(
                "OPENING {}",
                json!({
                    "fields": args.as_object().map(|o|o.len()),
                    "do": tag(&args["do"],0), "view":tag(&args["view"],0),
                    "actions":tag(&args["actions"],0),
                    "parsed":decoded.is_some(),
                    "current":decoded.as_ref().is_some_and(|d| d["view"]=="v1"),
                })
            );
        }
        decoded.is_some()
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
        let mut steps = Vec::<Value>::new();
        for (index, item) in inputs.iter().enumerate() {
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
                "on" => {
                    inputs.len() == 1
                        && tail
                            .first()
                            .and_then(Value::as_str)
                            .is_some_and(action::cue_key)
                        && action::cue(&tail[1..], true, 1280, 800)
                }
                "press" if tail.len() == 2 => {
                    tail[0].is_string() && tail[1].as_u64().is_some_and(|ms| ms <= 2500)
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
                    index + 1 == inputs.len()
                        && tail.len() == 1
                        && tail[0].as_u64().is_some_and(|n| n <= 2500)
                }
                "observe" => tail.is_empty() && index + 1 == inputs.len(),
                _ => false,
            };
            if !valid {
                return None;
            }
            // A trailing observation controls when to collect fresh evidence
            // for the last input. It cannot create a second dispatch receipt.
            if index > 0 && matches!(op, "wait" | "observe") {
                if let Some(ms) = tail.first() {
                    steps.last_mut()?["after_ms"] = ms.clone();
                }
                break;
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
    assert!(!Isolated.valid(&json!({"do":["v1",10,20]})));
    assert!(!Isolated.valid(&json!({"view":"v1","actions":[10,20]})));
    assert!(!Isolated.valid(&json!({"view":1,"actions":[["click",10,20]]})));
    assert_eq!(
        Isolated.decode(&json!({"view":"v1","actions":[["click",10,20]]})),
        Some(json!({"op":"click","args":[10,20],"view":"v1"}))
    );
    assert!(Isolated.valid(&json!({"view":"v1","actions":[["on","space","transpose",45,47,50]]})));
    assert!(!Isolated.valid(&json!({"view":"v1","actions":[["on","space","color",1280,0,120]]})));
    assert!(
        !Isolated.valid(
            &json!({"view":"v1","actions":[["on","space","color",33,50,120],["press","a"]]})
        )
    );
    assert!(!Isolated.valid(&json!({"view":"v1","actions":[["on","return","tune",57,60]]})));
    assert!(Isolated.valid(&json!({"view":"v1","actions":[["press","left",280]]})));
    assert!(Isolated.valid(&json!({"view":"v1","actions":[["wait",650]],"note":"pending"})));
    assert!(!Isolated.valid(&json!({"view":"v1","actions":[["wait",300],["wait",100]]})));
    assert!(!Isolated.valid(&json!({"view":"v1","actions":[["wait",600],["click",5,6]]})));
    let input = |actions: Value| Isolated.decode(&json!({"view":"v1","actions":actions}));
    assert_eq!(
        input(json!([["click", 5, 6], ["wait", 350]])),
        Some(json!({"op":"click","args":[5,6],"after_ms":350,"view":"v1"}))
    );
    assert_eq!(
        input(json!([["press", "x"], ["observe"]])),
        input(json!([["press", "x"]]))
    );
    let plan = input(json!([["click", 5, 6], ["press", "x"], ["wait", 200]])).unwrap();
    assert_eq!(plan["steps"].as_array().unwrap().len(), 2);
    assert_eq!(plan["steps"][1]["after_ms"], 200);
    for invalid in [
        json!([["click", 5, 6], ["wait", 2501]]),
        json!([["click", 5, 6], ["wait", 200], ["press", "x"]]),
        json!([["click", 5, 6], ["wait", -1]]),
        json!([["click", 5, 6], ["wait", "400"]]),
        json!([["click", 5, 6], ["pause", 400]]),
        json!([["click", 5, 6], ["observe", 1]]),
        json!([["on", "x", "tune", 50, 51], ["wait", 25]]),
    ] {
        assert!(input(invalid).is_none());
    }
    assert!(
        !action::Access {
            background: false,
            window_audio: None,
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
