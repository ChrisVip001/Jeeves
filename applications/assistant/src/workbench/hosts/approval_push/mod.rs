//! Approval push core lives in `crate::hosts::approval_push`; this module keeps its tests
//! bound to the JSON-RPC host fixture.
pub use crate::hosts::approval_push::*;

#[cfg(test)]
mod tests;
