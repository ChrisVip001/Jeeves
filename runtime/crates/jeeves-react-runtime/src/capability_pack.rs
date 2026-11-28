//! Owner-installed, versioned research procedures over exact read calls.
use anyhow::{Context, Result, ensure};
use jeeves_protocol::EvidenceReads;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{collections::BTreeMap, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    active: String,
    releases: BTreeMap<String, Declaration>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Declaration {
    rules: String,
    #[serde(
        default,
        rename = "maxQuoteChars",
        skip_serializing_if = "Option::is_none"
    )]
    max_quote_chars: Option<usize>,
    sources: BTreeMap<String, Source>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    tool: String,
    arguments: Map<String, Value>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pin {
    pub id: String,
    version: String,
    digest: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    bundled: bool,
}

fn registration(home: &Path, id: &str, bundled: bool) -> Result<Registration> {
    ensure!(
        (1..=96).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "Invalid capability pack identifier"
    );
    let file = home.join("capability-packs").join(format!("{id}.json"));
    let bytes = match std::fs::read(file) {
        Err(e)
            if bundled
                && id == jeeves_research_pack::ID
                && e.kind() == std::io::ErrorKind::NotFound =>
        {
            return Ok(serde_json::from_str(jeeves_research_pack::REGISTRATION)?);
        }
        result => result.with_context(|| format!("Cannot read capability pack {id}"))?,
    };
    Ok(serde_json::from_slice(&bytes)?)
}

impl Pin {
    pub fn admit(home: &Path, id: &str) -> Result<(Self, Declaration)> {
        let bundled = id == jeeves_research_pack::ID
            && !home
                .join("capability-packs")
                .join(format!("{id}.json"))
                .try_exists()?;
        let Registration {
            active,
            mut releases,
        } = registration(home, id, bundled)?;
        ensure!(!active.trim().is_empty(), "Missing active pack version");
        let declaration = releases
            .remove(&active)
            .context("Active capability pack release is unavailable")?;
        let digest = declaration.digest(id, &active)?;
        Ok((
            Self {
                id: id.into(),
                version: active,
                digest,
                bundled,
            },
            declaration,
        ))
    }

    pub fn restore(&self, home: &Path) -> Result<Declaration> {
        let declaration = registration(home, &self.id, self.bundled)?
            .releases
            .remove(&self.version)
            .with_context(|| {
                format!(
                    "Capability pack {} release {} is unavailable",
                    self.id, self.version
                )
            })?;
        ensure!(
            declaration.digest(&self.id, &self.version)? == self.digest,
            "Original capability pack {} release {} changed",
            self.id,
            self.version
        );
        Ok(declaration)
    }
}

impl Declaration {
    pub fn public_rules(self) -> Result<(String, usize)> {
        ensure!(
            !self.rules.trim().is_empty() && self.sources.is_empty(),
            "Public research requires rules and takes source grants from the assignment"
        );
        let limit = self
            .max_quote_chars
            .unwrap_or(jeeves_research_pack::MAX_QUOTE);
        ensure!(
            (4..=jeeves_research_pack::MAX_QUOTE).contains(&limit),
            "Invalid citation length limit"
        );
        Ok((self.rules, limit))
    }
    fn digest(&self, id: &str, version: &str) -> Result<String> {
        Ok(jeeves_state::ledger::digest_of(&serde_json::to_vec(&(
            id, version, self,
        ))?))
    }

    pub fn project(&self, grants: &EvidenceReads) -> Result<EvidenceReads> {
        ensure!(
            !self.rules.trim().is_empty()
                && !self.sources.is_empty()
                && self.max_quote_chars.is_none(),
            "A capability pack requires rules and named sources"
        );
        let mut reads = EvidenceReads::new();
        for (label, source) in &self.sources {
            ensure!(
                !label.trim().is_empty()
                    && grants
                        .get(&source.tool)
                        .is_some_and(|args| args.contains(&source.arguments)),
                "Capability pack source {label} requires an explicit read grant"
            );
            let args = reads.entry(source.tool.clone()).or_default();
            if !args.contains(&source.arguments) {
                args.push(source.arguments.clone());
            }
        }
        Ok(reads)
    }

    pub fn prompt(&self) -> Result<String> {
        Ok(format!(
            "Assigned capability pack rules:\n{}\nSource mapping:\n{}",
            self.rules,
            serde_json::to_string(&self.sources)?
        ))
    }
}

pub struct TaskCommand {
    pub pack: &'static str,
    pub title: &'static str,
    pub check: &'static str,
}

pub fn command(message: &str) -> Option<Result<Option<TaskCommand>>> {
    [
        (jeeves_research_pack::QUICK, None),
        (
            jeeves_research_pack::DEEP,
            Some(TaskCommand {
                pack: jeeves_research_pack::ID,
                title: "Deep research",
                check: "researchEvidence",
            }),
        ),
    ]
    .into_iter()
    .find_map(|(prefix, task)| {
        jeeves_research_pack::command(message, prefix).map(|r| r.map(|_| task))
    })
}

pub use crate::public_research::chat;
pub fn select<'a>(
    requested: Option<&'a str>,
    owner_command: Option<&str>,
    has_reads: bool,
) -> Result<Option<&'a str>> {
    let declared = owner_command
        .and_then(command)
        .transpose()?
        .flatten()
        .map(|cmd| cmd.pack);
    if let (Some(a), Some(b)) = (requested, declared) {
        ensure!(a == b, "The selected pack differs from the owner command");
    }
    let selected = requested.or(declared);
    ensure!(
        selected.is_none() || has_reads || declared.is_some(),
        "A capability pack requires explicit evidence grants or an owner command"
    );
    Ok(selected)
}

pub fn require_checks(pack: Option<&str>, checks: &mut Vec<jeeves_protocol::AcceptanceView>) {
    if pack == Some(jeeves_research_pack::ID) {
        crate::public_research::require_check(checks)
    }
}
