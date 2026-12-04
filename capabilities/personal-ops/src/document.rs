//! Reviewed document operation names and verification of receiver-issued evidence.
use anyhow::Result;
use jeeves_kernel::{
    domain::{ArtifactRef, EvidenceRecord, StrategyKind},
    strategy::{CapabilityPackSpec, VerificationVerdict, VerifierContract},
    workflow::{Operation, digest},
};

pub const DELIVER: &str = "deliver_document";
pub const READBACK: &str = "read_document_receipt";
pub const VERIFIER: &str = "receiver-readback";
pub const REVISION: &str = "document-readback-v1";

pub fn pack() -> CapabilityPackSpec {
    CapabilityPackSpec {
        id: "personal-ops".into(),
        version: "1".into(),
        digest: digest(&[
            super::MANIFEST,
            super::REVIEWED_DOCUMENT,
            super::EMAIL,
            super::FEISHU,
            REVISION,
        ]),
        allowed_tools: [
            DELIVER,
            READBACK,
            "smtp_submit",
            "read_sent_copy",
            "post_message",
            "read_message",
        ]
        .map(String::from)
        .to_vec(),
        default_strategy: StrategyKind::Hybrid,
    }
}

pub struct Readback {
    pub task: String,
    pub run: String,
    pub operation: String,
    pub digest: String,
}

impl Readback {
    pub fn new(task: &str, run: &str, op: &Operation) -> Self {
        Self {
            task: task.into(),
            run: run.into(),
            operation: op.id.clone(),
            digest: op.digest(),
        }
    }
}

impl VerifierContract for Readback {
    fn revision(&self) -> &str {
        REVISION
    }
    fn verify(
        &self,
        evidence: &[EvidenceRecord],
        _: &[ArtifactRef],
    ) -> Result<VerificationVerdict> {
        let passed = evidence.iter().any(|e| {
            e.verified
                && e.task_id == self.task
                && e.run_id == self.run
                && e.kind == READBACK
                && e.source_uri == self.operation
                && e.digest == self.digest
        });
        Ok(VerificationVerdict {
            passed,
            missing: if passed {
                vec![]
            } else {
                vec!["receiver receipt for the frozen document".into()]
            },
            evidence_digests: if passed {
                vec![self.digest.clone()]
            } else {
                vec![]
            },
        })
    }
}
