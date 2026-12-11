use std::path::Path;

use image::imageops::FilterType;

/// Images are diffed visually, so they get a far larger auto-load limit than text.
pub const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;

/// Larger images are downscaled before upload: keeps GPU memory bounded and stays
/// within the 2048 px texture limit some GPUs still have.
const MAX_PREVIEW_DIMENSION: u32 = 2048;

/// Caps decoder allocations so a small file declaring huge dimensions cannot
/// exhaust memory on a worker thread.
const MAX_DECODE_ALLOC_BYTES: u64 = 256 * 1024 * 1024;

const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico"];
const MARKDOWN_EXTENSIONS: &[&str] = &["md", "markdown", "mdown", "mkd"];

fn has_extension(path: &str, known: &[&str]) -> bool {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| known.iter().any(|k| ext.eq_ignore_ascii_case(k)))
}

/// Markdown files get a rendered preview next to the diff and the editor.
pub fn is_markdown_path(path: &str) -> bool {
    has_extension(path, MARKDOWN_EXTENSIONS)
}

pub fn is_image_path(path: &str) -> bool {
    has_extension(path, IMAGE_EXTENSIONS)
}

#[derive(Debug)]
pub struct DecodedImage {
    pub width: usize,
    pub height: usize,
    pub original_width: u32,
    pub original_height: u32,
    pub byte_len: usize,
    pub rgba: Vec<u8>,
}

#[derive(Debug)]
pub enum ImageSide {
    /// The file does not exist on this side (added or deleted).
    Absent,
    Decoded(DecodedImage),
    Failed(String),
}

#[derive(Debug)]
pub struct ImagePreview {
    pub before: ImageSide,
    pub after: ImageSide,
}

pub fn decode_preview(before: &[u8], after: &[u8]) -> ImagePreview {
    ImagePreview {
        before: decode_side(before),
        after: decode_side(after),
    }
}

fn decode_side(bytes: &[u8]) -> ImageSide {
    if bytes.is_empty() {
        return ImageSide::Absent;
    }
    let img = match decode_with_limits(bytes) {
        Ok(img) => img,
        Err(image::ImageError::Limits(_)) => {
            return ImageSide::Failed("Image is too large to preview".to_owned());
        }
        Err(err) => return ImageSide::Failed(format!("Cannot decode image: {err}")),
    };
    let (original_width, original_height) = (img.width(), img.height());
    let img = if original_width > MAX_PREVIEW_DIMENSION || original_height > MAX_PREVIEW_DIMENSION {
        img.resize(
            MAX_PREVIEW_DIMENSION,
            MAX_PREVIEW_DIMENSION,
            FilterType::Triangle,
        )
    } else {
        img
    };
    let rgba = img.into_rgba8();
    ImageSide::Decoded(DecodedImage {
        width: rgba.width() as usize,
        height: rgba.height() as usize,
        original_width,
        original_height,
        byte_len: bytes.len(),
        rgba: rgba.into_raw(),
    })
}

fn decode_with_limits(bytes: &[u8]) -> image::ImageResult<image::DynamicImage> {
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    reader.limits(limits);
    reader.decode()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_markdown_by_extension() {
        assert!(is_markdown_path("README.md"));
        assert!(is_markdown_path("docs/Guide.MARKDOWN"));
        assert!(!is_markdown_path("notes.txt"));
        assert!(!is_markdown_path("md"));
        assert!(!is_image_path("README.md"));
    }

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(width, height, image::Rgba([255, 0, 0, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn recognizes_image_extensions_case_insensitively() {
        assert!(is_image_path("assets/Logo.PNG"));
        assert!(is_image_path("a/b.jpeg"));
        assert!(!is_image_path("icon.svg"));
        assert!(!is_image_path("Makefile"));
    }

    #[test]
    fn added_image_has_no_before_side() {
        let preview = decode_preview(&[], &png_bytes(3, 2));
        assert!(matches!(preview.before, ImageSide::Absent));
        let ImageSide::Decoded(after) = preview.after else {
            panic!("expected decoded image");
        };
        assert_eq!((after.width, after.height), (3, 2));
        assert_eq!(after.rgba.len(), 3 * 2 * 4);
    }

    #[test]
    fn oversized_image_is_downscaled_keeping_original_dimensions() {
        let preview = decode_preview(&png_bytes(MAX_PREVIEW_DIMENSION * 2, 10), &[]);
        let ImageSide::Decoded(before) = preview.before else {
            panic!("expected decoded image");
        };
        assert_eq!(before.width, MAX_PREVIEW_DIMENSION as usize);
        assert_eq!(before.original_width, MAX_PREVIEW_DIMENSION * 2);
    }

    #[test]
    fn corrupt_image_reports_failure() {
        assert!(matches!(decode_side(b"not an image"), ImageSide::Failed(_)));
    }
}
