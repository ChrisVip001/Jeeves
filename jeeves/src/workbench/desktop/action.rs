//! The only model capability during a desktop session. No shell escape.
use jeeves_kernel::Action;
use serde_json::{Map, Value, json};

// A single unmodified key. Never expose shortcuts or key sequences.
const KEYS: &[&str] = &[
    "tab", "return", "escape", "left", "right", "up", "down", "delete", "space", "0", "1", "2",
    "3", "4", "5", "6", "7", "8", "9", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l",
    "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z",
];

#[derive(Clone, Copy)]
pub(super) struct Access {
    pub control: bool,
    pub background: bool,
}

// The owner chooses the input vocabulary once, before the first model
// request. A panel message cannot opt into a different host's permissions.
pub(super) trait Controls: Copy + Send + Sync {
    fn action(self) -> Action;
    fn decode(self, args: &Value) -> Option<Value>;

    fn valid(self, args: &Value) -> bool {
        self.decode(args).is_some()
    }
}

impl Controls for Access {
    fn action(self) -> Action {
        let mut operations = vec!["observe", "wait"];
        let mut fields = Map::new();
        let mut description = String::from(
            "Use desktop with the current view ID. wait watches for a change up to duration_ms (default 2000), with an optional short progress note. Shell unavailable.",
        );
        fields.insert(
            "duration_ms".into(),
            json!({"type":"integer","minimum":80,"maximum":2500}),
        );
        fields.insert(
            "note".into(),
            json!({"type":"string","minLength":1,"maxLength":180}),
        );
        let coordinate = json!({"type":"integer","minimum":0,"maximum":65535});
        if !self.background {
            operations.extend(["point", "zoom"]);
            for name in ["screen", "x", "y"] {
                fields.insert(name.into(), coordinate.clone());
            }
            description.push_str(" Use screen,x,y pixels from the top left of the screen image for point, zoom and targets.");
        } else if self.control {
            fields.insert(
                "control".into(),
                json!({"type":"integer","minimum":0,"maximum":47}),
            );
            description.push_str(" Background window: address targets by control index from window_controls. No global input or switching.");
        }
        if self.control {
            operations.extend(["click", "type", "insert", "scroll", "sequence"]);
            let text = json!({"type":"string","minLength":1,"maxLength":2048});
            fields.insert("text".into(), text);
            // Decoding a long list of repeated object keys can take longer
            // than all six native edits. Only the wire representation is
            // positional. The host still validates each named field.
            let (width, format) = if self.background {
                (
                    2,
                    r#"Each step is ["click",control] or ["type",control,text]."#,
                )
            } else {
                (
                    4,
                    r#"Each step is ["click",screen,x,y] or ["type",screen,x,y,text]."#,
                )
            };
            fields.insert("steps".into(), json!({"type":"array","minItems":2,"maxItems":6,
                "description":format, "items":{"type":"array","minItems":width,"maxItems":width+1,
                    "items":{"anyOf":[coordinate,{"type":"string","minLength":1,"maxLength":2048}]}}}));
            fields.insert("confirm".into(), json!({"type":"boolean","description":"Request a separate confirmation for consequential actions. Host checks always apply."}));
            fields.insert(
                "dy".into(),
                json!({"type":"integer","minimum":-60,"maximum":60}),
            );
            description.push_str(" click presses a target. type sets a target field directly, or the focused field if omitted. insert adds one line at the caret. scroll uses target and dy lines (positive up, optional duration_ms for continuous scrolling). Use sequence for 2–6 independent routine steps on distinct targets already visible. Only a native page or zoom button may repeat consecutively when requested. Never include submission, confirmation or steps depending on a new screen. Check the completed prefix.");
            if !self.background {
                operations.extend(["key", "drag", "activate"]);
                fields.insert("key".into(), json!({"type":"string","enum":KEYS}));
                fields.insert(
                    "app".into(),
                    json!({"type":"string","minLength":1,"maxLength":200}),
                );
                for name in ["to_x", "to_y"] {
                    fields.insert(name.into(), coordinate.clone());
                }
                description.push_str(" drag adds to_x,to_y and optional duration_ms. key uses key. Whole-Mac activate takes an exact installed app name or bundle ID. A click on another window only brings it forward. Terminal allows activation and scrolling output only.");
            }
        }
        fields.insert("op".into(), json!({"type":"string","enum":operations}));
        fields.insert(
            "view".into(),
            json!({"type":"string","minLength":1,"maxLength":64}),
        );
        Action {
            name: "bash".into(),
            description,
            parameters: json!({
                "type":"object","required":["desktop"],"additionalProperties":false,
                "properties":{"desktop":{"type":"object","required":["op","view"],
                    "additionalProperties":false,"properties":fields}}
            }),
        }
    }

