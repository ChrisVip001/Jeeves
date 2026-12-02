//! Check quotations in delivery evidence against authorized source bytes.
use jeeves_tools::source_scope::LocalSources;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn contains_verbatim(body: &str, quote: &str) -> bool {
    !quote.is_empty() && body.contains(quote)
}

fn local_quote_matches(normalized_body: &str, quote: &str) -> bool {
    (1..=400).contains(&quote.chars().count())
        && contains_verbatim(normalized_body, &normalize_whitespace(quote))
}

fn normalize_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub struct FailedQuote {
    pub claim: String,
    pub index: usize,
    pub source: String,
    pub quote: String,
}

pub struct LocalFindings {
    document: Value,
    pub failures: Vec<FailedQuote>,
}

impl LocalFindings {
    pub fn check(content: &str, sources: &LocalSources) -> Result<Self, String> {
        let document: Value = serde_json::from_str(content)
            .map_err(|e| format!("Findings are not valid JSON: {e}"))?;
        let claims = document
            .as_object()
            .filter(|claims| !claims.is_empty())
            .ok_or("Findings must be a nonempty object of claims")?;
        let mut failures = Vec::new();
        let mut snapshots = BTreeMap::new();
        for (claim, finding) in claims {
            let evidence = finding["evidence"]
                .as_array()
                .filter(|items| !items.is_empty())
                .ok_or_else(|| format!("Claim {claim:?} needs a nonempty evidence array"))?;
            for (index, item) in evidence.iter().enumerate() {
                let source = item["source"].as_str().ok_or_else(|| {
                    format!("Claim {claim:?} evidence {index} has no source path")
                })?;
                let quote = item["quote"]
                    .as_str()
                    .ok_or_else(|| format!("Claim {claim:?} evidence {index} has no quote text"))?;
                let snapshot = sources.snapshot(source).ok_or_else(|| {
                    format!("Claim {claim:?} evidence {index} cites outside the authorized sources")
                })?;
                let body = snapshots
                    .entry(source)
                    .or_insert_with(|| normalize_whitespace(snapshot));
                if !local_quote_matches(body, quote) {
                    failures.push(FailedQuote {
                        claim: claim.clone(),
                        index,
                        source: source.into(),
                        quote: quote.into(),
                    });
                }
            }
        }
        Ok(Self { document, failures })
    }

    /// Apply only replacements for failed quotes. Splitting one quote keeps its original source.
    pub fn replace(
        mut self,
        replacements: BTreeMap<usize, Vec<String>>,
        sources: &LocalSources,
    ) -> Result<String, String> {
        if replacements.len() != self.failures.len() {
            return Err("Repair must supply exactly the failed quote IDs".into());
        }
        for (id, failed) in self.failures.iter().enumerate().rev() {
            let source = sources
                .snapshot(&failed.source)
                .ok_or("Repair source is unavailable")?;
            let body = normalize_whitespace(source);
            let quotes = replacements
                .get(&id)
                .filter(|items| {
                    !items.is_empty() && items.iter().all(|quote| local_quote_matches(&body, quote))
                })
                .ok_or_else(|| {
                    format!("Repair quote {id} is missing or not verbatim in its authorized source")
                })?;
            let evidence = self.document[&failed.claim]["evidence"]
                .as_array_mut()
                .expect("the evidence array was checked before repair");
            let original = evidence[failed.index].clone();
            evidence.splice(
                failed.index..=failed.index,
                quotes.iter().map(|quote| {
                    let mut replacement = original.clone();
                    replacement["quote"] = json!(quote);
                    replacement
                }),
            );
        }
        serde_json::to_string_pretty(&self.document).map_err(|e| e.to_string())
    }
}
