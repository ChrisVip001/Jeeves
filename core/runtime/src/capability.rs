//! Installation ports for statically linked capability packages.
pub use jeeves_tools::{ToolRegistry, browser::BrowserHost};
pub use jeeves_verify::capability::ChatProcedure;
use std::{path::Path, sync::Arc};

#[derive(Default)]
pub struct Mount<'a> {
    pub browser: Option<Arc<dyn BrowserHost>>,
    pub desktop: bool,
    pub connectors: Option<(&'a Path, jeeves_connectors::reviewed::EffectPlanner)>,
}

pub trait Capability: Sync + Send {
    fn id(&self) -> &'static str;
    fn manifest(&self) -> &'static str;
    fn assets(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
    fn register(&self, _tools: &mut ToolRegistry, _mount: &Mount<'_>) {}
    fn chat(&self, _home: &Path, _message: &str) -> Option<Arc<dyn ChatProcedure>> {
        None
    }
}

pub fn catalog(
    home: &Path,
    packs: &[&dyn Capability],
) -> anyhow::Result<jeeves_config::profile::PackCatalog> {
    let manifests: Vec<_> = packs.iter().map(|p| p.manifest()).collect();
    let assets: Vec<_> = packs
        .iter()
        .flat_map(|p| {
            p.assets()
                .iter()
                .map(move |(file, data)| (p.id(), *file, *data))
        })
        .collect();
    jeeves_config::profile::PackCatalog::load(home, &manifests)?.load_assets(home, &assets)
}
