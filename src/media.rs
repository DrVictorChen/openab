use crate::acp::ContentBlock;
use crate::config::SttConfig;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use image::ImageReader;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::LazyLock;
use tracing::{debug, error, info, warn};

/// Reusable HTTP client for downloading attachments (shared across adapters).
pub static HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .expect("static HTTP client must build")
});

/// Maximum dimension (width or height) for resized images.
const IMAGE_MAX_DIMENSION_PX: u32 = 1200;

/// JPEG quality for compressed output.
const IMAGE_JPEG_QUALITY: u8 = 75;

/// Download an image from a URL, resize/compress it, and return as a ContentBlock.
/// Pass `auth_token` for platforms that require authentication (e.g. Slack private files).
pub async fn download_and_encode_image(
    url: &str,
    mime_hint: Option<&str>,
    filename: &str,
    size: u64,
    auth_token: Option<&str>,
) -> Option<ContentBlock> {
    const MAX_SIZE: u64 = 10 * 1024 * 1024; // 10 MB

    if url.is_empty() {
        return None;
    }

    let mime = mime_hint.or_else(|| {
        filename
            .rsplit('.')
            .next()
            .and_then(|ext| match ext.to_lowercase().as_str() {
                "png" => Some("image/png"),
                "jpg" | "jpeg" => Some("image/jpeg"),
                "gif" => Some("image/gif"),
                "webp" => Some("image/webp"),
                _ => None,
            })
    });

    let Some(mime) = mime else {
        debug!(filename, "skipping non-image attachment");
        return None;
    };
    let mime = mime.split(';').next().unwrap_or(mime).trim();
    if !mime.starts_with("image/") {
        debug!(filename, mime, "skipping non-image attachment");
        return None;
    }

    if size > MAX_SIZE {
        error!(filename, size, "image exceeds 10MB limit");
        return None;
    }

    let mut req = HTTP_CLIENT.get(url);
    if let Some(token) = auth_token {
        req = req.header("Authorization", format!("Bearer {token}"));
    }

    let response = match req.send().await {
        Ok(resp) => resp,
        Err(e) => { error!(url, error = %e, "download failed"); return None; }
    };
    if !response.status().is_success() {
        error!(url, status = %response.status(), "HTTP error downloading image");
        return None;
    }
    let bytes = match response.bytes().await {
        Ok(b) => b,
        Err(e) => { error!(url, error = %e, "read failed"); return None; }
    };

    if bytes.len() as u64 > MAX_SIZE {
        error!(filename, size = bytes.len(), "downloaded image exceeds limit");
        return None;
    }

    let (output_bytes, output_mime) = match resize_and_compress(&bytes) {
        Ok(result) => result,
        Err(e) => {
            if bytes.len() > 1024 * 1024 {
                error!(filename, error = %e, size = bytes.len(), "resize failed and original too large, skipping");
                return None;
            }
            debug!(filename, error = %e, "resize failed, using original");
            (bytes.to_vec(), mime.to_string())
        }
    };

    debug!(
        filename,
        original_size = bytes.len(),
        compressed_size = output_bytes.len(),
        "image processed"
    );

    let encoded = BASE64.encode(&output_bytes);
    Some(ContentBlock::Image {
        media_type: output_mime,
        data: encoded,
    })
}

/// Download an audio file and transcribe it via the configured STT provider.
/// Pass `auth_token` for platforms that require authentication.
pub async fn download_and_transcribe(
    url: &str,
    filename: &str,
    mime_type: &str,
    size: u64,
    stt_config: &SttConfig,
    auth_token: Option<&str>,
) -> Option<String> {
    const MAX_SIZE: u64 = 25 * 1024 * 1024; // 25 MB (Whisper API limit)

    if size > MAX_SIZE {
        error!(filename, size, "audio exceeds 25MB limit");
        return None;
    }

    let mut req = HTTP_CLIENT.get(url);
    if let Some(token) = auth_token {
        req = req.header("Authorization", format!("Bearer {token}"));
    }

    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        error!(url, status = %resp.status(), "audio download failed");
        return None;
    }
    let bytes = resp.bytes().await.ok()?.to_vec();

    crate::stt::transcribe(&HTTP_CLIENT, stt_config, bytes, filename.to_string(), mime_type).await
}

