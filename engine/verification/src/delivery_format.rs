//! Read-only checks for file formats explicitly illustrated in an owner's message.
use jeeves_workspace::{FileMeasurement, inside_workspace};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

#[derive(Default, Debug)]
pub struct DeliveryFormat(BTreeMap<String, Vec<Rule>>);

#[derive(Debug, PartialEq)]
enum Rule {
    Line {
        template: String,
        label: String,
        fields: usize,
    },
    Rows {
        template: String,
        fields: usize,
    },
    Key(String),
}

impl Rule {
    fn issue(&self, text: &str) -> Option<String> {
        match self {
            Self::Line {
                template,
                label,
                fields,
            } => {
                let matches = text
                    .lines()
                    .filter_map(|s| s.trim().strip_prefix(label))
                    .any(|tail| tail.split_whitespace().count() >= *fields);
                (!matches).then(|| format!("expected a line matching `{template}`"))
            }
            Self::Rows { template, fields } => text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .any(|row| row.split_whitespace().count() != *fields)
                .then(|| format!("expected each data line to match `{template}`")),
            Self::Key(key) => (!serde_json::from_str::<serde_json::Value>(text)
                .ok()
                .is_some_and(|value| value.get(key).is_some()))
            .then(|| format!("expected JSON object key `{key}`")),
        }
    }
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || "_-./".contains(c)))
        .map(|word| word.trim_end_matches('.'))
        .filter(|w| !w.is_empty())
}

fn relative_file(word: &str) -> bool {
    let path = Path::new(word);
    path.components().all(|c| matches!(c, Component::Normal(_)))
        && word.chars().next().is_some_and(char::is_alphanumeric)
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                ext.len() <= 12
                    && ext.starts_with(|c: char| c.is_ascii_alphabetic())
                    && ext.chars().all(|c| c.is_ascii_alphanumeric())
            })
}

fn sentences(text: &str) -> impl Iterator<Item = &str> {
    text.split(". ").flat_map(|part| part.split(['。', '\n']))
}

fn output_paths(prose: &str) -> BTreeSet<&str> {
    let mut outputs = BTreeSet::new();
    for sentence in sentences(prose) {
        if nonrequirement(&sentence.to_lowercase()) {
            continue;
        }
        let mut writing = false;
        let mut source = false;
        for word in words(sentence) {
            let lower = word.to_lowercase();
            match lower.as_str() {
                "write" | "save" | "create" | "produce" | "generate" | "complete" | "update"
                | "export" => {
                    writing = true;
                    source = false;
                }
                "read" | "leave" => writing = false,
                "from" | "using" => source = true,
                "into" | "to" | "as" => source = false,
                _ if ["写", "生成", "保存", "创建", "更新", "输出"]
                    .iter()
                    .any(|cue| word.contains(cue)) =>
                {
                    writing = true;
                    source = false;
                }
                _ => {}
            }
            if writing && !source && relative_file(word) {
                outputs.insert(word);
            }
        }
    }
    outputs
}

fn nonrequirement(lower: &str) -> bool {
    lower.contains('?')
        || lower.contains('？')
        || [
            "for example",
            "e.g.",
            "optional",
            "do not",
            "don't",
            "must not",
            "例如",
            "可选",
            "不要",
            "不得",
        ]
        .iter()
        .any(|cue| lower.contains(cue))
}

fn quoted(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        loop {
            let start = text.find(['`', '"', '“'])?;
            let open = text[start..].chars().next()?;
            let tail = &text[start + open.len_utf8()..];
            let close = if open == '“' { '”' } else { open };
            if let Some(end) = tail.find(close) {
                text = &tail[end + close.len_utf8()..];
                return Some(&tail[..end]);
            }
            text = tail;
        }
    })
}

fn placeholder(field: &str) -> bool {
    let angle = field.strip_prefix('<').and_then(|s| s.strip_suffix('>'));
    let name = angle.unwrap_or(field);
    !name.is_empty()
        && name.len() <= 64
        && name.starts_with(char::is_alphabetic)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "_-".contains(c))
        && (angle.is_some() || name.chars().all(|c| !c.is_lowercase()))
}

