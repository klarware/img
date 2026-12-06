use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::ImageDecoder;

use crate::error::CoreError;
use crate::viewer::Rotation;

/// Supported image formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    WebP,
    Bmp,
    Ico,
    Tiff,
    Tga,
    Pnm,
    Qoi,
    Hdr,
    OpenExr,
    Farbfeld,
    Svg,
    Heif,
}

impl ImageFormat {
    pub fn label(self) -> &'static str {
        match self {
            ImageFormat::Png => "PNG",
            ImageFormat::Jpeg => "JPEG",
            ImageFormat::Gif => "GIF",
            ImageFormat::WebP => "WebP",
            ImageFormat::Bmp => "BMP",
            ImageFormat::Ico => "ICO",
            ImageFormat::Tiff => "TIFF",
            ImageFormat::Tga => "TGA",
            ImageFormat::Pnm => "PNM",
            ImageFormat::Qoi => "QOI",
            ImageFormat::Hdr => "HDR",
            ImageFormat::OpenExr => "EXR",
            ImageFormat::Farbfeld => "Farbfeld",
            ImageFormat::Svg => "SVG",
            ImageFormat::Heif => "HEIF",
        }
    }
}

/// Supported file extensions for gallery discovery and file pickers.
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "tga", "pbm", "pgm", "ppm",
    "pam", "pnm", "qoi", "hdr", "exr", "ff", "svg", "heic", "heif",
];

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
    pub has_transparency: bool,
    pub format: ImageFormat,
    pub byte_len: u64,
    pub path: Option<PathBuf>,
}

pub fn rgba_has_transparency(rgba: &[u8]) -> bool {
    rgba.as_chunks::<4>().0.iter().any(|px| px[3] < 255)
}

fn looks_like_svg_content(bytes: &[u8]) -> bool {
    let prefix = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]);
    let trimmed = prefix.trim_start_matches('\u{feff}').trim_start();
    trimmed.starts_with("<svg") || (trimmed.starts_with("<?xml") && prefix.contains("<svg"))
}

fn has_svg_extension(path: Option<&Path>) -> bool {
    path.and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
}

fn decode_svg(bytes: &[u8], path: Option<PathBuf>) -> Result<DecodedImage, CoreError> {
    let mut opt = resvg::usvg::Options::default();
    opt.fontdb_mut().load_system_fonts();
    let tree =
        resvg::usvg::Tree::from_data(bytes, &opt).map_err(|e| CoreError::Svg(e.to_string()))?;
    let raw_size = tree.size();
    let max_dim = 4096.0_f32;
    let scale = if raw_size.width() > max_dim || raw_size.height() > max_dim {
        (max_dim / raw_size.width()).min(max_dim / raw_size.height())
    } else {
        1.0
    };
    let width = (raw_size.width() * scale).round().max(1.0) as u32;
    let height = (raw_size.height() * scale).round().max(1.0) as u32;

    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| CoreError::Svg("invalid SVG dimensions".to_owned()))?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );

    // Un-premultiply RGBA for straight-alpha rendering
    let mut rgba = pixmap.take();
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a > 0 && a < 255 {
            let af = a as f32 / 255.0;
            px[0] = ((px[0] as f32 / af).round().min(255.0)) as u8;
            px[1] = ((px[1] as f32 / af).round().min(255.0)) as u8;
            px[2] = ((px[2] as f32 / af).round().min(255.0)) as u8;
        }
    }

    let has_transparency = rgba_has_transparency(&rgba);

    Ok(DecodedImage {
        width,
        height,
        rgba,
        has_transparency,
        format: ImageFormat::Svg,
        byte_len: bytes.len() as u64,
        path,
    })
}

fn map_image_format(fmt: image::ImageFormat) -> Option<ImageFormat> {
    match fmt {
        image::ImageFormat::Png => Some(ImageFormat::Png),
        image::ImageFormat::Jpeg => Some(ImageFormat::Jpeg),
        image::ImageFormat::Gif => Some(ImageFormat::Gif),
        image::ImageFormat::WebP => Some(ImageFormat::WebP),
        image::ImageFormat::Bmp => Some(ImageFormat::Bmp),
        image::ImageFormat::Ico => Some(ImageFormat::Ico),
        image::ImageFormat::Tiff => Some(ImageFormat::Tiff),
        image::ImageFormat::Tga => Some(ImageFormat::Tga),
        image::ImageFormat::Pnm => Some(ImageFormat::Pnm),
        image::ImageFormat::Qoi => Some(ImageFormat::Qoi),
        image::ImageFormat::Hdr => Some(ImageFormat::Hdr),
        image::ImageFormat::OpenExr => Some(ImageFormat::OpenExr),
        image::ImageFormat::Farbfeld => Some(ImageFormat::Farbfeld),
        _ => None,
    }
}

/// Strictly decode raw image bytes into RGBA8, applying EXIF orientation automatically.
pub fn decode_bytes(bytes: &[u8], path: Option<PathBuf>) -> Result<DecodedImage, CoreError> {
    // 1. Content-based sniffing first so misnamed files still decode accurately
    if looks_like_svg_content(bytes) {
        return decode_svg(bytes, path);
    }
    if crate::heif::looks_like_heif_content(bytes) {
        return crate::heif::decode_heif(bytes, path);
    }

    let guessed = image::guess_format(bytes).ok().or_else(|| {
        path.as_deref()
            .and_then(|p| image::ImageFormat::from_path(p).ok())
    });

    if let Some(img_fmt) = guessed
        && let Some(format) = map_image_format(img_fmt)
    {
        let mut decoder =
            image::ImageReader::with_format(Cursor::new(bytes), img_fmt).into_decoder()?;
        let orientation = decoder
            .orientation()
            .unwrap_or(image::metadata::Orientation::NoTransforms);
        let mut dyn_img = image::DynamicImage::from_decoder(decoder)?;
        dyn_img.apply_orientation(orientation);
        let rgba_img = dyn_img.to_rgba8();
        let (width, height) = rgba_img.dimensions();
        let rgba = rgba_img.into_raw();
        let has_transparency = rgba_has_transparency(&rgba);

        return Ok(DecodedImage {
            width,
            height,
            rgba,
            has_transparency,
            format,
            byte_len: bytes.len() as u64,
            path,
        });
    }

    // 2. Extension-based fallbacks for SVG/HEIF when magic bytes didn't match
    if has_svg_extension(path.as_deref()) {
        return decode_svg(bytes, path);
    }
    if crate::heif::looks_like_heif(bytes, path.as_deref()) {
        return crate::heif::decode_heif(bytes, path);
    }

    Err(CoreError::UnsupportedFormat)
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
    let w = width as usize;
    let h = height as usize;
    let expected = w.saturating_mul(h).saturating_mul(4);
    if rgba.len() != expected || (rotation == Rotation::Deg0 && !flip_h && !flip_v) {
        return (width, height, rgba.to_vec());
    }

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
