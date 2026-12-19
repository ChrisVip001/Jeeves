//! Versioned product requests and narrow delegation envelopes. No transport or credentials.
mod delegation;
mod product;
pub use delegation::Delegation;
pub use product::{CommandRecord, ContextSelection, Goal, PersonalCommand};
