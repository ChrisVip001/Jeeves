//! Approval push core lives in `jeeves_assistant::hosts::approval_push`; this module keeps its tests
//! bound to the JSON-RPC host fixture.
pub use jeeves_assistant::hosts::approval_push::*;

#[cfg(test)]
mod tests;
