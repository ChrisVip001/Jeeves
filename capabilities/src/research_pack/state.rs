//! Apply evidence, follow-up and rendering rules to a research session.
use super::*;

impl State {
    pub(super) fn new(questions: Vec<String>, durable: bool) -> Self {
        let limit = if durable {
            DEEP_WEB_ATTEMPTS
        } else {
            (questions.len() as u32 + 1).max(4)
        };
        Self {
            quote_limit: MAX_QUOTE,
            bindings: vec![None; questions.len()],
            questions,
            price_queries: BTreeMap::new(),
            required_sources: Vec::new(),
            parents: Vec::new(),
            observations: vec![],
            attempts: 0,
            limit,
            dismissed: vec![],
            searches: vec![],
            leads: vec![],
        }
    }

    pub(super) fn eligible(&self, url: &str) -> bool {
        !self.dismissed.iter().any(|known| known == url)
            && !self.observations.iter().any(|obs| obs.matches_url(url))
    }

    pub(super) fn required_unread(&self, url: &str) -> bool {
        !self
            .observations
            .iter()
            .any(|observation| observation.matches_url(url))
    }

    pub(super) fn observation_count(&self) -> usize {
        self.observations
            .iter()
            .filter(|observation| observation.valid_receipt())
            .count()
    }

    pub(super) fn observation(&self, source: usize) -> Option<&Observation> {
        self.observations.get(source.checked_sub(1)?)
    }

    pub(super) fn binding(&self, index: usize) -> Option<&Binding> {
        let binding = self.bindings.get(index)?.as_ref()?;
        (!binding.citations.is_empty()
            && binding.citations.iter().all(|citation| {
                self.observation(citation.source)
                    .is_some_and(|obs| obs.matches_quote(&citation.quote))
            }))
        .then_some(binding)
    }

    pub(super) fn parent(&self, index: usize) -> Option<usize> {
        self.parents.get(index).copied().flatten()
    }

