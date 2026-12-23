use super::{Delta, DeltaObserver, Error, Provider, Reply, anthropic, chat, gpt};
use serde_json::Value;

/// Byte-level SSE framing plus provider event dispatch. Framing follows the
/// HTML EventSource rules needed by model APIs (CR/LF/CRLF lines, `data:`
/// fields joined by newline, comments and non-data fields ignored). Only a
/// provider terminal event can yield a decision.
pub(super) struct Decoder {
    chat: Option<chat::Stream>,
    anthropic: Option<anthropic::Stream>,
    line: Vec<u8>,
    data: Vec<u8>,
    after_cr: bool,
    observer: Option<DeltaObserver>,
    pub(super) reported: Option<super::Usage>,
    pub(super) active: bool,
}

impl Decoder {
    #[cfg(test)]
    pub(super) fn new(provider: Provider) -> Self {
        Self::with_observer(provider, None)
    }

    pub(super) fn with_observer(provider: Provider, observer: Option<DeltaObserver>) -> Self {
        Self {
            chat: matches!(provider, Provider::DeepSeek | Provider::Chat)
                .then(chat::Stream::default),
            anthropic: (provider == Provider::Anthropic).then(anthropic::Stream::default),
            line: Vec::new(),
            data: Vec::new(),
            after_cr: false,
            observer,
            reported: None,
            active: false,
        }
    }

    /// Decode a raw byte chunk; UTF-8 boundaries may split arbitrarily across chunks.
    pub(super) fn push(&mut self, bytes: &[u8]) -> Result<Option<Reply<Value>>, Error> {
        for &byte in bytes {
            let skip = self.after_cr && byte == b'\n';
            self.after_cr = byte == b'\r';
            if skip {
                continue;
            }
            if !matches!(byte, b'\r' | b'\n') {
                self.line.push(byte);
            } else if self.line.is_empty() {
                if !self.data.is_empty() {
                    let payload = std::mem::take(&mut self.data);
                    let text = std::str::from_utf8(&payload).map_err(|_| Error::InvalidResponse)?;
                    if let Some(reply) = self.push_event(text)? {
                        return Ok(Some(reply));
                    }
                }
            } else {
                if let Some(value) = self.line.strip_prefix(b"data:") {
                    if !self.data.is_empty() {
                        self.data.push(b'\n');
                    }
                    self.data
                        .extend_from_slice(value.strip_prefix(b" ").unwrap_or(value));
                }
                self.line.clear();
            }
        }
        Ok(None)
    }

    /// Decode one already-unframed SSE data payload.
    pub(super) fn push_event(&mut self, payload: &str) -> Result<Option<Reply<Value>>, Error> {
        if payload == "[DONE]" {
            self.active = true;
            return self
                .chat
                .take()
                .ok_or(Error::Incomplete)?
                .finish()
                .map(Some);
        }
        let data: Value = serde_json::from_str(payload).map_err(|_| Error::InvalidResponse)?;
        if data["type"].as_str() != Some("ping") {
            self.active = true;
        }
        if !data["error"].is_null() {
            return Err(Error::InvalidResponse);
        }
        if self.anthropic.is_some() {
            let observer = self.observer.clone();
            let mut callback = |delta: Delta| {
                if let Some(observer) = &observer
                    && let Ok(mut callback) = observer.lock()
                {
                    callback(delta);
                }
            };
            if let Some(stream) = &mut self.anthropic {
                let result = stream.push_with(&data, &mut callback);
                self.reported = stream.reported_usage();
                return result;
            }
        }
        if self.chat.is_some() {
            if let Some(choices) = data["choices"].as_array()
                && let Some(choice) = choices.first()
            {
                if let Some(text) = choice["delta"]["content"].as_str()
                    && !text.is_empty()
                {
                    self.emit(Delta::Text(text.to_owned()));
                }
                if let Some(text) = choice["delta"]["reasoning_content"].as_str()
                    && !text.is_empty()
                {
                    self.emit(Delta::Reasoning(text.to_owned()));
                }
            }
            if let Some(stream) = &mut self.chat {
                let result = stream.push(&data);
                self.reported = stream.usage;
                result?;
            }
            return Ok(None);
        }
        if matches!(
            data["type"].as_str(),
            Some("response.completed" | "response.incomplete" | "response.failed")
        ) && data["response"]["usage"].is_object()
        {
            self.reported = Some(gpt::reported_usage(&data["response"]["usage"]));
        }
        match data["type"].as_str() {
            Some("response.output_text.delta") => {
                if let Some(text) = data["delta"].as_str()
                    && !text.is_empty()
                {
                    self.emit(Delta::Text(text.to_owned()));
                }
                Ok(None)
            }
            Some("response.reasoning_summary_text.delta" | "response.reasoning_text.delta") => {
                if let Some(text) = data["delta"].as_str()
                    && !text.is_empty()
                {
                    self.emit(Delta::Reasoning(text.to_owned()));
                }
                Ok(None)
            }
            Some("response.completed") => gpt::decode(&data["response"]).map(Some),
            Some("response.incomplete") => Err(gpt::incomplete_error(&data["response"])),
            Some("response.failed" | "error") | None => Err(Error::InvalidResponse),
            Some(_) => Ok(None),
        }
    }

