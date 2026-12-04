use jeeves_runtime::capability::Capability;
use jeeves_runtime::capability::{Mount, ToolRegistry};
pub struct Pack;
impl Capability for Pack {
    fn id(&self) -> &'static str {
        "coding"
    }
    fn manifest(&self) -> &'static str {
        include_str!("../capability.toml")
    }
    fn assets(&self) -> &'static [(&'static str, &'static str)] {
        &[(
            "skills/review-edit/SKILL.md",
            include_str!("../skills/review-edit/SKILL.md"),
        )]
    }
    fn register(&self, tools: &mut ToolRegistry, _: &Mount) {
        crate::register(tools);
    }
}
