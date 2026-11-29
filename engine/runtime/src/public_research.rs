//! The registered public-web procedure binds owner questions, web authority and the citation renderer.
use crate::capability_pack::Pin;
use anyhow::{Context, Result, ensure};
use jeeves_capabilities::research_pack::{DEEP, QUICK, Session};
use jeeves_infra::tools::{ToolRegistry, evidence::Bindings};
use jeeves_protocol::EvidenceReads;
use jeeves_state::research::ResearchStore;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub use jeeves_capabilities::research_pack::{ID, INCOMPLETE};

pub fn require_check(checks: &mut Vec<jeeves_protocol::AcceptanceView>) {
    if !checks.iter().any(|c| c.kind == "researchEvidence") {
        checks.push(jeeves_protocol::AcceptanceView {
            kind: "researchEvidence".into(),
            ..Default::default()
        });
    }
}
pub fn acceptance(raw: &str) -> Result<String> {
    let mut checks: Vec<jeeves_protocol::AcceptanceView> = serde_json::from_str(raw)?;
    require_check(&mut checks);
    let raw = serde_json::to_string(&checks)?;
    crate::contract::acceptance_json(&raw).map_err(anyhow::Error::msg)
}
pub fn exact_grants(message: &str) -> Result<Option<EvidenceReads>> {
    let mut urls = Vec::new();
    for line in message.lines().map(str::trim) {
        if let Some(url) = line.strip_prefix("only source ") {
            let url = jeeves_capabilities::research_pack::source_url(url.trim())?;
            ensure!(!urls.contains(&url), "Duplicate exact source");
            urls.push(url);
        }
    }
    Ok((!urls.is_empty()).then(|| {
        let args = urls
            .iter()
            .map(|url| {
                serde_json::Map::from_iter([("url".into(), serde_json::Value::String(url.clone()))])
            })
            .collect();
        EvidenceReads::from([("fetch_url".into(), args)])
    }))
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Contract {
    pub pin: Pin,
    assignment: String,
    open: bool,
    digest: String,
    sources: Bindings,
}

pub struct Procedure {
    pub instruction: String,
    pub rules: String,
    pub max_quote_chars: usize,
    pub urls: Option<Vec<String>>,
}

fn digest(assignment: &str, open: bool, reads: &EvidenceReads) -> Result<String> {
    Ok(jeeves_state::ledger::digest_of(&serde_json::to_vec(&(
        assignment, open, reads,
    ))?))
}

fn urls(reads: &EvidenceReads) -> Result<Vec<String>> {
    let calls = reads
        .get("fetch_url")
        .context("Public research needs authorized fetch_url calls")?;
    ensure!(
        reads.len() == 1 && !calls.is_empty(),
        "Only explicit public page reads can be authorized"
    );
    calls
        .iter()
        .map(|args| {
            let url = args
                .get("url")
                .and_then(|v| v.as_str())
                .context("Missing authorized URL")?;
            let canonical = jeeves_capabilities::research_pack::source_url(url)?;
            ensure!(
                args.len() == 1 && canonical == url,
                "Authorize the exact canonical URL only"
            );
            Ok(canonical)
        })
        .collect()
}

impl Contract {
    pub fn same_grant(
        &self,
        goal: &str,
        explicit: Option<&EvidenceReads>,
        stored: Option<&str>,
    ) -> Result<bool> {
        let Some(stored) = stored else {
            return Ok(false);
        };
        let stored: EvidenceReads = serde_json::from_str(stored)?;
        let listed = exact_grants(goal)?;
        Ok(digest(&self.assignment, self.open, &stored)? == self.digest
            && match (listed.as_ref(), explicit) {
                (Some(a), Some(b)) => !self.open && *a == stored && a == b,
                (a, b) => a.or(b).map_or(self.open, |r| !self.open && *r == stored),
            })
    }
    pub fn admit(
        home: &Path,
        assignment: &str,
        grants: Option<&EvidenceReads>,
        registry: &ToolRegistry,
    ) -> Result<(Self, EvidenceReads)> {
        let instruction = if jeeves_capabilities::research_pack::command(assignment, DEEP)
            .transpose()?
            .is_some()
        {
            assignment.to_owned()
        } else {
            format!("{DEEP}\n{assignment}")
        };
        let request = jeeves_capabilities::research_pack::command(&instruction, DEEP)
            .context("Invalid research assignment")??;
        let listed = exact_grants(&instruction)?;
        let grants = match (listed.as_ref(), grants) {
            (Some(a), Some(b)) => {
                ensure!(a == b, "Declared sources and owner grant differ");
                Some(a)
            }
            (a, b) => a.or(b),
        };
        let open = grants.is_none();
        let reads = if let Some(grants) = grants {
            request.check_sources(&urls(grants)?)?;
            registry.evidence_view(grants)?;
            grants.clone()
        } else {
            let mut reads = EvidenceReads::from([("fetch_url".into(), Vec::new())]);
            if registry.get("search_web").is_some() {
                reads.insert("search_web".into(), Vec::new());
            }
            reads
        };
        let (pin, decl) = Pin::admit(home, ID)?;
        decl.public_rules()?;
        let digest = digest(&instruction, open, &reads)?;
        let sources = registry.evidence_bindings(&reads)?;
        Ok((
            Self {
                pin,
                assignment: instruction,
                open,
                digest,
                sources,
            },
            reads,
        ))
    }
    pub fn bound(&self, home: &Path, reads: &EvidenceReads) -> Result<Procedure> {
        ensure!(
            digest(&self.assignment, self.open, reads)? == self.digest,
            "Original public research authority cannot be verified"
        );
        let (rules, max_quote_chars) = self.pin.restore(home)?.public_rules()?;
        Ok(Procedure {
            instruction: self.assignment.clone(),
            rules,
            max_quote_chars,
            urls: if self.open { None } else { Some(urls(reads)?) },
        })
    }
    pub fn verify(&self, registry: &ToolRegistry, reads: &EvidenceReads) -> Result<()> {
        jeeves_infra::tools::evidence::verify(&self.sources, &registry.evidence_bindings(reads)?)
    }
}

pub fn chat(home: &Path, message: &str) -> Result<Option<Procedure>> {
    let Some(req) = jeeves_capabilities::research_pack::command(message, QUICK) else {
        return Ok(None);
    };
    let request = req?;
    let allowed = exact_grants(message)?.as_ref().map(urls).transpose()?;
    if let Some(urls) = &allowed {
        request.check_sources(urls)?;
    }
    let (_, decl) = Pin::admit(home, ID)?;
    let (rules, max_quote_chars) = decl.public_rules()?;
    Ok(Some(Procedure {
        rules,
        max_quote_chars,
        instruction: message.into(),
        urls: allowed,
    }))
}

impl Procedure {
    pub(crate) async fn open(&self, store: Option<ResearchStore>) -> Result<Session> {
        let prefix = if store.is_some() { DEEP } else { QUICK };
        Session::assigned(
            store,
            &self.instruction,
            prefix,
            self.urls.clone(),
            self.max_quote_chars,
        )
        .await?
        .context("Missing public research questions")
    }
}
