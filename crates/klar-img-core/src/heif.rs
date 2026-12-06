use std::path::{Path, PathBuf};

use crate::decode::{DecodedImage, ImageFormat, rgba_has_transparency};
use crate::error::CoreError;

const HEIF_BRANDS: &[[u8; 4]] = &[
    *b"heic", *b"heix", *b"hevc", *b"hevx", *b"heim", *b"heis", *b"hevm", *b"hevs", *b"mif1",
    *b"msf1",
];

#[cfg(target_os = "windows")]
const MAX_HEIF_ALLOC_BYTES: usize = 512 * 1024 * 1024; // 512 MiB cap

/// Detect HEIC/HEIF strictly from ISO BMFF `ftyp` magic bytes.
pub fn looks_like_heif_content(bytes: &[u8]) -> bool {
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand: [u8; 4] = [bytes[8], bytes[9], bytes[10], bytes[11]];
        return HEIF_BRANDS.contains(&brand);
    }
    false
}

/// Detect HEIC/HEIF by ISO BMFF `ftyp` major brand or file extension.
pub fn looks_like_heif(bytes: &[u8], path: Option<&Path>) -> bool {
    if looks_like_heif_content(bytes) {
        return true;
    }
    path.and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("heic") || ext.eq_ignore_ascii_case("heif"))
}

#[cfg(target_os = "windows")]
struct ComGuard(bool);

#[cfg(target_os = "windows")]
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Only uninitializes COM if CoInitializeEx returned S_OK or S_FALSE.
            unsafe {
                windows::Win32::System::Com::CoUninitialize();
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub fn decode_heif(bytes: &[u8], path: Option<PathBuf>) -> Result<DecodedImage, CoreError> {
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory,
        WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };

    // SAFETY: Standard Win32 COM + WIC decoding calls on validated memory slice.
    // Use STA (COINIT_APARTMENTTHREADED) so winit's OleInitialize on the main thread succeeds.
    // `_com_guard` is declared first so all COM interfaces drop before `CoUninitialize`.
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _com_guard = ComGuard(hr.is_ok());

        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| CoreError::Heif(format!("WIC factory init failed: {e}")))?;

        let stream = factory
            .CreateStream()
            .map_err(|e| CoreError::Heif(format!("WIC stream creation failed: {e}")))?;
        stream
            .InitializeFromMemory(bytes)
            .map_err(|e| CoreError::Heif(format!("WIC stream init failed: {e}")))?;

        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .map_err(|e| {
                CoreError::Heif(format!(
                    "Windows HEIF codec unavailable (install 'HEIF Image Extensions' from Microsoft Store): {e}"
                ))
            })?;

        let frame = decoder
            .GetFrame(0)
            .map_err(|e| CoreError::Heif(format!("WIC GetFrame failed: {e}")))?;

        let converter = factory
            .CreateFormatConverter()
            .map_err(|e| CoreError::Heif(format!("WIC converter failed: {e}")))?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppRGBA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(|e| CoreError::Heif(format!("WIC format conversion failed: {e}")))?;

        let mut width = 0u32;
        let mut height = 0u32;
        converter
            .GetSize(&mut width, &mut height)
            .map_err(|e| CoreError::Heif(format!("WIC GetSize failed: {e}")))?;

        if width == 0 || height == 0 {
            return Err(CoreError::Heif("image has zero dimensions".to_owned()));
        }
        let stride = width
            .checked_mul(4)
            .ok_or_else(|| CoreError::Heif("image width overflow".to_owned()))?;
        let total = (stride as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| CoreError::Heif("image size overflow".to_owned()))?;
        if total > MAX_HEIF_ALLOC_BYTES || u32::try_from(total).is_err() {
            return Err(CoreError::Heif(format!(
                "image dimensions {width}x{height} exceed 512 MiB safety limit"
            )));
        }

        let mut rgba = vec![0u8; total];
        converter
            .CopyPixels(std::ptr::null(), stride, &mut rgba)
            .map_err(|e| CoreError::Heif(format!("WIC CopyPixels failed: {e}")))?;

        let has_transparency = rgba_has_transparency(&rgba);
        Ok(DecodedImage {
            width,
            height,
            rgba,
            has_transparency,
            format: ImageFormat::Heif,
            byte_len: bytes.len() as u64,
            path,
        })
    }
}

#[cfg(not(target_os = "windows"))]
pub fn decode_heif(bytes: &[u8], path: Option<PathBuf>) -> Result<DecodedImage, CoreError> {
    use std::process::Command;

    let tmp_dir = tempfile::tempdir()?;
    let in_path = tmp_dir.path().join("input.heic");
    let out_path = tmp_dir.path().join("output.png");
    std::fs::write(&in_path, bytes)?;

    let output = if cfg!(target_os = "macos") {
        Command::new("sips")
            .args(["-s", "format", "png"])
            .arg(&in_path)
            .arg("--out")
            .arg(&out_path)
            .output()
    } else {
        Command::new("heif-convert")
            .arg("-q")
            .arg("100")
            .arg(&in_path)
            .arg(&out_path)
            .output()
    };

    let output = match output {
        Ok(o) => o,
        Err(_) => {
            return Err(CoreError::Heif(if cfg!(target_os = "macos") {
                "macOS sips not available to decode HEIF/HEIC".to_owned()
            } else {
                "HEIF/HEIC decoding on Linux requires 'heif-convert' (sudo apt install libheif-examples)"
                    .to_owned()
            }));
        }
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(CoreError::Heif(format!(
            "HEIF decoder failed: {}",
            stderr.trim()
        )));
    }

    // Multi-image HEIC files (e.g. iPhone Live Photos) write `output-1.png` instead of `output.png`
    let resolved_out = if out_path.is_file() {
        out_path
    } else {
        let numbered = tmp_dir.path().join("output-1.png");
        if numbered.is_file() {
            numbered
        } else {
            return Err(CoreError::Heif(
                "HEIF decoder produced no output PNG".to_owned(),
            ));
        }
    };

    let png_bytes = std::fs::read(&resolved_out)?;
    let dyn_img = image::load_from_memory_with_format(&png_bytes, image::ImageFormat::Png)?;
    let may_have_alpha = dyn_img.color().has_alpha();
    let rgba_img = dyn_img.into_rgba8();
    let (width, height) = rgba_img.dimensions();
    let rgba = rgba_img.into_raw();
    let has_transparency = may_have_alpha && rgba_has_transparency(&rgba);

    Ok(DecodedImage {
        width,
        height,
        rgba,
        has_transparency,
        format: ImageFormat::Heif,
        byte_len: bytes.len() as u64,
        path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_heif_by_ftyp_brand_and_extension() {
        let heic_header = b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00";
        assert!(looks_like_heif(heic_header, None));

        let mif1_header = b"\x00\x00\x00\x18ftypmif1\x00\x00\x00\x00";
        assert!(looks_like_heif(mif1_header, None));

        assert!(looks_like_heif(b"tiny", Some(Path::new("IMG_001.HEIC"))));
        assert!(!looks_like_heif(
            b"\x89PNG\r\n\x1a\n",
            Some(Path::new("a.png"))
        ));
    }
}
