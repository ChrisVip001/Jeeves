//! Host-verified fetch provenance for host-selected evidence policies.
//! A receipt authenticates how the text arrived, not whether the page is true.

use crate::evidence::WebReceipt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceRead<'a> {
    Incomplete,
    Unbound,
    Read {
        requested: &'a str,
        effective: &'a str,
    },
}

impl<'a> SourceRead<'a> {
    /// Classify a successful fetch receipt, including one recovered from trusted task state.
    pub fn fetched(receipt: Option<&'a WebReceipt>) -> Self {
        match receipt {
            Some(WebReceipt::Page {
                complete: false, ..
            }) => Self::Incomplete,
            Some(WebReceipt::Page {
                requested,
                effective: Some(effective),
                complete: true,
            }) => Self::Read {
                requested,
                effective,
            },
            _ => Self::Unbound,
        }
    }
}

#[cfg(test)]
mod tests;
