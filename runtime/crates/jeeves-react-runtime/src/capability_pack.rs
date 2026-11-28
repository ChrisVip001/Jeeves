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
}

fn registration(home: &Path, id: &str) -> Result<Registration> {
    ensure!(
        (1..=96).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "Invalid capability pack identifier"
    );
    let file = home.join("capability-packs").join(format!("{id}.json"));
    let bytes = std::fs::read(file).with_context(|| format!("Cannot read capability pack {id}"))?;
    Ok(serde_json::from_slice(&bytes)?)
}

impl Pin {
    pub fn admit(home: &Path, id: &str) -> Result<(Self, Declaration)> {
        let Registration {
            active,
            mut releases,
        } = registration(home, id)?;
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
            },
            declaration,
        ))
    }

    pub fn restore(&self, home: &Path) -> Result<Declaration> {
        let declaration = registration(home, &self.id)?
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
    fn digest(&self, id: &str, version: &str) -> Result<String> {
        Ok(jeeves_state::ledger::digest_of(&serde_json::to_vec(&(
            id, version, self,
        ))?))
    }

    pub fn project(&self, grants: &EvidenceReads) -> Result<EvidenceReads> {
        ensure!(
            !self.rules.trim().is_empty() && !self.sources.is_empty(),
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
