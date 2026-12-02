//! Deterministic acceptance and observations derived from workspace evidence and settled operations.
pub mod capability;
pub mod observe;
pub mod source_supports;
pub mod verify;

#[cfg(test)]
mod observe_tests;
#[cfg(test)]
mod verify_tests;
