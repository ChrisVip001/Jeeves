//! Edge hosts the Runtime supervises: a task browser, the selected native window and approval
//! push, plus the control leases they share. Each holds only what its own protocol needs; none
//! sees the JSON-RPC host, which reaches them through the handles exported here.
pub mod approval_push;
pub mod browser;
pub mod browser_tools;
pub mod control_lease;
pub mod desktop;
mod error;
pub mod task_binding;
pub mod window_tools;

mod installation;
pub use installation::Pack;
