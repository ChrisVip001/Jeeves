//! Edge hosts the Runtime supervises: a task browser, the selected Mac window, paired devices and
//! approval push. Each holds only what its own protocol needs and never receives the `Server`.
pub(crate) mod approval_push;
pub(crate) mod browser;
pub(crate) mod desktop;
pub(crate) mod devices;
