//! Session-local image storage. Only the private file representation uses
//! references. Provider requests and exported context keep their data URLs.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

const MAX_BYTES: usize = 20 * 1024 * 1024;
const ENCODED_LIMIT: usize = MAX_BYTES.div_ceil(3) * 4 + 64;
const REFERENCE: &str = "jeeves-image:";

pub(super) fn normalize_images(images: Vec<String>) -> Result<Vec<String>, String> {
    if images.len() > 8 {
        return Err("at most 8 images can be attached to one message".to_owned());
    }
    let mut out = Vec::new();
    for image in images {
        let image = image.trim();
        if image.is_empty() {
            continue;
        }
        let bytes = if image.starts_with("data:") {
            let (meta, data) = image.split_once(',').ok_or("invalid image data URL")?;
            if !meta.starts_with("data:image/") || !meta.ends_with(";base64") {
                return Err("only base64 image data URLs are supported".into());
            }
            if data.len() > ENCODED_LIMIT {
                return Err("image is larger than 20 MB".into());
            }
            STANDARD
                .decode(data)
                .map_err(|_| "invalid base64 image data")?
        } else {
            let mut buf = Vec::new();
            std::fs::File::open(image)
                .and_then(|file| file.take(MAX_BYTES as u64 + 1).read_to_end(&mut buf))
                .map_err(|e| format!("could not read image {image}: {e}"))?;
            buf
        };
        if bytes.len() > MAX_BYTES {
            return Err("image is larger than 20 MB".into());
        }
        let mime = match bytes.as_slice() {
            b if b.starts_with(b"\x89PNG\r\n\x1a\n") => "image/png",
            b if b.starts_with(b"\xff\xd8\xff") => "image/jpeg",
            b if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") => "image/gif",
            b if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") => "image/webp",
            _ if image.starts_with("data:") => {
                return Err("unsupported image type (use PNG, JPEG, GIF or WebP)".into());
            }
            _ => return Err(format!("unsupported image type: {image}")),
        };
        out.push(format!("data:{mime};base64,{}", STANDARD.encode(bytes)));
    }
    Ok(out)
}

fn image_id(url: &str) -> String {
    format!("{:x}", Sha256::digest(url.as_bytes()))
}

fn read_image(dir: &Path, id: &str) -> io::Result<String> {
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("invalid session image reference"));
    }
    let path = dir.join(format!("image-{id}"));
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > ENCODED_LIMIT as u64 {
        return Err(invalid("invalid session image"));
    }
    let url = std::fs::read_to_string(path)?;
    if !url.starts_with("data:image/") || image_id(&url) != id {
        return Err(invalid("session image has changed"));
    }
    Ok(url)
}

fn image_ref(dir: &Path, url: &str) -> io::Result<String> {
    if url.len() > ENCODED_LIMIT {
        return Err(invalid("image is too large"));
    }
    let id = image_id(url);
    let path = dir.join(format!("image-{id}"));
    if path.try_exists()? {
        read_image(dir, &id)?;
    } else {
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(url.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist_noclobber(path)?;
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(format!("{REFERENCE}{id}"))
}

// Only user attachment fields are eligible. Never interpret model or tool text as a path.
fn user_images(state: &mut Option<AgentState<Value>>) -> impl Iterator<Item = &mut String> {
    state
        .iter_mut()
        .flat_map(AgentState::model_states_mut)
        .filter_map(|msg| {
            if msg.get("role")? != "user" {
                return None;
            }
            msg.get_mut("images")?.as_array_mut()
        })
        .flatten()
        .filter_map(|v| {
            if let Value::String(s) = v {
                Some(s)
            } else {
                None
            }
        })
}

impl StoredSession {
    fn image_slots(&mut self) -> impl Iterator<Item = &mut String> {
        self.prompt_images
            .iter_mut()
            .chain(user_images(&mut self.state))
            .chain(self.checkpoints.iter_mut().flat_map(|cp| {
                cp.prompt_images
                    .iter_mut()
                    .chain(user_images(&mut cp.state))
            }))
    }

    pub(super) fn load_images(&mut self, dir: &Path) -> io::Result<()> {
        for image in self.image_slots() {
            if let Some(id) = image.strip_prefix(REFERENCE) {
                *image = read_image(dir, id)?;
            }
        }
        Ok(())
    }

    pub(super) fn write_session(&mut self, dir: &Path, writer: impl Write) -> io::Result<()> {
        // Swap only the large fields, then restore even on a failed write.
        // This avoids cloning the full history just to serialize a session.
        let mut originals = Vec::new();
        let result = (|| {
            for image in self.image_slots() {
                if image.starts_with(REFERENCE) {
                    return Err(invalid("reserved session image reference"));
                }
                let old = if image.len() > 16 * 1024 && image.starts_with("data:image/") {
                    let reference = image_ref(dir, image)?;
                    Some(std::mem::replace(image, reference))
                } else {
                    None
                };
                originals.push(old);
            }
            serde_json::to_writer(writer, &self)?;
            Ok(())
        })();
        for (image, old) in self.image_slots().zip(originals) {
            if let Some(old) = old {
                *image = old;
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_and_duplicate_images_survive_reload_and_failed_save() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("case");
        std::fs::create_dir(&dir)?;
        let path = dir.join("session.json");
        let url = format!(
            "data:image/png;base64,iVBORw0KGgoA{}",
            "A".repeat(64 * 1024)
        );
        let mut stored = StoredSession {
            prompt_images: vec![url.clone()],
            state: Some(serde_json::from_value(json!({
                "history":[{"reply":{"text":"","calls":[],"usage":{},"state":{"role":"user","images":[url],"content":"jeeves-image:example"}},"observations":[]}],
                "phase":"Ready","usage":[]
            })).unwrap()),
            ..Default::default()
        };
        stored.meta.id = "case".into();
        stored.checkpoints.push(TurnCheckpoint {
            state: stored.state.clone(),
            prompt_images: stored.prompt_images.clone(),
            ..Default::default()
        });
        let original = serde_json::to_vec(&stored)?;
        std::fs::write(&path, &original)?;
        let mut session = SessionSlot::load(path.clone())?;
        session.save()?;
        assert!(path.metadata()?.len() < 2000);
        assert_eq!(std::fs::read_dir(&dir)?.count(), 2);
        let mut reloaded = SessionSlot::load(path.clone())?;
        assert_eq!(serde_json::to_vec(&reloaded.stored)?, original);
        let mut sink = [0u8; 2];
        assert!(reloaded.stored.write_session(&dir, &mut sink[..]).is_err());
        assert_eq!(serde_json::to_vec(&reloaded.stored)?, original);

        let blob = dir.join(format!("image-{}", image_id(&url)));
        let backup = temp.path().join("original");
        std::fs::rename(&blob, &backup)?;
        assert!(SessionSlot::load(path.clone()).is_err());
        std::os::unix::fs::symlink(&backup, &blob)?;
        assert!(SessionSlot::load(path.clone()).is_err());
        std::fs::rename(&blob, temp.path().join("link"))?;
        std::fs::write(&blob, "data:image/png;base64,modified")?;
        assert!(SessionSlot::load(path).is_err());
        assert!(read_image(&dir, "../outside").is_err());
        Ok(())
    }
}
