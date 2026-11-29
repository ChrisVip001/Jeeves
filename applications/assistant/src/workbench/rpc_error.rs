#[cfg(feature = "assistant")]
pub use crate::error::{internal, invalid};
#[cfg(not(feature = "assistant"))]
pub use crate::workbench::headless::{internal, invalid};
