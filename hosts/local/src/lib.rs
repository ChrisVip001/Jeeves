//! Local host assembly for the three Jeeves agents. General runs on the shared
//! kernel with a direct host-shell environment; Personal account helpers stay intact.
#[cfg(feature = "personal")]
mod account;
mod general;
mod general_auth;
mod general_env;
mod general_hooks;
mod general_mcp;
mod general_shell;
pub use general_shell::shell_environment;
mod general_snapshot;
pub mod general_state;
#[cfg(feature = "personal")]
pub use account::{account, advice};
pub use agent_general::{SessionMeta, ShellMode};
pub use agent_models::Client;
use agent_models::Provider;
pub use general::{
    CompactionConfig, ExecutionEvidence, GatewayConfig, GeneralConfig, GeneralEvent, GeneralHost,
    GeneralSessionView, GeneralTurn, ProviderKind, TranscriptEntry, Verification,
    apply_gateway_route,
};
pub use general_mcp::McpServer;
use std::io;

pub fn model(vendor: &str, model: &str, key: &str) -> io::Result<Client> {
    let provider = match vendor {
        "deepseek" => Provider::DeepSeek,
        "gpt" | "openai" | "openai-responses" => Provider::Gpt,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported provider",
            ));
        }
    };
    Client::new(provider, model, key).map_err(|_| io::Error::other("invalid model ID or API key"))
}
