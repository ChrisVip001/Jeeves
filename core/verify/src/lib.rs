//! Deterministic acceptance and observations derived from workspace evidence and settled operations.
pub mod budget;
pub mod capability;
pub mod delivery_format;
pub mod observe;
pub mod source_supports;
pub mod verify;

#[cfg(test)]
mod delivery_format_tests;
#[cfg(test)]
mod observe_tests;
#[cfg(test)]
mod verify_tests;

pub mod records;
