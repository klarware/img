use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use image::ImageDecoder;

use crate::error::CoreError;
use crate::viewer::Rotation;

const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB cap against OOM / special files

fn shared_svg_fontdb() -> Arc<resvg::usvg::fontdb::Database> {
    static FONTDB: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    Arc::clone(FONTDB.get_or_init(|| {
        let mut db = resvg::usvg::fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    }))
}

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
    let opt = resvg::usvg::Options {
        fontdb: shared_svg_fontdb(),
        ..resvg::usvg::Options::default()
    };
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
        let may_have_alpha = dyn_img.color().has_alpha();
        let rgba_img = dyn_img.into_rgba8();
        let (width, height) = rgba_img.dimensions();
        let rgba = rgba_img.into_raw();
        let has_transparency = may_have_alpha && rgba_has_transparency(&rgba);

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

/// Read and decode an image file from disk, rejecting non-regular files and files > 512 MiB.
pub fn decode_file(path: impl AsRef<Path>) -> Result<DecodedImage, CoreError> {
    let path = path.as_ref();
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            crate::diag::error(&format!("open metadata failed '{}': {e}", path.display()));
            return Err(e.into());
        }
    };
    if !meta.is_file() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        )));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "file exceeds {} MiB safety limit",
                MAX_FILE_BYTES / (1024 * 1024)
            ),
        )));
    }
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => {
            crate::diag::error(&format!("open read failed '{}': {e}", path.display()));
            return Err(e.into());
        }
    };
    let mut bytes = Vec::with_capacity(meta.len().min(64 * 1024 * 1024) as usize);
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "file exceeds {} MiB safety limit",
                MAX_FILE_BYTES / (1024 * 1024)
            ),
        )));
    }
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
/// Uses hoisted dihedral cases and 32x32 tiled blocks for 90°/270° transposes.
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
    let src_px = rgba.as_chunks::<4>().0;
    let dst_px = out.as_chunks_mut::<4>().0;

    match (rotation, flip_h, flip_v) {
        (Rotation::Deg0, true, false) | (Rotation::Deg180, false, true) => {
            for y in 0..h {
                let srow = &src_px[y * w..(y + 1) * w];
                let drow = &mut dst_px[y * w..(y + 1) * w];
                for x in 0..w {
                    drow[w - 1 - x] = srow[x];
                }
            }
        }
        (Rotation::Deg0, false, true) | (Rotation::Deg180, true, false) => {
            for y in 0..h {
                let srow = &src_px[y * w..(y + 1) * w];
                let drow = &mut dst_px[(h - 1 - y) * w..(h - y) * w];
                drow.copy_from_slice(srow);
            }
        }
        (Rotation::Deg180, false, false) | (Rotation::Deg0, true, true) => {
            let total = w * h;
            for i in 0..total {
                dst_px[total - 1 - i] = src_px[i];
            }
        }
        // Tiled 32x32 transpose variants for 90° and 270°
        (Rotation::Deg90, fh, fv) => {
            const TILE: usize = 32;
            for by in (0..h).step_by(TILE) {
                let y_end = (by + TILE).min(h);
                for bx in (0..w).step_by(TILE) {
                    let x_end = (bx + TILE).min(w);
                    for sy in by..y_end {
                        let dx = if fh { sy } else { h - 1 - sy };
                        for sx in bx..x_end {
                            let dy = if fv { w - 1 - sx } else { sx };
                            dst_px[dy * out_w + dx] = src_px[sy * w + sx];
                        }
                    }
                }
            }
        }
        (Rotation::Deg270, fh, fv) => {
            const TILE: usize = 32;
            for by in (0..h).step_by(TILE) {
                let y_end = (by + TILE).min(h);
                for bx in (0..w).step_by(TILE) {
                    let x_end = (bx + TILE).min(w);
                    for sy in by..y_end {
                        let dx = if fh { h - 1 - sy } else { sy };
                        for sx in bx..x_end {
                            let dy = if fv { sx } else { w - 1 - sx };
                            dst_px[dy * out_w + dx] = src_px[sy * w + sx];
                        }
                    }
                }
            }
        }
        (Rotation::Deg0, false, false) | (Rotation::Deg180, true, true) => {
            dst_px.copy_from_slice(src_px);
        }
    }

    (out_w as u32, out_h as u32, out)
}