/// Resize image so longest side <= IMAGE_MAX_DIMENSION_PX, then encode as JPEG.
/// GIFs are passed through unchanged to preserve animation.
pub fn resize_and_compress(raw: &[u8]) -> Result<(Vec<u8>, String), image::ImageError> {
    let reader = ImageReader::new(Cursor::new(raw))
        .with_guessed_format()?;

    let format = reader.format();

    if format == Some(image::ImageFormat::Gif) {
        return Ok((raw.to_vec(), "image/gif".to_string()));
    }

    let img = reader.decode()?;
    let (w, h) = (img.width(), img.height());

    let img = if w > IMAGE_MAX_DIMENSION_PX || h > IMAGE_MAX_DIMENSION_PX {
        let max_side = std::cmp::max(w, h);
        let ratio = f64::from(IMAGE_MAX_DIMENSION_PX) / f64::from(max_side);
        let new_w = (f64::from(w) * ratio) as u32;
        let new_h = (f64::from(h) * ratio) as u32;
        img.resize(new_w, new_h, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };

    let mut buf = Cursor::new(Vec::new());
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, IMAGE_JPEG_QUALITY);
    img.write_with_encoder(encoder)?;

    Ok((buf.into_inner(), "image/jpeg".to_string()))
}

/// Check if a MIME type is audio.
pub fn is_audio_mime(mime: &str) -> bool {
    mime.starts_with("audio/")
}


// --- Non-media attachment downloads ---

/// Hard cap on non-media attachment size, matches the 25 MB Discord upload
/// limit (and keeps us from filling /tmp unexpectedly).
const NON_MEDIA_MAX_SIZE: u64 = 25 * 1024 * 1024;

/// Max attachments to download per message.
const NON_MEDIA_MAX_COUNT: usize = 5;

/// Describes one attached file for inclusion in `download_non_media_attachments`' result.
pub struct AttachmentSpec<'a> {
    pub url: &'a str,
    pub filename: &'a str,
    pub size: u64,
    pub content_type: Option<&'a str>,
}

/// Download non-image / non-audio attachments to `/tmp/openab_attachments/{session_key}/`
/// and return human-readable lines the caller can inject into the prompt as
/// "Attached files: \n...". Called for file types that neither the image
/// encoder nor the STT path handles (PDFs, tarballs, logs, etc.) so the
/// agent can still read them from disk.
///
/// The downloaded files are left on disk until the session pool cleans them
/// up when the session is evicted. See `SessionPool::cleanup_idle`.
pub async fn download_non_media_attachments(
    session_key: &str,
    attachments: &[AttachmentSpec<'_>],
) -> Vec<String> {
    let mut lines = Vec::new();
    let dir = format!("/tmp/openab_attachments/{session_key}");

    for (i, att) in attachments.iter().enumerate() {
        if i >= NON_MEDIA_MAX_COUNT {
            lines.push(format!(
                "- (skipped {} more attachments, limit is {})",
                attachments.len() - i,
                NON_MEDIA_MAX_COUNT
            ));
            break;
        }
        if att.size > NON_MEDIA_MAX_SIZE {
            warn!(filename = att.filename, size = att.size, "attachment too large, skipping");
            lines.push(format!(
                "- {} (SKIPPED: {:.1} MB exceeds {} MB limit)",
                att.filename,
                att.size as f64 / 1_048_576.0,
                NON_MEDIA_MAX_SIZE / 1_048_576
            ));
            continue;
        }

        // Sanitize filename against path traversal / shell injection.
        let safe_name: String = att
            .filename
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let path = format!("{dir}/{safe_name}");

        match download_file_to_path(att.url, &dir, &path).await {
            Ok(()) => {
                let ct = att.content_type.unwrap_or("unknown");
                let size_mb = att.size as f64 / 1_048_576.0;
                info!(filename = %safe_name, content_type = ct, size_mb, "attachment downloaded");
                lines.push(format!("- {path} ({ct}, {size_mb:.1} MB)"));
            }
            Err(e) => {
                warn!(filename = att.filename, error = %e, "attachment download failed, using URL fallback");
                let ct = att.content_type.unwrap_or("unknown");
                let size_mb = att.size as f64 / 1_048_576.0;
                lines.push(format!(
                    "- URL: {} ({ct}, {size_mb:.1} MB) [download failed: {e}]",
                    att.url
                ));
            }
        }
    }

    lines
}

async fn download_file_to_path(url: &str, dir: &str, path: &str) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    let bytes = HTTP_CLIENT.get(url).send().await?.bytes().await?;
    std::fs::write(path, &bytes)?;
    Ok(())
}

// --- Outbound attachments ---

