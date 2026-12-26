//! The clipboard of macOS, which is called a pasteboard there.

use std::path::PathBuf;

use hotdesk_clipboard::{Clipboard, NoImage};
use objc2::rc::Retained;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSPasteboard};
use objc2_foundation::{NSData, NSDictionary, NSString, NSURL};

const FILE: &str = "public.file-url";

/// The first one that is there counts. TIFF comes last, because macOS offers it for every image.
const IMAGES: [&str; 7] = [
    "public.png",
    "public.jpeg",
    "com.compuserve.gif",
    "org.webmproject.webp",
    "public.heic",
    "public.avif",
    "public.tiff",
];

pub struct Pasteboard(Retained<NSPasteboard>);

impl Pasteboard {
    /// Without a name, this is the user's clipboard.
    pub fn new(name: Option<&str>) -> Self {
        Self(match name {
            Some(name) => NSPasteboard::pasteboardWithName(&NSString::from_str(name)),
            None => NSPasteboard::generalPasteboard(),
        })
    }
}

impl Pasteboard {
    /// Whether there may be an image or a file. This only looks at the names of the types.
    pub fn has_something(&self) -> bool {
        let types = self.0.types();
        let mut types = types.iter().flat_map(|types| types.iter());
        types.any(|kind| {
            let kind = kind.to_string();
            kind == FILE || IMAGES.contains(&kind.as_str())
        })
    }
}

impl Clipboard for Pasteboard {
    fn files(&self) -> Vec<PathBuf> {
        let items = self.0.pasteboardItems();
        let urls = items
            .iter()
            .flat_map(|items| items.iter())
            .filter_map(|item| {
                let url = item.stringForType(&NSString::from_str(FILE))?;
                // It can also contain an ID instead of a path.
                let path = NSURL::URLWithString(&url)?.filePathURL()?.path()?;
                Some(PathBuf::from(path.to_string()))
            });
        urls.collect()
    }

    fn image(&self) -> Option<Vec<u8>> {
        IMAGES.iter().find_map(|kind| {
            let data = self.0.dataForType(&NSString::from_str(kind))?;
            Some(data.to_vec())
        })
    }

    fn to_png(&self, image: &[u8]) -> Result<Vec<u8>, NoImage> {
        to_png(image)
    }
}

/// More than any camera has. A small file can claim to have far more, and would need all of the memory.
const MAX_PIXELS: usize = 100_000_000;
/// Four channels with 16 bits
const MAX_BITS: usize = 64;

#[allow(
    unsafe_code,
    reason = "the types of the properties are not checked, and there are none"
)]
fn to_png(image: &[u8]) -> Result<Vec<u8>, NoImage> {
    // This only looks at the beginning. The pixels are decoded for the PNG.
    let image = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(image))
        .ok_or(NoImage::Unreadable)?;
    let size = |number: isize| usize::try_from(number).unwrap_or(0);
    let pixels = size(image.pixelsWide()).checked_mul(size(image.pixelsHigh()));
    if pixels.is_none_or(|pixels| pixels > MAX_PIXELS) || size(image.bitsPerPixel()) > MAX_BITS {
        return Err(NoImage::TooLarge);
    }
    // SAFETY: An empty dictionary has no values of a wrong type.
    let png = unsafe {
        image.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    };
    Ok(png.ok_or(NoImage::Unreadable)?.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey TIFF with 16 bytes for its pixels. They are not compressed (1) or claim to be (8).
    fn tiff(width: u32, height: u32, compression: u32) -> Vec<u8> {
        let entries = [
            (256, width),
            (257, height),
            (258, 8),
            (259, compression),
            (262, 1),
            (273, 8),
            (277, 1),
            (278, height),
            (279, 16),
        ];
        let mut image = b"II*\0".to_vec();
        image.extend(24_u32.to_le_bytes());
        image.extend([128; 16]);
        image.extend(9_u16.to_le_bytes());
        for (tag, value) in entries {
            image.extend(u16::to_le_bytes(tag));
            image.extend(4_u16.to_le_bytes());
            image.extend(1_u32.to_le_bytes());
            image.extend(value.to_le_bytes());
        }
        image.extend([0; 4]);
        image
    }

    #[test]
    fn a_small_file_can_be_a_huge_image() {
        assert!(to_png(&tiff(4, 4, 1)).unwrap().starts_with(b"\x89PNG"));
        assert_eq!(to_png(&tiff(40_000, 40_000, 8)), Err(NoImage::TooLarge));
        assert_eq!(to_png(b"text"), Err(NoImage::Unreadable));
    }
}
