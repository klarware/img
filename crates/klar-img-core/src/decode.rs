use std::path::{Path, PathBuf};

use crate::error::CoreError;
use crate::viewer::Rotation;

/// Supported image formats (starting with PNG and JPEG; extensible to all formats).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
}

impl ImageFormat {
    pub fn label(self) -> &'static str {
        match self {
            ImageFormat::Png => "PNG",
            ImageFormat::Jpeg => "JPEG",
        }
    }
}

/// Supported file extensions for gallery discovery and file pickers.
pub const SUPPORTED_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg"];

pub fn is_supported_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            SUPPORTED_EXTENSIONS
                .iter()
                .any(|s| ext.eq_ignore_ascii_case(s))
        })
}

/// Decoded RGBA8 image ready for any frontend.
#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub format: ImageFormat,
    pub byte_len: u64,
    pub path: Option<PathBuf>,
}

/// Strictly decode raw image bytes into RGBA8.
pub fn decode_bytes(bytes: &[u8], path: Option<PathBuf>) -> Result<DecodedImage, CoreError> {
    let guessed = image::guess_format(bytes).map_err(|_| CoreError::UnsupportedFormat)?;
    let format = match guessed {
        image::ImageFormat::Png => ImageFormat::Png,
        image::ImageFormat::Jpeg => ImageFormat::Jpeg,
        _ => return Err(CoreError::UnsupportedFormat),
    };

    let dyn_img = image::load_from_memory_with_format(bytes, guessed)?;
    let rgba_img = dyn_img.to_rgba8();
    let (width, height) = rgba_img.dimensions();

    Ok(DecodedImage {
        width,
        height,
        rgba: rgba_img.into_raw(),
        format,
        byte_len: bytes.len() as u64,
        path,
    })
}

/// Read and decode an image file from disk.
pub fn decode_file(path: impl AsRef<Path>) -> Result<DecodedImage, CoreError> {
    let path = path.as_ref();
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            crate::diag::error(&format!("open read failed '{}': {e}", path.display()));
            return Err(e.into());
        }
    };
    match decode_bytes(&bytes, Some(path.to_path_buf())) {
        Ok(img) => {
            crate::diag::info(&format!(
                "opened '{}' ({}x{}, {}, {} bytes)",
                path.display(),
                img.width,
                img.height,
                img.format.label(),
                img.byte_len
            ));
            Ok(img)
        }
        Err(e) => {
            crate::diag::error(&format!("decode failed '{}': {e}", path.display()));
            Err(e)
        }
    }
}

/// Apply lossless 90-degree rotation and horizontal/vertical flip to an RGBA8 buffer.
pub fn transform_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
    rotation: Rotation,
    flip_h: bool,
    flip_v: bool,
) -> (u32, u32, Vec<u8>) {
    if rotation == Rotation::Deg0 && !flip_h && !flip_v {
        return (width, height, rgba.to_vec());
    }

    let w = width as usize;
    let h = height as usize;
    let (out_w, out_h) = match rotation {
        Rotation::Deg0 | Rotation::Deg180 => (w, h),
        Rotation::Deg90 | Rotation::Deg270 => (h, w),
    };

    let mut out = vec![0u8; out_w * out_h * 4];
    for sy in 0..h {
        for sx in 0..w {
            let (mut dx, mut dy) = match rotation {
                Rotation::Deg0 => (sx, sy),
                Rotation::Deg90 => (h - 1 - sy, sx),
                Rotation::Deg180 => (w - 1 - sx, h - 1 - sy),
                Rotation::Deg270 => (sy, w - 1 - sx),
            };
            if flip_h {
                dx = out_w - 1 - dx;
            }
            if flip_v {
                dy = out_h - 1 - dy;
            }
            let src = (sy * w + sx) * 4;
            let dst = (dy * out_w + dx) * 4;
            out[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
        }
    }

    (out_w as u32, out_h as u32, out)
}
