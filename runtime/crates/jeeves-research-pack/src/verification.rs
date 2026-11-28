//! Validate recovered evidence against the original questions and citation policy.
use super::*;

impl State {
    pub(super) fn check_assignment(&self, request: Request, urls: Option<&[String]>) -> Result<()> {
        ensure!(
            self.questions.starts_with(&request.questions)
                && self.price_queries == request.price_queries
                && self
                    .bindings
                    .iter()
                    .flatten()
                    .flat_map(|b| &b.citations)
                    .all(|c| c.quote.chars().count() <= self.quote_limit)
                && self.required_sources == request.required_sources
                && self
                    .questions
                    .iter()
                    .enumerate()
                    .all(|(i, _)| (i < request.questions.len()) == self.parent(i).is_none()),
            "Stored questions or required sources differ from the assignment"
        );
        if let Some(allowed) = urls {
            ensure!(
                self.observations.iter().all(|o| o.intact()
                    && allowed.contains(&o.url)
                    && o.requested_url() == Some(o.url.as_str())),
                "Stored observation cannot be verified against the authorized sources"
            );
        }
        Ok(())
    }
}

pub fn render_saved(raw: &str) -> Result<(String, bool)> {
    Ok(serde_json::from_str::<State>(raw)?.restore().render())
}
pub fn check_snapshot(
    raw: &str,
    instruction: &str,
    urls: Option<&[String]>,
    quote_limit: usize,
) -> Result<()> {
    let mut state = serde_json::from_str::<State>(raw)?.restore();
    state.quote_limit = quote_limit;
    state.check_assignment(
        command(instruction, DEEP).context("Missing original questions")??,
        urls,
    )
}
pub fn verify_report(
    raw: &str,
    instruction: &str,
    urls: Option<&[String]>,
    quote_limit: usize,
    reply: &str,
) -> Result<()> {
    let mut state = serde_json::from_str::<State>(raw)?.restore();
    state.quote_limit = quote_limit;
    state.check_assignment(
        command(instruction, DEEP).context("Missing original questions")??,
        urls,
    )?;
    ensure!(
        state.render() == (reply.to_owned(), true),
        "Public report lacks verifiable citation coverage"
    );
    Ok(())
}

impl Observation {
    pub(super) fn new(expected: &str, capture: &WebReadCapture, output: &str) -> Result<Self> {
        let receipt = capture.get();
        let (requested, effective) = match SourceRead::fetched(receipt) {
            SourceRead::Read {
                requested,
                effective,
            } => (requested, effective),
            SourceRead::Incomplete => {
                anyhow::bail!("Source read was incomplete; no citable observation was recorded")
            }
            _ => anyhow::bail!(
                "Source read supplied no bound receipt; no citable observation was recorded"
            ),
        };
        ensure!(
            source_url(requested)? == expected,
            "Source receipt does not match the requested URL"
        );
        let text = capture
            .page_body(output)
            .context("Source receipt did not identify its body")?;
        ensure!(!text.trim().is_empty(), "Source returned no citable body");
        Ok(Self {
            url: source_url(effective)?,
            text: text.to_owned(),
            digest: jeeves_state::ledger::digest_of(text.as_bytes()),
            fetched_at: chrono::Utc::now().to_rfc3339(),
            receipt: receipt.cloned(),
        })
    }

    pub(super) fn valid_receipt(&self) -> bool {
        let SourceRead::Read {
            requested,
            effective,
        } = SourceRead::fetched(self.receipt.as_ref())
        else {
            return false;
        };
        source_url(requested).is_ok() && source_url(effective).is_ok_and(|url| url == self.url)
    }

    pub(super) fn requested_url(&self) -> Option<&str> {
        match SourceRead::fetched(self.receipt.as_ref()) {
            SourceRead::Read { requested, .. } => Some(requested),
            _ => None,
        }
    }

    pub(super) fn intact(&self) -> bool {
        self.valid_receipt() && self.digest == jeeves_state::ledger::digest_of(self.text.as_bytes())
    }

    pub(super) fn matches_url(&self, url: &str) -> bool {
        if !self.valid_receipt() {
            return false;
        }
        let Some(WebReceipt::Page { requested, .. }) = &self.receipt else {
            return false;
        };
        self.url == url || source_url(requested).is_ok_and(|requested| requested == url)
    }

    pub(super) fn matches_quote(&self, quote: &str) -> bool {
        self.valid_receipt()
            && (4..=MAX_QUOTE).contains(&quote.chars().count())
            && quote.trim() == quote
            && self.text.contains(quote)
            && self.digest == jeeves_state::ledger::digest_of(self.text.as_bytes())
    }

    pub(super) fn display(&self) -> &str {
        let end = self
            .text
            .char_indices()
            .nth(MAX_DISPLAY)
            .map_or(self.text.len(), |(i, _)| i);
        &self.text[..end]
    }
}
