//! Edge hosts the Runtime supervises. Core host state lives in `crate::hosts`; this
//! crate keeps only the RPC-side adapters that bind those hosts to the JSON-RPC server.
pub mod desktop;
pub mod devices;
pub use crate::hosts::{approval_push, browser};
