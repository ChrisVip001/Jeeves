//! All messages come from one local panel. It revokes input synchronously
//! before telling the host to cancel inference. Never drop an action reply.
use super::*;
use jeeves_digital::desktop::Panel;

pub(super) struct Bridge {
    pub panel: Panel,
    pub version: u64,
    pub view: String,
    pub partial: bool,
    pub local_field: bool,
    pub review: bool,
    #[cfg(test)]
    pub fixed_effort: bool,
    #[cfg(test)]
    pub fast_effort: Option<Reasoning>,
    #[cfg(test)]
    pub cold: bool,
    pub reset: bool,
    pending: Option<String>,
    sequence: u64,
}

impl Bridge {
    pub fn new(panel: Panel) -> Self {
        Self {
            panel,
            version: 0,
            view: String::new(),
            partial: false,
            local_field: false,
            review: false,
            #[cfg(test)]
            fixed_effort: false,
            #[cfg(test)]
            fast_effort: None,
            #[cfg(test)]
            cold: false,
            reset: false,
            pending: None,
            sequence: 0,
        }
    }

    pub async fn send(&mut self, value: Value) -> io::Result<()> {
        tokio::time::timeout(
            Duration::from_secs(3),
            self.panel.send(&serde_json::to_vec(&value)?),
        )
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
    }

    pub async fn read(&mut self) -> io::Result<Value> {
        Ok(serde_json::from_slice(&self.panel.receive().await?)?)
    }

    pub fn input(&mut self, event: &Value) -> io::Result<()> {
        let v = event["version"]
            .as_u64()
            .filter(|v| *v > self.version)
            .ok_or_else(|| invalid("Stale desktop input."))?;
        self.pending = match event["kind"].as_str() {
            Some("pause") => {
                self.reset |= event["reset"] == true;
                if self.reset {
                    self.review = false;
                }
                None
            }
            Some("input") => {
                let text = event["text"]
                    .as_str()
                    .filter(|t| !t.trim().is_empty() && t.len() <= 32768)
                    .ok_or_else(|| invalid("Invalid desktop instruction."))?;
                Some(match event["speech"].as_str() {
                    Some("partial") => {
                        format!("[Still speaking. Take a clear, low-risk first step only.] {text}")
                    }
                    Some("complete") => format!(
                        "[Full utterance replaces the partial. Check receipts before continuing.] {text}"
                    ),
                    None if event.get("speech").is_none() => text.to_owned(),
                    _ => return Err(invalid("Invalid speech event.")),
                })
            }
            _ => return Err(invalid("Unexpected desktop event.")),
        };
        self.version = v;
        self.review |= event["speech"] == "complete";
        self.partial = self.pending.is_some() && event["speech"] == "partial";
        self.view.clear();
        Ok(())
    }

    pub async fn next(&mut self) -> io::Result<Option<(u64, String)>> {
        // Wake the host immediately on stop, even with no replacement input.
        if self.pending.is_none() && !self.reset {
            let event = self.read().await?;
            self.input(&event)?;
        }
        Ok(self.pending.take().map(|text| (self.version, text)))
    }

    pub async fn request(&mut self, kind: &str, data: &Value) -> io::Result<Value> {
        self.sequence += 1;
        let id = self.sequence;
        let version = self.version;
        self.send(json!({"kind":kind,"id":id,"version":version,"data":data}))
            .await?;
        tokio::time::timeout(Duration::from_secs(90), async {
            loop {
                let event = self.read().await?;
                if event["kind"] == "result" {
                    if event["id"] != id || event["version"] != version {
                        return Err(invalid("Desktop reply does not match the action."));
                    }
                    return Ok(event);
                }
                self.input(&event)?;
            }
        })
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
    }
}
