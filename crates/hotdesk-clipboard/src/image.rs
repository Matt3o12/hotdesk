//! Recognises images by their content, because a name says little.

use serde::{Deserialize, Serialize};

/// The formats that agents understand
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Png,
    Jpeg,
    Gif,
    Webp,
}

/// Enough to recognise every format here
pub const START: usize = 16;

impl Kind {
    pub fn of(image: &[u8]) -> Option<Self> {
        if image.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if image.starts_with(b"\xff\xd8\xff") {
            Some(Self::Jpeg)
        } else if image.starts_with(b"GIF87a") || image.starts_with(b"GIF89a") {
            Some(Self::Gif)
        } else if image.starts_with(b"RIFF") && image.get(8..12) == Some(b"WEBP") {
            Some(Self::Webp)
        } else {
            None
        }
    }

    /// The part of its MIME type after `image/`
    pub fn name(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Gif => "gif",
            Self::Webp => "webp",
        }
    }
}

/// Whether a file is an image in another format: TIFF, HEIC or AVIF. macOS would also turn a PDF into an image, which
/// is not what the user wants.
pub fn is_convertible(start: &[u8]) -> bool {
    const BRANDS: [&[u8]; 8] = [
        b"heic", b"heix", b"heim", b"heis", b"mif1", b"msf1", b"avif", b"avis",
    ];
    let is_heif = start.get(4..8) == Some(b"ftyp")
        && start
            .get(8..12)
            .is_some_and(|brand| BRANDS.contains(&brand));
    is_heif || start.starts_with(b"II*\0") || start.starts_with(b"MM\0*")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(Kind::of(b"RIFF\x01\x02\x03\x04WEBPVP8 "), Some(Kind::Webp));
        assert_eq!(Kind::of(b"GIF89a"), Some(Kind::Gif));
        for other in [
            &b"RIFF\x01\x02\x03\x04WAVEfmt "[..],
            b"%PDF-1.4",
            b"<svg",
            b"",
            b"\x89PNG",
        ] {
            assert_eq!(Kind::of(other), None);
            assert!(!is_convertible(other));
        }
        assert!(is_convertible(b"\0\0\0\x18ftypheic\0\0\0\0"));
        // A film has the same structure.
        assert!(!is_convertible(b"\0\0\0\x18ftypmp42\0\0\0\0"));
    }
}
