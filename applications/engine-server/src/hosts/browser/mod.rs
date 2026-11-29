//! Browser host core lives in `jeeves_assistant::hosts::browser`; this module keeps its tests bound
//! to the JSON-RPC host fixture.
pub use jeeves_assistant::hosts::browser::*;

#[cfg(test)]
mod tests;
