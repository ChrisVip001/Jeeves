use jeeves_runtime::capability::Capability;
pub struct Pack;
impl Capability for Pack {
    fn id(&self) -> &'static str {
        "deep-research"
    }
    fn manifest(&self) -> &'static str {
        include_str!("../capability.toml")
    }
    fn assets(&self) -> &'static [(&'static str, &'static str)] {
        &[(
            "knowledge/source-review.md",
            include_str!("../knowledge/source-review.md"),
        )]
    }
    fn chat(
        &self,
        home: &std::path::Path,
        message: &str,
    ) -> Option<std::sync::Arc<dyn jeeves_runtime::capability::ChatProcedure>> {
        crate::capability_pack::chat(home, message)
            .ok()
            .flatten()
            .map(|pack| std::sync::Arc::new(pack) as _)
    }
}
