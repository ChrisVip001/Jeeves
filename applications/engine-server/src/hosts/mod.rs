//! Edge hosts the Runtime supervises. Core host state lives in `jeeves_assistant::hosts`; this
//! crate keeps only the RPC-side adapters that bind those hosts to the JSON-RPC server.
pub mod desktop;
pub mod devices;
pub use jeeves_assistant::hosts::{approval_push, browser};
