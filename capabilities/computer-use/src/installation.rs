use jeeves_runtime::capability::Capability;
use jeeves_runtime::capability::{Mount, ToolRegistry};
pub struct Pack;
impl Capability for Pack {
    fn id(&self) -> &'static str {
        "computer-use"
    }
    fn manifest(&self) -> &'static str {
        include_str!("../capability.toml")
    }
    fn register(&self, tools: &mut ToolRegistry, mount: &Mount) {
        if let Some(host) = &mount.browser {
            tools.register_exclusive(crate::browser_tools::browser_observe(host.clone()));
            tools.register_exclusive(crate::browser_tools::browser_act(host.clone()));
            tools.register_exclusive(crate::browser_tools::browser_batch(host.clone()));
        }
        if mount.desktop {
            tools.register_exclusive(crate::window_tools::computer_observe());
            tools.register_exclusive(crate::window_tools::computer_act());
        }
    }
}
