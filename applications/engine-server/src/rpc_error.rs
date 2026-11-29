#[cfg(not(feature = "assistant"))]
pub(crate) use crate::headless::{internal, invalid};
#[cfg(feature = "assistant")]
pub(crate) use jeeves_assistant::error::{internal, invalid};
