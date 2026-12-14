use std::time::SystemTime;

use uuid::Uuid;

/// The largest icon accepted, like fyde-server's.
pub const MAX_ICON_SIZE: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    pub id: Uuid,
    pub content: Vec<u8>,
    /// Hex-encoded SHA-256 of `content`.
    pub checksum: String,
    pub created_at: SystemTime,
}

/// The MIME type of `content` read from its magic bytes: PNG, JPEG or WebP
/// only, never guessed from anything a client says.
pub fn image_type(content: &[u8]) -> Option<&'static str> {
    if content.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if content.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if content.len() >= 12 && &content[..4] == b"RIFF" && &content[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// The 8-byte PNG signature followed by filler: enough for [`image_type`].
#[cfg(test)]
pub(crate) fn fake_png(filler: &[u8]) -> Vec<u8> {
    let mut content = b"\x89PNG\r\n\x1a\n".to_vec();
    content.extend_from_slice(filler);
    content
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_png_jpeg_and_webp_only() {
        assert_eq!(image_type(&fake_png(b"x")), Some("image/png"));
        assert_eq!(image_type(b"\xff\xd8\xff\xe0rest"), Some("image/jpeg"));
        assert_eq!(image_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(image_type(b"<svg xmlns=..."), None);
        assert_eq!(image_type(b"GIF89a"), None);
        assert_eq!(image_type(b""), None);
    }
}
