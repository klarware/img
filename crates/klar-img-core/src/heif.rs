use std::path::{Path, PathBuf};

use crate::decode::{DecodedImage, ImageFormat};
use crate::error::CoreError;

const HEIF_BRANDS: &[[u8; 4]] = &[
    *b"heic", *b"heix", *b"hevc", *b"hevx", *b"heim", *b"heis", *b"hevm", *b"hevs", *b"mif1",
    *b"msf1",
];

/// Detect HEIC/HEIF by ISO BMFF `ftyp` major brand or file extension.
pub fn looks_like_heif(bytes: &[u8], path: Option<&Path>) -> bool {
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand: [u8; 4] = [bytes[8], bytes[9], bytes[10], bytes[11]];
        if HEIF_BRANDS.contains(&brand) {
            return true;
        }
    }
    path.and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("heic") || ext.eq_ignore_ascii_case("heif"))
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
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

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

        let stride = width
            .checked_mul(4)
            .ok_or_else(|| CoreError::Heif("image width overflow".to_owned()))?;
        let total = (stride as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| CoreError::Heif("image size overflow".to_owned()))?;
        let mut rgba = vec![0u8; total];

        converter
            .CopyPixels(std::ptr::null(), stride, &mut rgba)
            .map_err(|e| CoreError::Heif(format!("WIC CopyPixels failed: {e}")))?;

        Ok(DecodedImage {
            width,
            height,
            rgba,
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

    let ok = if cfg!(target_os = "macos") {
        Command::new("sips")
            .args(["-s", "format", "png"])
            .arg(&in_path)
            .arg("--out")
            .arg(&out_path)
            .output()
            .is_ok_and(|o| o.status.success())
    } else {
        Command::new("heif-convert")
            .arg("-q")
            .arg("100")
            .arg(&in_path)
            .arg(&out_path)
            .output()
            .is_ok_and(|o| o.status.success())
    };

    if !ok || !out_path.is_file() {
        return Err(CoreError::Heif(if cfg!(target_os = "macos") {
            "macOS sips failed to decode HEIF/HEIC image".to_owned()
        } else {
            "HEIF/HEIC decoding on Linux requires 'heif-convert' (sudo apt install libheif-examples)"
                .to_owned()
        }));
    }

    let png_bytes = std::fs::read(&out_path)?;
    let dyn_img = image::load_from_memory_with_format(&png_bytes, image::ImageFormat::Png)?;
    let rgba_img = dyn_img.to_rgba8();
    let (width, height) = rgba_img.dimensions();

    Ok(DecodedImage {
        width,
        height,
        rgba: rgba_img.into_raw(),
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