    fn emit(&self, delta: Delta) {
        if let Some(observer) = &self.observer
            && let Ok(mut callback) = observer.lock()
        {
            callback(delta);
        }
    }
}

#[test]
fn silent_completion_requires_an_explicit_terminal_event() {
    let mut gpt = Decoder::new(Provider::Gpt);
    assert!(
        gpt.push(b"data: {\"type\":\"response.created\"}\n\n")
            .unwrap()
            .is_none()
    );
    let packet=br#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":""}]}],"usage":{"output_tokens":4}}}

"#;
    let answer = gpt.push(packet).unwrap().unwrap();
    assert_eq!(answer.usage.output, Some(4));
    assert!(answer.text.is_empty() && answer.calls.is_empty());
    let mut chat = Decoder::new(Provider::DeepSeek);
    let packet = br#"data: {"choices":[{"delta":{"content":""},"finish_reason":"stop"}]}

data: [DONE]

"#;
    assert!(chat.push(packet).unwrap().unwrap().text.is_empty());
    let mut truncated = Decoder::new(Provider::DeepSeek);
    assert!(matches!(
        truncated.push(b"data: [DONE]\n\n"),
        Err(Error::Incomplete)
    ));
}

#[test]
fn sse_framing_handles_chunks_crlf_comments_and_utf8_splits() {
    let mut decoder = Decoder::new(Provider::Gpt);
    // Multi-byte UTF-8 text split across calls, CRLF separators, a comment
    // and a non-data field must not break framing.
    let text = "数据";
    let packet = format!(
        ": keep-alive\r\nevent: message\r\ndata: {{\"type\":\"response.output_text.delta\",\"delta\":\"{text}\"}}\r\n\r\ndata: {{\"type\":\"response.completed\",\"response\":{{\"status\":\"completed\",\"output\":[{{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"{text}\"}}]}}]}}}}\r\n\r\n"
    );
    let bytes = packet.as_bytes();
    let mut reply = None;
    for chunk in bytes.chunks(3) {
        if let Some(value) = decoder.push(chunk).unwrap() {
            reply = Some(value);
            break;
        }
    }
    let reply = reply.expect("terminal reply");
    assert_eq!(reply.text, text);
}

#[test]
fn kernel_stream_observer_receives_deltas() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = seen.clone();
    let mut decoder = Decoder::with_observer(
        Provider::Gpt,
        Some(std::sync::Arc::new(std::sync::Mutex::new(Box::new(
            move |delta| {
                sink.lock().unwrap().push(delta);
            },
        )))),
    );
    let packet = b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"Hel\"}\n\n\
data: {\"type\":\"response.output_text.delta\",\"delta\":\"lo\"}\n\n\
data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hello\"}]}]}}\n\n";
    let reply = decoder.push(packet).unwrap().unwrap();
    assert_eq!(reply.text, "Hello");
    assert_eq!(
        seen.lock().unwrap().clone(),
        vec![Delta::Text("Hel".into()), Delta::Text("lo".into())]
    );
}
