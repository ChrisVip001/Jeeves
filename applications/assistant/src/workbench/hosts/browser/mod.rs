//! Browser host core lives in `crate::hosts::browser`; this module keeps its tests bound
//! to the JSON-RPC host fixture.
pub use crate::hosts::browser::*;

#[cfg(test)]
mod tests;
