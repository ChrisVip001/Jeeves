//! Channel adapter types and capabilities.
use jeeves_protocol::InteractionSource;
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct ChannelCapabilities {
    pub markdown: bool,
    pub buttons: bool,
    pub edit_message: bool,
    pub files: bool,
    pub max_text_len: usize,
    pub groups: bool,
}

#[derive(Clone, Debug)]
pub struct ChannelTarget {
    pub channel: String,
    pub chat_id: String,
    pub reply_to: Option<String>,
}

#[derive(Clone, Debug)]
pub struct OutboundMessage {
    pub text: String,
    pub card: Option<Value>,
}

#[derive(Clone, Debug)]
pub struct SendReceipt {
    pub ok: bool,
    pub message_id: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct InboundMessage {
    pub source_key: String,
    pub conversation: String,
    pub text: String,
    pub sender_id: String,
    pub chat_id: String,
    pub source: Option<InteractionSource>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeState {
    Ready,
    Unauthorized,
    Offline,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct ChannelProbe {
    pub id: String,
    pub state: ProbeState,
    pub detail: Option<String>,
}
