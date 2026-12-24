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
    // Some only for a single foreground window. The enclosed grant covers
    // audio for its owning application, independently of dictation.
    pub window_audio: Option<bool>,
}

pub(super) const PIXEL: &str = r#"["color",x,y,hue] on a new color at an image pixel (degrees 0 red, 60 yellow, 120 green, 240 blue)"#;
pub(super) const TUNE: &str = r#"["tune",midi,...] on the last note of a matching sequence of 2–12 pitches, or ["transpose",midi,...] allowing one constant pitch shift. notes_ms_midi pairs are [start ms,MIDI]"#;

pub(super) fn cue(args: &[Value], audio: bool, width: u64, height: u64) -> bool {
    let Some((kind, tail)) = args.split_first() else {
        return false;
    };
    match kind.as_str() {
        Some("color") => {
            tail.len() == 3
                && tail
                    .iter()
                    .zip([width, height, 360])
                    .all(|(v, limit)| v.as_u64().is_some_and(|n| n < limit))
        }
        Some("tune" | "transpose") => {
            audio
                && (2..=12).contains(&tail.len())
                && tail
                    .iter()
                    .all(|v| v.as_u64().is_some_and(|n| (28..=96).contains(&n)))
        }
        _ => false,
    }
}

pub(super) fn cue_key(k: &str) -> bool {
    k == "space"
        || k.len() == 1
            && k.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

// The count and deadline belong to the whole proposal. A second signal
// selects a different key, never an extra sequence or a new input grant.
fn different_cues(d: &Map<String, Value>, audio: bool) -> Option<()> {
    let others = d.get("other_cues")?.as_array()?;
    if !(1..=2).contains(&others.len()) {
        return None;
    }
    let mut bindings = vec![(
        d.get("key")?.as_str()?,
        d.get("cue")?.as_array()?.as_slice(),
    )];
    for option in others {
        let (key, signal) = option.as_array()?.split_first()?;
        let key = key.as_str()?;
        if !cue_key(key)
            || !cue(signal, audio, 65536, 65536)
            || bindings.iter().any(|&(k, s)| key == k || signal == s)
        {
            return None;
        }
        bindings.push((key, signal));
    }
    Some(())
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
                if let Some(audio) = self.window_audio {
                    let mut hint = format!(
                        "key only, space or a letter/digit. With confirmation, press once on a future cue within 8s. {PIXEL}."
                    );
                    if audio {
                        hint += &format!(" Or {TUNE}.");
                    }
                    fields.insert("cue".into(), json!({"description":hint,"type":"array",
                      "minItems":3, "maxItems":13,"items":{"anyOf":[{"type":"string"},{"type":"integer"}]}}));
                    fields.insert("occurrences".into(), json!({"type":"integer","minimum":2,"maximum":6,
                        "description":"Only with cue if the user asks for repeated reactions. At most this many separate new signals in the same 8s, one key per signal."}));
                    fields.insert("other_cues".into(), json!({
                        "description":"With cue and occurrences, optionally map additional distinct signals to distinct keys as [key,kind,...]. All mappings share the same total count and deadline. Simultaneous matches cancel.",
                        "type":"array","minItems":1,"maxItems":2,"items":{"type":"array","minItems":4,
                            "maxItems":14,"items":{"anyOf":[{"type":"string"},{"type":"integer"}]}}
                    }));
                }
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
        let named = json!({"type":"object","required":["op","view"],
                    "additionalProperties":false,"properties":fields});
        let desktop = if self.control {
            let (size, target) = if self.background {
                (2, "control")
            } else {
                (4, "screen,x,y")
            };
            let quick = format!(
                r#"Set the focused field with [view,"type",text]. Click with [view,{target}] or append text to set that field. Other operations and confirm use the object form."#
            );
            json!({"anyOf":[{"type":"array","description":quick,"minItems":size.min(3),"maxItems":size+1,
                "items":{"anyOf":[{"type":"string"},{"type":"integer"}]}},named]})
        } else {
            named
        };
        Action {
            name: "bash".into(),
            description,
            parameters: json!({
                "type":"object","required":["desktop"],"additionalProperties":false,
                "properties":{"desktop":desktop}
            }),
        }
    }

    fn decode(self, args: &Value) -> Option<Value> {
        let outer = args.as_object().filter(|o| o.len() == 1)?;
        let value = outer.get("desktop")?;
        let mut d = if let Some(a) = value.as_array() {
            let (mut named, text) = match (self.control, self.background, a.as_slice()) {
                (true, _, [view, op, _]) if op == "type" => (json!({"view":view}), &a[2..]),
                (true, true, [view, control, rest @ ..]) => {
                    (json!({"view":view,"control":control}), rest)
                }
                (true, false, [view, screen, x, y, rest @ ..]) => {
                    (json!({"view":view,"screen":screen,"x":x,"y":y}), rest)
                }
                _ => return None,
            };
            match text {
                [] => named["op"] = json!("click"),
                [value] => {
                    named["op"] = json!("type");
                    named["text"] = value.clone();
                }
                _ => return None,
            }
            named.as_object()?.clone()
        } else {
            value.as_object()?.clone()
        };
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
        if let Some(condition) = d.get("cue") {
            if step
                || self.background
                || op != "key"
                || !d.get("key").and_then(Value::as_str).is_some_and(cue_key)
                || !self.window_audio.is_some_and(|audio| {
                    condition
                        .as_array()
                        .is_some_and(|a| cue(a, audio, 65536, 65536))
                })
            {
                return false;
            }
            fields -= 1;
            if let Some(value) = d.get("occurrences") {
                if !value.as_u64().is_some_and(|n| (2..=6).contains(&n)) {
                    return false;
                }
                fields -= 1;
                if d.contains_key("other_cues") {
                    if !self
                        .window_audio
                        .is_some_and(|audio| different_cues(d, audio).is_some())
                    {
                        return false;
                    }
                    fields -= 1;
                }
            }
        }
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