fn rules(sentence: &str, path: &str) -> Vec<Rule> {
    let lower = sentence.to_lowercase();
    if nonrequirement(&lower) {
        return Vec::new();
    }
    let rows = ["per line", "each line", "每行"]
        .iter()
        .any(|cue| lower.contains(cue));
    let lines =
        rows || words(&lower).any(|w| matches!(w, "line" | "lines")) || lower.contains('行');
    let keys = path.ends_with(".json")
        && [
            "required keys",
            "required fields",
            "must contain",
            "必填字段",
        ]
        .iter()
        .any(|cue| lower.contains(cue));
    quoted(sentence)
        .filter(|value| value.len() <= 180)
        .filter_map(|value| {
            if lines {
                let (label, slots) = match value.split_once([':', '：']) {
                    Some((name, rest))
                        if !name.is_empty()
                            && name
                                .chars()
                                .all(|c| c.is_alphanumeric() || " _-".contains(c)) =>
                    {
                        (Some(&value[..value.len() - rest.len()]), rest)
                    }
                    None if rows => (None, value),
                    _ => return None,
                };
                let mut fields = slots.split_whitespace();
                let count = fields.clone().count();
                if (1..=12).contains(&count) && fields.all(placeholder) {
                    return Some(match label {
                        Some(label) => Rule::Line {
                            template: value.into(),
                            label: label.into(),
                            fields: count,
                        },
                        None => Rule::Rows {
                            template: value.into(),
                            fields: count,
                        },
                    });
                }
            }
            (keys
                && !value.is_empty()
                && value
                    .chars()
                    .all(|c| c.is_alphanumeric() || "_-".contains(c)))
            .then(|| Rule::Key(value.into()))
        })
        .collect()
}

impl DeliveryFormat {
    /// Bind literal templates to an explicit filename or an unambiguous filename stem.
    pub fn from_request(request: &str) -> Option<Self> {
        if request.len() > 64 * 1024 {
            return None;
        }
        let mut fence = None;
        let mut prose = Vec::new();
        for line in request.lines() {
            let start = line.trim_start();
            if let Some(marker) = ["```", "~~~"].into_iter().find(|m| start.starts_with(m)) {
                if fence.is_none() {
                    fence = Some(marker);
                } else if fence == Some(marker) {
                    fence = None;
                }
                prose.push("");
            } else if fence.is_none() && !start.starts_with('>') {
                prose.push(line);
            } else {
                prose.push("");
            }
        }
        let prose = prose.join("\n");
        let paths: BTreeSet<_> = words(&prose).filter(|word| relative_file(word)).collect();
        if paths.is_empty() || paths.len() > 32 {
            return None;
        }
        let outputs = output_paths(&prose);
        if outputs.is_empty() {
            return None;
        }
        let mut result = Self::default();
        for paragraph in prose.split("\n\n") {
            let mut target = None;
            for sentence in sentences(paragraph) {
                let refs: BTreeSet<_> = words(sentence)
                    .flat_map(|word| {
                        paths.iter().copied().filter(move |p| {
                            *p == word
                                || Path::new(p).file_stem().and_then(|s| s.to_str()) == Some(word)
                        })
                    })
                    .collect();
                if !refs.is_empty() {
                    target = if refs.len() == 1 {
                        refs.first().copied()
                    } else {
                        None
                    };
                }
                if let Some(path) = target.filter(|p| outputs.contains(p)) {
                    for rule in rules(sentence, path) {
                        let found = result.0.entry(path.to_owned()).or_default();
                        if !found.contains(&rule) {
                            found.push(rule);
                        }
                    }
                }
            }
        }
        (!result.0.is_empty()).then_some(result)
    }

    /// A mismatch is actionable; an inaccessible or changing file is never offered for repair.
    pub fn inspect(&self, root: &Path) -> Result<BTreeMap<String, Vec<String>>, String> {
        let mut issues = BTreeMap::new();
        for (path, rules) in &self.0 {
            let full = inside_workspace(&root.join(path), root)
                .map_err(|_| format!("Cannot verify `{path}` within the selected workspace"))?;
            if !full
                .try_exists()
                .map_err(|_| format!("Cannot inspect `{path}`"))?
            {
                issues.insert(path.clone(), vec!["file is missing".to_owned()]);
                continue;
            }
            let (text, _) =
                FileMeasurement::read_text_limited(&full, 1024 * 1024).map_err(|_| {
                    format!("Cannot verify `{path}` as a stable UTF-8 file of at most 1 MiB")
                })?;
            let failed: Vec<_> = rules.iter().filter_map(|rule| rule.issue(&text)).collect();
            if !failed.is_empty() {
                issues.insert(path.clone(), failed);
            }
        }
        Ok(issues)
    }
}
