//! Bind opaque model output to the transport and model that produced it across restarts.
use crate::{ContentBlock, Message, ProviderError, Role, Wire};
use sha2::{Digest, Sha256};

pub(crate) fn fingerprint(provider: &str, wire: Wire, base: &str, model: &str) -> String {
    let wire = if wire == Wire::DeepSeek {
        Wire::OpenAi
    } else {
        wire
    };
    let identity = serde_json::to_vec(&(provider, wire, base.trim_end_matches('/'), model))
        .expect("route strings serialize");
    format!("{:x}", Sha256::digest(identity))
}

fn opaque(block: &ContentBlock) -> bool {
    matches!(
        block,
        ContentBlock::OpenAiReasoning { .. }
            | ContentBlock::ResponseItem { .. }
            | ContentBlock::Thinking { .. }
            | ContentBlock::RedactedThinking { .. }
            | ContentBlock::ToolUse { extra: Some(_), .. }
    )
}

pub(crate) fn attach(blocks: &mut Vec<ContentBlock>, route: String) {
    if blocks.iter().any(opaque) {
        blocks.push(ContentBlock::ContinuationRoute { route });
    }
}

pub(crate) fn required(messages: &[Message]) -> Result<Option<&str>, ProviderError> {
    let mut required = None;
    for message in messages {
        if !message.content.iter().any(opaque) {
            continue;
        }
        let mut routes = message.content.iter().filter_map(|block| match block {
            ContentBlock::ContinuationRoute { route } => Some(route.as_str()),
            _ => None,
        });
        let Some(route) = routes.next() else {
            return Err(ProviderError::Api(
                "Opaque model continuation has no recorded origin. Begin a fresh turn to continue."
                    .into(),
            ));
        };
        if !matches!(message.role, Role::Assistant)
            || routes.next().is_some()
            || required.is_some_and(|previous| previous != route)
        {
            return Err(ProviderError::Api(
                "Conflicting model continuation origins. Review the saved turn before continuing."
                    .into(),
            ));
        }
        required = Some(route);
    }
    Ok(required)
}

pub(crate) fn wrong_route() -> ProviderError {
    ProviderError::Api("This continuation requires its original provider endpoint, wire and model. Restore that route or start a fresh turn.".into())
}
