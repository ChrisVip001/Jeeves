//! Personal schedules and their tool registrations.
mod caldav_discovery;
pub mod calendar;
pub mod connector_settings;
pub mod document;
pub mod document_contract;
pub mod email;
pub mod feishu;
pub mod input_wait;
pub mod outbound;
pub mod records;
pub mod schedules;
pub mod trigger;

pub const MANIFEST: &str = include_str!("../capability.toml");
pub const REVIEWED_DOCUMENT: &str = include_str!("../workflows/reviewed-document.json");
pub const EMAIL: &str = include_str!("../workflows/email.json");
pub const FEISHU: &str = include_str!("../workflows/feishu.json");

pub fn workflow(path: &str) -> anyhow::Result<&'static str> {
    match path {
        "workflows/reviewed-document.json" => Ok(REVIEWED_DOCUMENT),
        "workflows/email.json" => Ok(EMAIL),
        "workflows/feishu.json" => Ok(FEISHU),
        _ => anyhow::bail!("Unregistered personal workflow {path}"),
    }
}

mod installation;
pub use installation::Pack;
