//! Edge hosts the Runtime supervises: a task browser, the selected Mac window and approval push.
//! Each holds only what its own protocol needs and never receives the JSON-RPC host.
pub mod approval_push;
pub mod browser;
pub mod desktop;
pub mod devices;
