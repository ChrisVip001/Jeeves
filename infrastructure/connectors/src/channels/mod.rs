//! Inbound chat channel gateways: Lark (Feishu) and Telegram.
pub mod approvals;
pub mod bridge;
pub mod channel;
pub mod lark;
pub mod lark_inbox;
pub mod lark_proto;
pub mod launchers;
pub mod reports;
pub mod runtime_client;
pub mod shared;
pub mod telegram;

#[cfg(test)]
mod tests;
