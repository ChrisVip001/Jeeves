use jeeves_protocol::{ErrorObject, TurnAttachment, codes};

fn invalid(message: impl ToString) -> ErrorObject {
    ErrorObject {
        code: codes::INVALID_PARAMS,
        message: message.to_string(),
        data: None,
    }
}

fn internal(error: impl std::fmt::Display) -> ErrorObject {
    ErrorObject {
        code: codes::INTERNAL_ERROR,
        message: error.to_string(),
        data: None,
    }
}

/// Media types we accept for attachments, by file extension — the extension wins over the
/// client's hint (a renamed file is the user's problem; a wrong content-type is worse).
/// Only images ride as content blocks: other files keep the "path mentioned in text" route,
/// where the model can open them with read_file.
pub fn media_type_for_extension(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// The hard cap per image (raw bytes). Mirrors the upload endpoint's 20 MiB; base64
/// inflates by 4/3, so this is also the honest ceiling for what one request can carry.
pub const IMAGE_MAX_BYTES: usize = 20 * 1024 * 1024;

/// Load staged media before handing working messages to the execution model.
/// Filesystem reads and digest checks run outside the async executor.
pub async fn resolve_attachments(
    home: std::path::PathBuf,
    attachments: Option<Vec<TurnAttachment>>,
    provider_id: &str,
    vision: bool,
    digests: Option<Vec<String>>,
) -> Result<Vec<jeeves_provider::ContentBlock>, ErrorObject> {
    let Some(attachments) = attachments else {
        return Ok(Vec::new());
    };
    if attachments.is_empty() {
        return Ok(Vec::new());
    }
    if super::turn_capability::has_image(Some(&attachments)) && !vision {
        let reason = super::turn_capability::refusal_for_missing_line("multimodal")
            .unwrap_or_else(|| "你的模型看不了图。".to_string());
        return Err(invalid(format!("{reason}（当前配置 {provider_id}）")));
    }
    tokio::task::spawn_blocking(move || load_attachments(&home, &attachments, digests.as_deref()))
        .await
        .map_err(internal)?
}

fn load_attachments(
    home: &std::path::Path,
    attachments: &[TurnAttachment],
    digests: Option<&[String]>,
) -> Result<Vec<jeeves_provider::ContentBlock>, ErrorObject> {
    let bad = |message: String| invalid(message);
    let home_real = home
        .canonicalize()
        .map_err(|e| bad(format!("The home directory is unavailable: {e}")))?;
    if digests.is_some_and(|values| values.len() != attachments.len()) {
        return Err(bad("Attachment count differs from admission".into()));
    }
    let mut images = Vec::new();
    for (index, attachment) in attachments.iter().enumerate() {
        let path = checked_path(&home_real, attachment).map_err(&bad)?;
        let expected = digests.map(|values| values[index].as_str());
        if super::turn_capability::required_line(Some(std::slice::from_ref(attachment)))
            == "video-understanding"
        {
            if let Some(expected) = expected
                && file_digest(&path).map_err(&bad)? != expected
            {
                return Err(bad("Video attachment changed since admission".into()));
            }
            images.push(jeeves_provider::ContentBlock::Text {
                text: format!("Video attachment: {}", path.display()),
            });
            continue;
        }
        let media_type = path
            .extension()
            .and_then(|e| e.to_str())
            .and_then(media_type_for_extension)
            .map(str::to_string)
            .or_else(|| {
                attachment
                    .media_type
                    .as_deref()
                    .filter(|m| m.starts_with("image/"))
                    .map(str::to_string)
            })
            .ok_or_else(|| {
                bad(format!(
"Attachment {} is not a recognised image type (png / jpg / jpeg / gif / webp); for any other file, put the path in the message and the model will open it with read_file.",
                    attachment.path
                ))
            })?;
        let bytes =
            std::fs::read(&path).map_err(|e| bad(format!("Could not read the attachment: {e}")))?;
        if expected.is_some_and(|digest| jeeves_state::ledger::digest_of(&bytes) != digest) {
            return Err(bad("Image attachment changed since admission".into()));
        }
        if bytes.len() > IMAGE_MAX_BYTES {
            return Err(bad(format!(
                "Attachment {} is {} bytes, over the per-image limit of {IMAGE_MAX_BYTES}.",
                attachment.path,
                bytes.len()
            )));
        }
        let (width, height) = jeeves_provider::image_meta::size(&bytes).ok_or_else(|| {
            bad(format!(
"Attachment {} has no readable dimensions — its header is not a complete png / jpg / gif / webp, so it is probably corrupt, or only had its extension changed.",
                attachment.path
            ))
        })?;
        if width > jeeves_provider::image_meta::MAX_EDGE
            || height > jeeves_provider::image_meta::MAX_EDGE
        {
            return Err(bad(format!(
                "Attachment {} is {width}×{height}, one side over the local conservative limit of {}: a remote vision model would refuse it outright (a bare \"unsupported image\"), so it is caught here. Send a long screenshot in pieces — a few images no taller than {} keep the text legible; squeezing it into one only blurs it.",
                attachment.path,
                jeeves_provider::image_meta::MAX_EDGE,
                jeeves_provider::image_meta::MAX_EDGE
            )));
        }
        use base64::Engine as _;
        images.push(jeeves_provider::ContentBlock::Image {
            media_type: media_type.to_string(),
            data: base64::engine::general_purpose::STANDARD.encode(&bytes),
        });
    }
    Ok(images)
}

fn checked_path(
    home: &std::path::Path,
    attachment: &TurnAttachment,
) -> Result<std::path::PathBuf, String> {
    let path = home
        .join(&attachment.path)
        .canonicalize()
        .map_err(|_| format!("Attachment is missing or unreadable: {}", attachment.path))?;
    if !path.starts_with(home) {
        return Err(format!(
            "Attachment {} is outside home — use a staged upload.",
            attachment.path
        ));
    }
    if !path.is_file() {
        return Err(format!(
            "Attachment is not a regular file: {}",
            attachment.path
        ));
    }
    Ok(path)
}

fn file_digest(path: &std::path::Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut file = std::fs::File::open(path).map_err(|e| format!("Cannot open attachment: {e}"))?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).map_err(|e| format!("Cannot read attachment: {e}"))?;
    Ok(format!("{:x}", hash.finalize()))
}

pub async fn attachment_digests(
    home: std::path::PathBuf,
    items: &[TurnAttachment],
) -> Result<Vec<String>, ErrorObject> {
    let items = items.to_vec();
    tokio::task::spawn_blocking(move || {
        let home = home
            .canonicalize()
            .map_err(|e| format!("Cannot resolve upload directory: {e}"))?;
        items
            .iter()
            .map(|item| file_digest(&checked_path(&home, item)?))
            .collect::<Result<Vec<_>, String>>()
    })
    .await
    .map_err(internal)?
    .map_err(invalid)
}