    fn decode(self, args: &Value) -> Option<Value> {
        let outer = args.as_object().filter(|o| o.len() == 1)?;
        let mut d = outer.get("desktop")?.as_object()?.clone();
        if d.get("op")?.as_str()? == "sequence" {
            let steps = d.get_mut("steps")?.as_array_mut()?;
            if !(2..=6).contains(&steps.len()) {
                return None;
            }
            for step in steps {
                let (mut named, text) = match (self.background, step.as_array()?.as_slice()) {
                    (true, [op, control, rest @ ..]) => (json!({"op":op,"control":control}), rest),
                    (false, [op, screen, x, y, rest @ ..]) => {
                        (json!({"op":op,"screen":screen,"x":x,"y":y}), rest)
                    }
                    _ => return None,
                };
                match text {
                    [] => {}
                    [value] => named["text"] = value.clone(),
                    _ => return None,
                }
                *step = named;
            }
        }
        self.accept(&d, false).then_some(Value::Object(d))
    }
}

impl Access {
    fn accept(self, d: &Map<String, Value>, step: bool) -> bool {
        let string = |k: &str, limit| {
            d.get(k)
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty() && !s.contains('\0') && s.chars().count() <= limit)
        };
        let Some(op) = d.get("op").and_then(Value::as_str) else {
            return false;
        };
        if !self.control && !passive(op) {
            return false;
        }
        if step {
            if !matches!(op, "click" | "type") || d.contains_key("view") {
                return false;
            }
        } else if !string("view", 64) {
            return false;
        }
        let mut fields = d.len() - if step { 1 } else { 2 };
        if let Some(confirm) = d.get("confirm") {
            if step || passive(op) || op == "sequence" || !confirm.is_boolean() {
                return false;
            }
            fields -= 1;
        }
        if let Some(duration) = d.get("duration_ms") {
            if !matches!(op, "wait" | "scroll" | "drag")
                || !duration
                    .as_u64()
                    .is_some_and(|ms| (80..=2500).contains(&ms))
            {
                return false;
            }
            fields -= 1;
        }
        if let Some(note) = d.get("note") {
            if op != "wait"
                || !string("note", 180)
                || note
                    .as_str()
                    .is_none_or(|s| s.chars().any(char::is_control) || s.trim().is_empty())
            {
                return false;
            }
            fields -= 1;
        }
        let coord = |k: &str| d.get(k).and_then(Value::as_u64).is_some_and(|n| n < 65536);
        let target = |extra: usize| {
            if self.background {
                fields == extra + 1
                    && d.get("control")
                        .and_then(Value::as_u64)
                        .is_some_and(|n| n < 48)
            } else {
                fields == extra + 3 && coord("screen") && coord("x") && coord("y")
            }
        };
        match op {
            "observe" | "wait" => fields == 0,
            "point" | "zoom" => !self.background && target(0),
            "click" => target(0),
            "scroll" => {
                target(1)
                    && d.get("dy")
                        .and_then(Value::as_i64)
                        .is_some_and(|n| (1..=60).contains(&n.unsigned_abs()))
            }
            "drag" => !self.background && target(2) && coord("to_x") && coord("to_y"),
            "type" => string("text", 2048) && ((!step && fields == 1) || target(1)),
            "sequence" => {
                fields == 1
                    && d.get("steps")
                        .and_then(Value::as_array)
                        .is_some_and(|steps| {
                            (2..=6).contains(&steps.len())
                                && steps.iter().all(|step| {
                                    step.as_object().is_some_and(|s| self.accept(s, true))
                                })
                        })
            }
            "insert" => {
                fields == 1
                    && string("text", 2048)
                    && d["text"].as_str().is_some_and(|text| {
                        !text
                            .chars()
                            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
                    })
            }
            "activate" => {
                !self.background
                    && fields == 1
                    && string("app", 200)
                    && d["app"].as_str().is_some_and(|app| {
                        !app.trim().is_empty()
                            && !app.contains(['/', '\\', ':'])
                            && !app.chars().any(char::is_control)
                    })
            }
            "key" => {
                !self.background
                    && fields == 1
                    && d.get("key")
                        .and_then(Value::as_str)
                        .is_some_and(|key| KEYS.contains(&key))
            }
            _ => false,
        }
    }
}

pub(super) fn passive(op: &str) -> bool {
    matches!(op, "observe" | "wait" | "point" | "zoom")
}