    pub(super) fn follow_ups(&self, parent: usize) -> impl Iterator<Item = usize> + '_ {
        (0..self.questions.len()).filter(move |&i| self.parent(i) == Some(parent))
    }

    /// Whether a non-price question lacks a settled, citable answer.
    pub(super) fn unresolved(&self, index: usize) -> bool {
        match self.price_queries.get(&index) {
            Some(query) => !query.assess(self.observations.iter()).supported(),
            None => self.binding(index).is_none_or(|b| {
                b.conflicting
                    || b.unresolved_gap(sources::requests_verification(&self.questions[index]))
                        .is_some()
            }),
        }
    }

    pub(super) fn follow_up(&mut self, args: Value) -> Result<()> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            #[allow(dead_code)]
            action: String,
            question: usize,
            text: String,
        }
        let input: Input = serde_json::from_value(args)?;
        let parent = input
            .question
            .checked_sub(1)
            .filter(|&i| i < self.questions.len() && self.parent(i).is_none())
            .context("Choose one of the owner's questions from status")?;
        ensure!(
            !self.price_queries.contains_key(&parent),
            "The host evaluates price questions directly from the observed merchant records"
        );
        ensure!(
            self.unresolved(parent),
            "This question already has a recorded answer; no follow-up is needed"
        );
        let text = input.text.split_whitespace().collect::<Vec<_>>().join(" ");
        ensure!(
            (4..=240).contains(&text.chars().count()),
            "A follow-up needs four to 240 characters"
        );
        ensure!(
            !self.questions.iter().any(|q| q.eq_ignore_ascii_case(&text)),
            "This follow-up repeats an existing question"
        );
        ensure!(
            self.follow_ups(parent).count() < MAX_FOLLOW_UPS
                && self.questions.len() < MAX_TOTAL_QUESTIONS,
            "Follow-up limit reached; record what the evidence shows"
        );
        self.parents.resize(self.questions.len(), None);
        self.parents.push(Some(parent));
        self.questions.push(text);
        self.bindings.push(None);
        Ok(())
    }

    /// Retain slot numbers referenced by resumed model messages when dropping invalid lineage.
    pub(super) fn restore(mut self) -> Self {
        let len = self.questions.len();
        self.parents.resize(len, None);
        for index in 0..len {
            if self.parents[index].is_some_and(|p| p >= index || self.parents[p].is_some()) {
                self.parents[index] = None;
            }
        }
        self.bindings.resize(len, None);
        for observation in &mut self.observations {
            if !observation.intact() {
                observation.receipt = None;
                observation.text.clear();
            }
        }
        for index in 0..self.bindings.len() {
            if self.binding(index).is_none() {
                self.bindings[index] = None;
            }
        }
        self
    }

    pub(super) fn charge_web(&mut self, fetching: bool) -> Result<()> {
        ensure!(
            self.attempts < self.limit,
            "Research web budget exhausted; report unresolved questions"
        );
        let remaining = self.limit - self.attempts;
        let unresolved = (0..self.questions.len())
            .filter(|&i| self.parent(i).is_none() && self.unresolved(i))
            .count() as u32;
        let eligible = self.leads.iter().filter(|url| self.eligible(url)).count() as u32;
        let required = self
            .required_sources
            .iter()
            .filter(|url| self.required_unread(url))
            .count() as u32;
        ensure!(
            fetching || remaining > required.max(unresolved.min(eligible)),
            "Remaining web calls are reserved for unopened leads. Inspect the research status; read a relevant lead or dismiss irrelevant leads before searching again"
        );
        self.attempts += 1;
        Ok(())
    }
    pub(super) fn status(&self) -> Value {
        let owners = (0..self.questions.len()).filter(|&i| self.parent(i).is_none());
        let total = owners.clone().count();
        let resolved = owners.filter(|&i| !self.unresolved(i)).count();
        let open_gaps = (0..self.questions.len())
            .filter(|&i| !self.price_queries.contains_key(&i) && self.unresolved(i))
            .map(|i| {
                let gap = match self.binding(i) {
                    None => "no excerpt recorded",
                    Some(b) if b.conflicting => "conflicting excerpts",
                    Some(b) => b
                        .unresolved_gap(sources::requests_verification(&self.questions[i]))
                        .unwrap_or_default(),
                };
                json!({"question":i+1,"gap":gap,"followUps":self.follow_ups(i).map(|f| f+1).collect::<Vec<_>>()})
            })
            .collect::<Vec<_>>();
        json!({
            "remainingWebAttempts": self.limit.saturating_sub(self.attempts),
            "coverage": {"resolved": resolved, "total": total},
            "openGaps": open_gaps,
            "questions": self.questions.iter().enumerate().map(|(i,text)| {
                if let Some(query) = self.price_queries.get(&i) {
                    return json!({"id":i+1,"priceQuery":query,"state":query.assess(self.observations.iter()).state()});
                }
                let verification_requested = sources::requests_verification(text);
                let mut entry = json!({"id":i+1,"question":text,"verificationRequested":verification_requested,"state":match self.binding(i) {
                    None => "unresolved",
                    Some(b) if b.conflicting => "conflicting",
                    Some(b) if b.unresolved_gap(verification_requested).is_some() => "unresolved",
                    Some(_) => "excerpt-recorded",
                }});
                if let Some(parent) = self.parent(i) {
                    entry["followUpOf"] = json!(parent + 1);
                }
                entry
            }).collect::<Vec<_>>(),
            "unopenedLeads": self.leads.iter().filter(|url| self.eligible(url)).collect::<Vec<_>>(),
            "requiredSources": self.required_sources.iter().map(|url| {
                json!({"url":url,"state":if self.required_unread(url) { "unread" } else { "read" }})
            }).collect::<Vec<_>>(),
            "sources": self.observations.iter().enumerate().filter(|(_,o)| o.valid_receipt()).map(|(i,o)| {
                json!({"id":i+1,"url":o.url,"fetchedAt":o.fetched_at,"contentDigest":o.digest})
            }).collect::<Vec<_>>()
        })
    }

    pub(super) fn record(&mut self, args: Value) -> Result<()> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            action: String,
            question: usize,
            citations: Vec<Citation>,
            #[serde(default)]
            conflicting: bool,
            gap: Option<String>,
        }
        let input: Input = serde_json::from_value(args)?;
        ensure!(
            (1..=self.questions.len()).contains(&input.question),
            "Choose a question from status"
        );
        match (input.action.as_str(), &input.gap) {
            ("record", None) => {}
            ("context", Some(gap))
                if !input.conflicting && !gap.trim().is_empty() && gap.chars().count() <= 240 => {}
            _ => anyhow::bail!(
                "For background context, give a short nonempty gap instead of an answer or conflict"
            ),
        }
        let index = input.question - 1;
        ensure!(
            !self.price_queries.contains_key(&index),
            "The host evaluates price questions directly from the observed merchant records"
        );
        ensure!(
            (1..=3).contains(&input.citations.len()),
            "Supply one to three exact quotes"
        );
        let mut bodies = std::collections::HashSet::new();
        for citation in &input.citations {
            let observation = self
                .observation(citation.source)
                .filter(|observation| observation.valid_receipt())
                .context("Unknown or unverified observation; fetch a source first")?;
            ensure!(
                citation.quote.chars().count() <= self.quote_limit
                    && observation.matches_quote(&citation.quote),
                "Quote is not an exact, bounded passage from the observation"
            );
            bodies.insert(observation.digest.as_str());
        }
        ensure!(
            !input.conflicting || bodies.len() >= 2,
            "A conflict requires at least two distinct observed bodies"
        );
        ensure!(
            input.conflicting || !self.bindings[index].as_ref().is_some_and(|b| b.conflicting),
            "A recorded conflict remains unresolved for this research task"
        );
        self.bindings[index] = Some(Binding {
            citations: input.citations,
            conflicting: input.conflicting,
            gap: input.gap,
        });
        Ok(())
    }

    pub(super) fn render(&self) -> (String, bool) {
        let mut complete = true;
        let header = if self.price_queries.is_empty() {
            "Research evidence · quoted excerpts, not an independent verification of the source"
        } else {
            "公开研究证据 · 商家报价记录与原文摘录"
        };
        let mut parts = vec![header.to_owned()];
        let order = (0..self.questions.len())
            .filter(|&i| self.parent(i).is_none())
            .flat_map(|i| std::iter::once(i).chain(self.follow_ups(i)));
        for index in order {
            let question = &self.questions[index];
            let follow_up = self.parent(index).is_some();
            if let Some(query) = self.price_queries.get(&index) {
                parts.push(format!("**门店报价 · {}**", query.title()));
                let assessment = query.assess(self.observations.iter());
                complete &= assessment.supported();
                parts.extend(assessment.render());
                continue;
            }
            if follow_up {
                parts.push(format!("Follow-up · {}", literal(question)));
            } else {
                parts.push(format!("**{}**", literal(question)));
            }
            let Some(binding) = self.binding(index) else {
                complete &= follow_up;
                parts.push("Unresolved: no supporting excerpt was recorded.".into());
                continue;
            };
            if binding.conflicting {
                complete &= follow_up;
                parts.push("Unresolved: conflicting excerpts.".into());
            } else if let Some(gap) =
                binding.unresolved_gap(sources::requests_verification(question))
            {
                complete &= follow_up;
                parts.push(format!("Unresolved: {}", literal(gap)));
                parts.push("Background excerpts".into());
            }
            for citation in &binding.citations {
                let source = &self.observations[citation.source - 1];
                parts.push(format!(
                    "> {}\n\n<{}> · fetched {}",
                    literal(&citation.quote),
                    source.url,
                    source.fetched_at
                ));
            }
        }
        for url in self
            .required_sources
            .iter()
            .filter(|url| self.required_unread(url))
        {
            complete = false;
            parts.push(format!("Required source unread: <{url}>"));
        }
        (parts.join("\n\n"), complete)
    }
}
