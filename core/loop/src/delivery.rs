//! Admission of a single correction to files found incomplete at the owner's delivery boundary.
use serde_json::Value;
use std::{collections::BTreeMap, future::Future, path::PathBuf, pin::Pin};

pub type DeliveryInspection = Result<BTreeMap<String, Vec<String>>, String>;
type InspectionFuture = Pin<Box<dyn Future<Output = DeliveryInspection> + Send>>;

pub struct DeliveryCheck {
    root: PathBuf,
    inspect: Box<dyn Fn() -> InspectionFuture + Send + Sync>,
    repair: Option<Repair>,
}

struct Repair {
    files: Vec<String>,
    detail: String,
    read: bool,
    edited: bool,
}

pub(crate) enum Verdict {
    Pass,
    Repair(String),
    Incomplete(String),
}

impl DeliveryCheck {
    pub(crate) fn awaiting_reply(&self) -> bool {
        self.repair.as_ref().is_some_and(|repair| repair.edited)
    }

    pub fn new(
        root: PathBuf,
        inspect: impl Fn() -> InspectionFuture + Send + Sync + 'static,
    ) -> Self {
        Self {
            root,
            inspect: Box::new(inspect),
            repair: None,
        }
    }

    pub(crate) async fn inspect(&mut self, allow_repair: bool) -> Verdict {
        let issues = match (self.inspect)().await {
            Ok(issues) if issues.is_empty() => return Verdict::Pass,
            Ok(issues) => issues,
            Err(reason) => return Verdict::Incomplete(reason),
        };
        let detail = issues
            .iter()
            .map(|(file, problems)| format!("`{file}`: {}", problems.join("; ")))
            .collect::<Vec<_>>()
            .join("\n");
        let detail = format!("File delivery is incomplete. {detail}");
        if !allow_repair || self.repair.is_some() {
            return Verdict::Incomplete(detail);
        }
        self.repair = Some(Repair {
            files: issues.into_keys().collect(),
            detail: detail.clone(),
            read: false,
            edited: false,
        });
        Verdict::Repair(format!(
            "{detail}\nOne correction is available for the listed files using edit or write_file. If needed, read them first."
        ))
    }

    pub(crate) fn admit(&mut self, calls: &[(&str, &str, &Value)]) -> Result<(), String> {
        let Some(repair) = self.repair.as_mut() else {
            return Ok(());
        };
        if calls.is_empty() {
            return Ok(());
        }
        let reading = calls.iter().all(|(_, name, _)| *name == "read_file");
        let editing = calls
            .iter()
            .all(|(_, name, _)| matches!(*name, "edit" | "write_file"));
        let bound = calls.iter().all(|(_, _, args)| {
            args["path"].as_str().is_some_and(|path| {
                let path = self.root.join(path);
                jeeves_workspace::inside_workspace(&path, &self.root).is_ok()
                    && repair.files.iter().any(|file| {
                        let target = self.root.join(file);
                        path == target
                            || path
                                .canonicalize()
                                .ok()
                                .zip(target.canonicalize().ok())
                                .is_some_and(|(actual, expected)| actual == expected)
                    })
            })
        });
        if !bound || repair.edited || !(editing || reading && !repair.read) {
            return Err(format!(
                "{}\nThe proposed action is outside the remaining file correction.",
                repair.detail
            ));
        }
        repair.read |= reading;
        repair.edited |= editing;
        Ok(())
    }
}
