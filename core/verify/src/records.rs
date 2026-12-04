//! Verify durable evidence for a particular task and execution.
use jeeves_kernel::domain::{ArtifactRef, EvidenceRecord};
use jeeves_kernel::strategy::{VerificationVerdict, VerifierContract};

pub struct Records<'a> {
    pub task: &'a str,
    pub run: &'a str,
    pub goal: bool,
}

impl VerifierContract for Records<'_> {
    fn revision(&self) -> &str {
        if self.goal {
            "verified-goal-v1"
        } else {
            "verified-evidence-v1"
        }
    }
    fn verify(
        &self,
        evidence: &[EvidenceRecord],
        _: &[ArtifactRef],
    ) -> anyhow::Result<VerificationVerdict> {
        let evidence_digests: Vec<_> = evidence
            .iter()
            .filter(|e| {
                e.task_id == self.task
                    && e.run_id == self.run
                    && e.verified
                    && !e.source_uri.is_empty()
                    && !e.digest.is_empty()
                    && (!self.goal || e.kind == "goal")
            })
            .map(|e| e.digest.clone())
            .collect();
        let passed = !evidence_digests.is_empty();
        Ok(VerificationVerdict {
            passed,
            evidence_digests,
            missing: if passed {
                vec![]
            } else {
                vec![self.revision().into()]
            },
        })
    }
}
