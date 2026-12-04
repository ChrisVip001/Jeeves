//! A portable reconciliation pack. It owns data interpretation and acceptance,
//! not model configuration, execution, authority or product UI.
use anyhow::{Result, ensure};
use jeeves_kernel::{
    domain::{ArtifactRef, EvidenceRecord, StrategyKind},
    strategy::{CapabilityPackSpec, VerificationVerdict, VerifierContract},
    workflow::digest,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MANIFEST: &str = include_str!("../capability.toml");
pub const WORKFLOW: &str = include_str!("../workflows/review.json");
pub const HYBRID: &str = include_str!("../workflows/investigate.json");
pub const READ: &str = "compare_ledgers";
pub const INVESTIGATE: &str = "explain_discrepancies";
pub const DELIVER: &str = "publish_review";

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Difference {
    pub reference: String,
    pub expected_cents: Option<i64>,
    pub observed_cents: Option<i64>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Review {
    pub differences: Vec<Difference>,
}

impl Review {
    pub fn compare(expected: &BTreeMap<String, i64>, observed: &BTreeMap<String, i64>) -> Self {
        let keys: std::collections::BTreeSet<_> = expected.keys().chain(observed.keys()).collect();
        Self {
            differences: keys
                .into_iter()
                .filter_map(|key| {
                    let left = expected.get(key).copied();
                    let right = observed.get(key).copied();
                    (left != right).then(|| Difference {
                        reference: key.clone(),
                        expected_cents: left,
                        observed_cents: right,
                    })
                })
                .collect(),
        }
    }

    pub fn encoded(&self) -> Result<String> {
        Ok(serde_json::to_string(self)?)
    }
}

pub fn pack() -> CapabilityPackSpec {
    CapabilityPackSpec {
        id: "reconciliation".into(),
        version: "1".into(),
        digest: digest(&[
            "reconciliation",
            "1",
            READ,
            INVESTIGATE,
            DELIVER,
            WORKFLOW,
            HYBRID,
            MANIFEST,
        ]),
        allowed_tools: [READ, INVESTIGATE, DELIVER].map(String::from).to_vec(),
        default_strategy: StrategyKind::Hybrid,
    }
}

pub fn source_digest(data: &str) -> String {
    digest(&["ledger-comparison", data])
}
pub fn investigation_digest(data: &str, note: &str) -> String {
    digest(&["ledger-investigation", data, note])
}
pub fn report_digest(data: &str) -> String {
    digest(&["ledger-report", data])
}

pub struct ReviewVerifier {
    expected_source: String,
    expected_delivery: String,
    requires_investigation: bool,
    revision: String,
}

impl ReviewVerifier {
    pub fn new(review: &Review, requires_investigation: bool) -> Result<Self> {
        let computed = review.encoded()?;
        Ok(Self {
            expected_source: source_digest(&computed),
            expected_delivery: report_digest(&computed),
            requires_investigation,
            revision: digest(&[
                "reconciliation-verifier-v1",
                &computed,
                if requires_investigation {
                    "investigate"
                } else {
                    "deterministic"
                },
            ]),
        })
    }
}

impl VerifierContract for ReviewVerifier {
    fn revision(&self) -> &str {
        &self.revision
    }

    fn verify(
        &self,
        evidence: &[EvidenceRecord],
        artifacts: &[ArtifactRef],
    ) -> Result<VerificationVerdict> {
        let good: Vec<_> = evidence
            .iter()
            .filter(|e| e.verified)
            .map(|e| e.digest.clone())
            .collect();
        let mut missing = Vec::new();
        if !good.contains(&self.expected_source) {
            missing.push("bound comparison".into());
        }
        if !good.contains(&self.expected_delivery)
            || !artifacts.iter().any(|a| {
                a.path == "review.json" && a.sha256.as_deref() == Some(&self.expected_delivery)
            })
        {
            missing.push("verified review artifact".into());
        }
        if self.requires_investigation
            && good
                .iter()
                .filter(|d| **d != self.expected_source && **d != self.expected_delivery)
                .count()
                != 1
        {
            missing.push("one bounded anomaly investigation".into());
        }
        ensure!(
            evidence.iter().all(|e| e.verified) || !missing.is_empty(),
            "An operation failed during review"
        );
        Ok(VerificationVerdict {
            passed: missing.is_empty(),
            missing,
            evidence_digests: good,
        })
    }
}