/// Maximum file size for outbound attachments (25 MB — Discord limit).
pub const OUTBOUND_MAX_SIZE: u64 = 25 * 1024 * 1024;

/// Directories from which outbound attachments are allowed. Agents produce
/// file paths in the `![alt](/path)` marker; only paths that canonicalize
/// to live under one of these prefixes will be uploaded.
const OUTBOUND_ALLOWED_PREFIXES: &[&str] = &["/tmp/", "/var/folders/"];

/// Canonicalized allowlist, resolved once at startup. On macOS `/tmp` is a
/// symlink to `/private/tmp`; canonicalizing means later `Path::starts_with`
/// checks compare canonical ↔ canonical. Entries that fail to canonicalize
/// (e.g. missing on this host) are dropped silently.
static OUTBOUND_ALLOWED_CANONICAL: LazyLock<Vec<PathBuf>> = LazyLock::new(|| {
    OUTBOUND_ALLOWED_PREFIXES
        .iter()
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .collect()
});

/// Regex for outbound attachment markers: `![alt](/path/to/file)`.
static OUTBOUND_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"!\[[^\]]*\]\((/[^\)]+)\)").unwrap()
});

/// Scan agent response for `![alt](/path)` markers. Returns (cleaned text,
/// list of canonicalized file paths to upload).
///
/// A path is included only if it:
/// 1. Canonicalizes successfully (resolves symlinks + `..`),
/// 2. The canonical path lives under an allowlisted prefix (defends against
///    symlink escape and path traversal),
/// 3. The file exists, is a regular file, and is ≤ 25 MB.
///
/// Markers that pass all checks are stripped from the cleaned text. Markers
/// that fail (blocked, too large, not a file, missing) are left in the text
/// so the user can see what the agent attempted.
pub fn extract_outbound_attachments(text: &str) -> (String, Vec<PathBuf>) {
    let mut attachments = Vec::new();
    let mut paths_to_strip = Vec::new();

    for cap in OUTBOUND_RE.captures_iter(text) {
        let full_match = cap.get(0).unwrap().as_str();
        let path_str = &cap[1];
        let path = PathBuf::from(path_str);

        // Canonicalize first — resolves symlinks AND `..` components.
        let canonical = match std::fs::canonicalize(&path) {
            Ok(p) => p,
            Err(e) => {
                debug!(path = %path_str, error = %e, "outbound attachment cannot be canonicalized");
                continue;
            }
        };

        let allowed = OUTBOUND_ALLOWED_CANONICAL
            .iter()
            .any(|prefix| canonical.starts_with(prefix));
        if !allowed {
            warn!(
                path = %path_str,
                canonical = %canonical.display(),
                "outbound attachment blocked: canonical path not in allowlist"
            );
            continue;
        }

        match std::fs::metadata(&canonical) {
            Ok(meta) if meta.is_file() && meta.len() <= OUTBOUND_MAX_SIZE => {
                info!(path = %canonical.display(), size = meta.len(), "outbound attachment found");
                attachments.push(canonical);
                paths_to_strip.push(full_match.to_string());
            }
            Ok(meta) if meta.len() > OUTBOUND_MAX_SIZE => {
                warn!(path = %canonical.display(), size = meta.len(), "outbound attachment too large (>25MB)");
            }
            Ok(_) => {
                warn!(path = %canonical.display(), "outbound attachment is not a regular file");
            }
            Err(e) => {
                debug!(path = %canonical.display(), error = %e, "outbound attachment metadata error");
            }
        }
    }

    let mut cleaned = text.to_string();
    for marker in &paths_to_strip {
        cleaned = cleaned.replace(marker, "");
    }
    // Collapse blank-line runs left behind by stripped markers.
    while cleaned.contains("\n\n\n") {
        cleaned = cleaned.replace("\n\n\n", "\n\n");
    }
    (cleaned.trim().to_string(), attachments)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_png(width: u32, height: u32) -> Vec<u8> {
        let img = image::RgbImage::new(width, height);
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        buf.into_inner()
    }

    #[test]
    fn large_image_resized_to_max_dimension() {
        let png = make_png(3000, 2000);
        let (compressed, mime) = resize_and_compress(&png).unwrap();

        assert_eq!(mime, "image/jpeg");
        let result = image::load_from_memory(&compressed).unwrap();
        assert!(result.width() <= IMAGE_MAX_DIMENSION_PX);
        assert!(result.height() <= IMAGE_MAX_DIMENSION_PX);
    }

    #[test]
    fn small_image_keeps_original_dimensions() {
        let png = make_png(800, 600);
        let (compressed, mime) = resize_and_compress(&png).unwrap();

        assert_eq!(mime, "image/jpeg");
        let result = image::load_from_memory(&compressed).unwrap();
        assert_eq!(result.width(), 800);
        assert_eq!(result.height(), 600);
    }

    #[test]
    fn landscape_image_respects_aspect_ratio() {
        let png = make_png(4000, 2000);
        let (compressed, _) = resize_and_compress(&png).unwrap();

        let result = image::load_from_memory(&compressed).unwrap();
        assert_eq!(result.width(), 1200);
        assert_eq!(result.height(), 600);
    }

    #[test]
    fn portrait_image_respects_aspect_ratio() {
        let png = make_png(2000, 4000);
        let (compressed, _) = resize_and_compress(&png).unwrap();

        let result = image::load_from_memory(&compressed).unwrap();
        assert_eq!(result.width(), 600);
        assert_eq!(result.height(), 1200);
    }

    #[test]
    fn compressed_output_is_smaller_than_original() {
        let png = make_png(3000, 2000);
        let (compressed, _) = resize_and_compress(&png).unwrap();

        assert!(compressed.len() < png.len(), "compressed {} should be < original {}", compressed.len(), png.len());
    }

    #[test]
    fn gif_passes_through_unchanged() {
        let gif: Vec<u8> = vec![
            0x47, 0x49, 0x46, 0x38, 0x39, 0x61,
            0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
            0x2C, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00,
            0x02, 0x02, 0x44, 0x01, 0x00,
            0x3B,
        ];
        let (output, mime) = resize_and_compress(&gif).unwrap();

        assert_eq!(mime, "image/gif");
        assert_eq!(output, gif);
    }

    #[test]
    fn invalid_data_returns_error() {
        let garbage = vec![0x00, 0x01, 0x02, 0x03];
        assert!(resize_and_compress(&garbage).is_err());
    }

    #[test]
    fn outbound_extracts_tmp_file() {
        let path = "/tmp/openab_test_outbound.png";
        std::fs::write(path, b"fake png data").unwrap();
        let text = "Here is a screenshot:\n![screenshot](/tmp/openab_test_outbound.png)\nDone.";
        let (cleaned, attachments) = extract_outbound_attachments(text);
        assert_eq!(attachments.len(), 1);
        let expected = std::fs::canonicalize(path).unwrap();
        assert_eq!(attachments[0], expected);
        assert!(!cleaned.contains("openab_test_outbound"));
        assert!(cleaned.contains("Here is a screenshot:"));
        assert!(cleaned.contains("Done."));
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn outbound_blocks_non_allowlisted_path() {
        let text = "![secret](/etc/passwd)";
        let (cleaned, attachments) = extract_outbound_attachments(text);
        assert!(attachments.is_empty());
        // Blocked markers stay in text (not stripped).
        assert!(cleaned.contains("/etc/passwd"));
    }

    #[test]
    fn outbound_blocks_symlink_escape() {
        // A symlink INSIDE /tmp pointing OUTSIDE the allowlist must be blocked.
        let link = "/tmp/openab_test_symlink_escape.png";
        let _ = std::fs::remove_file(link);
        std::os::unix::fs::symlink("/etc/hosts", link).unwrap();
        let text = format!("![escape]({link})");
        let (_, attachments) = extract_outbound_attachments(&text);
        assert!(
            attachments.is_empty(),
            "symlink escaping /tmp must be blocked (got {:?})",
            attachments
        );
        std::fs::remove_file(link).ok();
    }

    #[test]
    fn outbound_blocks_path_traversal() {
        let text = "![gotcha](/tmp/../etc/hosts)";
        let (_, attachments) = extract_outbound_attachments(text);
        assert!(attachments.is_empty(), "/tmp/../ must be blocked");
    }

    #[test]
    fn outbound_strips_multiple_markers() {
        let a = "/tmp/openab_test_mult_a.png";
        let b = "/tmp/openab_test_mult_b.png";
        std::fs::write(a, b"a").unwrap();
        std::fs::write(b, b"b").unwrap();
        let text = format!("one ![a]({a}) two ![b]({b}) three");
        let (cleaned, atts) = extract_outbound_attachments(&text);
        assert_eq!(atts.len(), 2);
        assert!(!cleaned.contains("openab_test_mult"));
        std::fs::remove_file(a).ok();
        std::fs::remove_file(b).ok();
    }
}
