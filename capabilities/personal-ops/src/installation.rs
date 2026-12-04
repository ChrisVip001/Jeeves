use jeeves_runtime::capability::Capability;
use jeeves_runtime::capability::{Mount, ToolRegistry};
pub struct Pack;
impl Capability for Pack {
    fn id(&self) -> &'static str {
        "personal-ops"
    }
    fn manifest(&self) -> &'static str {
        include_str!("../capability.toml")
    }
    fn assets(&self) -> &'static [(&'static str, &'static str)] {
        &[
            (
                "workflows/reviewed-document.json",
                include_str!("../workflows/reviewed-document.json"),
            ),
            (
                "workflows/email.json",
                include_str!("../workflows/email.json"),
            ),
            (
                "workflows/feishu.json",
                include_str!("../workflows/feishu.json"),
            ),
        ]
    }
    fn register(&self, tools: &mut ToolRegistry, mount: &Mount) {
        for tool in crate::schedules::schedule_tools() {
            tools.register(tool);
        }
        if let Some((home, planner)) = mount.connectors {
            crate::connector_settings::register_configured(tools, home, planner);
        }
    }
}
