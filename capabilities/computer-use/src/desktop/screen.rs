//! A preview pins both pixels and provider. Only a separate human confirmation sends it.
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use jeeves_model::Resolved;

pub struct Preview {
    pub id: String,
    pub profile: String,
    pub resolved: Resolved,
    pub jpeg: String,
}

impl Preview {
    /// Accept a helper frame only as a bounded JPEG. Vision providers answer an oversized or
    /// malformed image with one unhelpful sentence, so the numbers are checked here.
    pub fn check(jpeg: &str) -> Result<()> {
        let bytes = STANDARD.decode(jpeg)?;
        ensure!(
            bytes.len() <= 800_000
                && bytes.starts_with(&[0xff, 0xd8])
                && jeeves_model::image_meta::size(&bytes).is_some_and(|(width, height)| {
                    (1..=jeeves_model::image_meta::MAX_EDGE).contains(&width)
                        && (1..=jeeves_model::image_meta::MAX_EDGE).contains(&height)
                }),
            "Invalid window image"
        );
        Ok(())
    }
}
