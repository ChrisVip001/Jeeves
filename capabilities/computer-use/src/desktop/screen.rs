//! A preview pins both pixels and provider. Only a separate human confirmation sends it.
use jeeves_provider::Resolved;

pub struct Preview {
    pub id: String,
    pub profile: String,
    pub resolved: Resolved,
    pub jpeg: String,
}
