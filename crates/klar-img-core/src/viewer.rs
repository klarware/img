use std::path::{Path, PathBuf};

use crate::decode::{DecodedImage, decode_file, is_supported_extension, transform_rgba};
use crate::error::CoreError;

const MIN_ZOOM: f32 = 0.01;
const MIN_FIT_ZOOM: f32 = 0.001;
const MAX_ZOOM: f32 = 32.0;
const ZOOM_STEP: f32 = 1.25;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rotation {
    #[default]
    Deg0,
    Deg90,
    Deg180,
    Deg270,
}

impl Rotation {
    pub fn cw(self) -> Self {
        match self {
            Rotation::Deg0 => Rotation::Deg90,
            Rotation::Deg90 => Rotation::Deg180,
            Rotation::Deg180 => Rotation::Deg270,
            Rotation::Deg270 => Rotation::Deg0,
        }
    }

    pub fn ccw(self) -> Self {
        match self {
            Rotation::Deg0 => Rotation::Deg270,
            Rotation::Deg90 => Rotation::Deg0,
            Rotation::Deg180 => Rotation::Deg90,
            Rotation::Deg270 => Rotation::Deg180,
        }
    }

    pub fn degrees(self) -> u16 {
        match self {
            Rotation::Deg0 => 0,
            Rotation::Deg90 => 90,
            Rotation::Deg180 => 180,
            Rotation::Deg270 => 270,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FitMode {
    #[default]
    FitToWindow,
    ActualSize,
    Custom,
}

/// Frontend-agnostic commands driving `Viewer`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    ZoomIn,
    ZoomOut,
    ZoomBy { factor: f32, current_zoom: f32 },
    ActualSize,
    FitToWindow,
    Pan { dx: f32, dy: f32 },
    RotateCw,
    RotateCcw,
    FlipHorizontal,
    FlipVertical,
    ResetView,
    NextImage,
    PrevImage,
    FirstImage,
    LastImage,
}

/// Core image viewer state, completely decoupled from any GUI framework.
#[derive(Debug, Clone, Default)]
pub struct Viewer {
    current: Option<DecodedImage>,
    gallery: Vec<PathBuf>,
    gallery_index: Option<usize>,
    rotation: Rotation,
    flip_h: bool,
    flip_v: bool,
    fit_mode: FitMode,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    transform_version: u64,
}

impl Viewer {
    pub fn new() -> Self {
        Self {
            zoom: 1.0,
            ..Self::default()
        }
    }

    /// Construct a viewer directly from an already-decoded image (useful for tests).
    pub fn from_decoded(image: DecodedImage) -> Self {
        let mut v = Self::new();
        v.current = Some(image);
        v.transform_version = 1;
        v
    }

    /// Open an image file from disk and scan its directory for sibling images.
    pub fn open(&mut self, path: impl AsRef<Path>) -> Result<(), CoreError> {
        let path = path.as_ref();
        let decoded = decode_file(path)?;
        self.scan_gallery(path);
        self.current = Some(decoded);
        self.reset_transform();
        self.transform_version = self.transform_version.wrapping_add(1);
        Ok(())
    }

    /// Install an already-decoded image (e.g. from an async worker) and optionally rescan its gallery.
    pub fn load_decoded(&mut self, decoded: DecodedImage, gallery_idx: Option<usize>) {
        if let Some(idx) = gallery_idx {
            self.gallery_index = Some(idx);
        } else if let Some(path) = decoded.path.clone() {
            self.scan_gallery(&path);
        }
        self.current = Some(decoded);
        self.reset_transform();
        self.transform_version = self.transform_version.wrapping_add(1);
    }

    /// Return ordered `(gallery_index, path)` candidates for a gallery navigation command
    /// so async frontends can decode off the UI thread while still skipping corrupt files.
    pub fn gallery_candidates(&self, cmd: Command) -> Vec<(usize, PathBuf)> {
        let len = self.gallery.len();
        if len == 0 {
            return Vec::new();
        }
        match cmd {
            Command::NextImage => {
                let Some(start) = self.gallery_index else {
                    return Vec::new();
                };
                if len <= 1 {
                    return Vec::new();
                }
                (1..len)
                    .map(|step| {
                        let i = (start + step) % len;
                        (i, self.gallery[i].clone())
                    })
                    .collect()
            }
            Command::PrevImage => {
                let Some(start) = self.gallery_index else {
                    return Vec::new();
                };
                if len <= 1 {
                    return Vec::new();
                }
                (1..len)
                    .map(|step| {
                        let i = (start + len - step) % len;
                        (i, self.gallery[i].clone())
                    })
                    .collect()
            }
            Command::FirstImage => (0..len).map(|i| (i, self.gallery[i].clone())).collect(),
            Command::LastImage => (0..len)
                .rev()
                .map(|i| (i, self.gallery[i].clone()))
                .collect(),
            _ => Vec::new(),
        }
    }

    fn scan_gallery(&mut self, current_path: &Path) {
        self.gallery.clear();
        self.gallery_index = None;

        let parent = current_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));

        let Ok(entries) = std::fs::read_dir(parent) else {
            return;
        };

        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| is_supported_extension(p) && p.is_file())
            .collect();

        files.sort_by_cached_key(|p| {
            let name = p
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            (name.to_lowercase(), name)
        });

        let cur_name = current_path.file_name();
        let idx = files
            .iter()
            .position(|p| p.file_name() == cur_name)
            .or_else(|| {
                let cur_str = cur_name.and_then(|s| s.to_str())?;
                files.iter().position(|p| {
                    p.file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| s.eq_ignore_ascii_case(cur_str))
                })
            })
            .or_else(|| {
                let canonical_cur = std::fs::canonicalize(current_path).ok()?;
                files
                    .iter()
                    .position(|p| std::fs::canonicalize(p).ok().as_ref() == Some(&canonical_cur))
            });

        self.gallery = files;
        self.gallery_index = idx;
    }

    fn reset_transform(&mut self) {
        self.rotation = Rotation::Deg0;
        self.flip_h = false;
        self.flip_v = false;
        self.fit_mode = FitMode::FitToWindow;
        self.zoom = 1.0;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
    }

    pub fn current(&self) -> Option<&DecodedImage> {
        self.current.as_ref()
    }

    pub fn path(&self) -> Option<&Path> {
        self.current.as_ref().and_then(|img| img.path.as_deref())
    }

    pub fn gallery_position(&self) -> Option<(usize, usize)> {
        self.gallery_index.map(|i| (i + 1, self.gallery.len()))
    }

    pub fn rotation(&self) -> Rotation {
        self.rotation
    }

    pub fn flip_h(&self) -> bool {
        self.flip_h
    }

    pub fn flip_v(&self) -> bool {
        self.flip_v
    }

    pub fn fit_mode(&self) -> FitMode {
        self.fit_mode
    }

    pub fn pan(&self) -> (f32, f32) {
        (self.pan_x, self.pan_y)
    }

    /// Monotonically increments whenever the displayed RGBA pixels change (new image, rotate, flip).
    pub fn transform_version(&self) -> u64 {
        self.transform_version
    }

    /// Dimensions after applying the current rotation.
    pub fn display_dimensions(&self) -> Option<(u32, u32)> {
        let img = self.current.as_ref()?;
        Some(match self.rotation {
            Rotation::Deg0 | Rotation::Deg180 => (img.width, img.height),
            Rotation::Deg90 | Rotation::Deg270 => (img.height, img.width),
        })
    }

    /// Compute the effective zoom scale factor for a given viewport size.
    pub fn effective_zoom(&self, viewport_w: f32, viewport_h: f32) -> f32 {
        match self.fit_mode {
            FitMode::ActualSize => 1.0,
            FitMode::Custom => self.zoom,
            FitMode::FitToWindow => {
                let Some((w, h)) = self.display_dimensions() else {
                    return 1.0;
                };
                if w == 0 || h == 0 || viewport_w <= 0.0 || viewport_h <= 0.0 {
                    return 1.0;
                }
                let scale_x = viewport_w / w as f32;
                let scale_y = viewport_h / h as f32;
                scale_x.min(scale_y).clamp(MIN_FIT_ZOOM, 1.0)
            }
        }
    }

    /// Produce the transformed RGBA8 pixel buffer for rendering.
    pub fn transformed_rgba(&self) -> Option<(u32, u32, Vec<u8>)> {
        let img = self.current.as_ref()?;
        Some(transform_rgba(
            img.width,
            img.height,
            &img.rgba,
            self.rotation,
            self.flip_h,
            self.flip_v,
        ))
    }

    /// Apply a `Command`. Returns `Err` only if gallery navigation fails to decode the target image.
    pub fn apply(&mut self, cmd: Command) -> Result<(), CoreError> {
        match cmd {
            Command::ZoomIn => {
                let base = if self.fit_mode == FitMode::Custom {
                    self.zoom
                } else {
                    1.0
                };
                self.fit_mode = FitMode::Custom;
                self.zoom = (base * ZOOM_STEP).clamp(MIN_ZOOM, MAX_ZOOM);
            }
            Command::ZoomOut => {
                let base = if self.fit_mode == FitMode::Custom {
                    self.zoom
                } else {
                    1.0
                };
                self.fit_mode = FitMode::Custom;
                self.zoom = (base / ZOOM_STEP).clamp(MIN_ZOOM, MAX_ZOOM);
            }
            Command::ZoomBy {
                factor,
                current_zoom,
            } => {
                if !factor.is_finite()
                    || factor <= 0.0
                    || !current_zoom.is_finite()
                    || current_zoom <= 0.0
                {
                    return Ok(());
                }
                let new_zoom = (current_zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
                let ratio = new_zoom / current_zoom;
                self.fit_mode = FitMode::Custom;
                self.zoom = new_zoom;
                self.pan_x *= ratio;
                self.pan_y *= ratio;
            }
            Command::ActualSize => {
                self.fit_mode = FitMode::ActualSize;
                self.zoom = 1.0;
                self.pan_x = 0.0;
                self.pan_y = 0.0;
            }
            Command::FitToWindow => {
                self.fit_mode = FitMode::FitToWindow;
                self.pan_x = 0.0;
                self.pan_y = 0.0;
            }
            Command::Pan { dx, dy } => {
                if dx.is_finite() && dy.is_finite() {
                    self.pan_x += dx;
                    self.pan_y += dy;
                }
            }
            Command::RotateCw => {
                // Because `transform_rgba` applies flips after rotation, when an odd number of
                // flips are active, visual clockwise rotation corresponds to `rotation.ccw()`.
                self.rotation = if self.flip_h ^ self.flip_v {
                    self.rotation.ccw()
                } else {
                    self.rotation.cw()
                };
                self.transform_version = self.transform_version.wrapping_add(1);
            }
            Command::RotateCcw => {
                self.rotation = if self.flip_h ^ self.flip_v {
                    self.rotation.cw()
                } else {
                    self.rotation.ccw()
                };
                self.transform_version = self.transform_version.wrapping_add(1);
            }
            Command::FlipHorizontal => {
                self.flip_h = !self.flip_h;
                self.transform_version = self.transform_version.wrapping_add(1);
            }
            Command::FlipVertical => {
                self.flip_v = !self.flip_v;
                self.transform_version = self.transform_version.wrapping_add(1);
            }
            Command::ResetView => {
                let pixels_changed = self.rotation != Rotation::Deg0 || self.flip_h || self.flip_v;
                self.reset_transform();
                if pixels_changed {
                    self.transform_version = self.transform_version.wrapping_add(1);
                }
            }
            Command::NextImage => self.step_gallery(1)?,
            Command::PrevImage => self.step_gallery(-1)?,
            Command::FirstImage => self.jump_first_valid(0..self.gallery.len())?,
            Command::LastImage => self.jump_first_valid((0..self.gallery.len()).rev())?,
        }
        Ok(())
    }

    fn jump_first_valid(&mut self, indices: impl Iterator<Item = usize>) -> Result<(), CoreError> {
        let mut last_err = None;
        for idx in indices {
            match self.jump_gallery(idx) {
                Ok(()) => return Ok(()),
                Err(e) => last_err = Some(e),
            }
        }
        if let Some(e) = last_err {
            Err(e)
        } else {
            Ok(())
        }
    }

    fn step_gallery(&mut self, delta: isize) -> Result<(), CoreError> {
        let Some(start_idx) = self.gallery_index else {
            return Ok(());
        };
        let len = self.gallery.len();
        if len <= 1 {
            return Ok(());
        }
        let mut last_err = None;
        let mut idx = start_idx;
        for _ in 0..(len - 1) {
            idx = (idx as isize + delta).rem_euclid(len as isize) as usize;
            match self.jump_gallery(idx) {
                Ok(()) => return Ok(()),
                Err(e) => last_err = Some(e),
            }
        }
        if let Some(e) = last_err {
            Err(e)
        } else {
            Ok(())
        }
    }

    fn jump_gallery(&mut self, idx: usize) -> Result<(), CoreError> {
        let Some(path) = self.gallery.get(idx).cloned() else {
            return Ok(());
        };
        let decoded = decode_file(&path)?;
        self.current = Some(decoded);
        self.gallery_index = Some(idx);
        self.reset_transform();
        self.transform_version = self.transform_version.wrapping_add(1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::ImageFormat;
    use tempfile::TempDir;

    fn make_png_bytes(w: u32, h: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        let img = image::RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([(x * 50) as u8, (y * 80) as u8, 200, 255])
        });
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        buf
    }

    fn make_jpeg_bytes(w: u32, h: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x * 40) as u8, (y * 60) as u8, 128])
        });
        image::DynamicImage::ImageRgb8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut buf),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        buf
    }

    #[test]
    fn decodes_png_and_jpeg_and_rejects_garbage() {
        let png = crate::decode::decode_bytes(&make_png_bytes(4, 3), None).unwrap();
        assert_eq!(png.format, ImageFormat::Png);
        assert_eq!((png.width, png.height), (4, 3));
        assert_eq!(png.rgba.len(), 4 * 3 * 4);

        let jpg = crate::decode::decode_bytes(&make_jpeg_bytes(5, 2), None).unwrap();
        assert_eq!(jpg.format, ImageFormat::Jpeg);
        assert_eq!((jpg.width, jpg.height), (5, 2));
        assert_eq!(jpg.rgba.len(), 5 * 2 * 4);

        let err = crate::decode::decode_bytes(b"not an image", None).unwrap_err();
        assert!(matches!(err, CoreError::UnsupportedFormat));
    }

    #[test]
    fn decodes_gif_webp_bmp_ico_tiff_qoi_and_svg() {
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(4, 4, |x, y| {
            image::Rgba([(x * 60) as u8, (y * 60) as u8, 180, 255])
        }));

        let cases = [
            (image::ImageFormat::Gif, ImageFormat::Gif),
            (image::ImageFormat::WebP, ImageFormat::WebP),
            (image::ImageFormat::Bmp, ImageFormat::Bmp),
            (image::ImageFormat::Ico, ImageFormat::Ico),
            (image::ImageFormat::Tiff, ImageFormat::Tiff),
            (image::ImageFormat::Qoi, ImageFormat::Qoi),
        ];

        for (enc_fmt, expected_fmt) in cases {
            let mut buf = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut buf), enc_fmt)
                .unwrap();
            let decoded = crate::decode::decode_bytes(&buf, None).unwrap();
            assert_eq!(decoded.format, expected_fmt);
            assert_eq!((decoded.width, decoded.height), (4, 4));
        }

        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="12"><rect width="16" height="12" fill="red"/></svg>"#;
        let decoded_svg = crate::decode::decode_bytes(svg, None).unwrap();
        assert_eq!(decoded_svg.format, ImageFormat::Svg);
        assert_eq!((decoded_svg.width, decoded_svg.height), (16, 12));
    }

    #[test]
    fn rotation_and_flip_preserve_pixels_and_round_trip() {
        // 2x1 image: [Red, Blue]
        let decoded = DecodedImage {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 0, 255, 255],
            has_transparency: false,
            format: ImageFormat::Png,
            byte_len: 8,
            path: None,
        };
        let mut viewer = Viewer::from_decoded(decoded);
        viewer.apply(Command::RotateCw).unwrap();
        assert_eq!(viewer.display_dimensions(), Some((1, 2)));
        let (w, h, px) = viewer.transformed_rgba().unwrap();
        assert_eq!((w, h), (1, 2));
        assert_eq!(&px[0..4], &[255, 0, 0, 255]); // top = Red
        assert_eq!(&px[4..8], &[0, 0, 255, 255]); // bottom = Blue

        // 4 clockwise rotations return to original
        viewer.apply(Command::RotateCw).unwrap();
        viewer.apply(Command::RotateCw).unwrap();
        viewer.apply(Command::RotateCw).unwrap();
        assert_eq!(viewer.rotation(), Rotation::Deg0);
        let (w, h, px) = viewer.transformed_rgba().unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(&px[0..4], &[255, 0, 0, 255]);

        // Horizontal flip swaps Red and Blue -> [Blue, Red]
        viewer.apply(Command::FlipHorizontal).unwrap();
        let (_, _, px) = viewer.transformed_rgba().unwrap();
        assert_eq!(&px[0..4], &[0, 0, 255, 255]);
        assert_eq!(&px[4..8], &[255, 0, 0, 255]);

        // Rotating clockwise after FlipHorizontal must visually rotate [Blue, Red] -> top=Blue, bottom=Red
        viewer.apply(Command::RotateCw).unwrap();
        let (w, h, px) = viewer.transformed_rgba().unwrap();
        assert_eq!((w, h), (1, 2));
        assert_eq!(&px[0..4], &[0, 0, 255, 255]);
        assert_eq!(&px[4..8], &[255, 0, 0, 255]);
    }

    #[test]
    fn gallery_skips_corrupt_files() {
        let dir = TempDir::new().unwrap();
        let a = dir.path().join("a.png");
        let bad = dir.path().join("b_corrupt.jpg");
        let c = dir.path().join("c.png");
        std::fs::write(&a, make_png_bytes(2, 2)).unwrap();
        std::fs::write(&bad, b"not a valid jpeg").unwrap();
        std::fs::write(&c, make_png_bytes(4, 4)).unwrap();

        let mut viewer = Viewer::new();
        viewer.open(&a).unwrap();
        assert_eq!(viewer.gallery_position(), Some((1, 3)));

        // NextImage skips corrupt file and lands on c.png
        viewer.apply(Command::NextImage).unwrap();
        assert_eq!(viewer.gallery_position(), Some((3, 3)));
        assert_eq!(viewer.display_dimensions(), Some((4, 4)));

        // FirstImage and LastImage also skip corrupt boundary files
        let bad_first = dir.path().join("0_corrupt.png");
        let bad_last = dir.path().join("z_corrupt.png");
        std::fs::write(&bad_first, b"corrupt").unwrap();
        std::fs::write(&bad_last, b"corrupt").unwrap();
        viewer.open(&c).unwrap();
        viewer.apply(Command::FirstImage).unwrap();
        assert_eq!(viewer.display_dimensions(), Some((2, 2)));
        viewer.apply(Command::LastImage).unwrap();
        assert_eq!(viewer.display_dimensions(), Some((4, 4)));
    }

    #[test]
    fn gallery_navigation_cycles_through_supported_files() {
        let dir = TempDir::new().unwrap();
        let a = dir.path().join("a.png");
        let b = dir.path().join("b.jpg");
        let ignored = dir.path().join("notes.txt");
        std::fs::write(&a, make_png_bytes(2, 2)).unwrap();
        std::fs::write(&b, make_jpeg_bytes(3, 3)).unwrap();
        std::fs::write(&ignored, b"ignore me").unwrap();

        let mut viewer = Viewer::new();
        viewer.open(&a).unwrap();
        assert_eq!(viewer.gallery_position(), Some((1, 2)));
        assert_eq!(viewer.current().unwrap().format, ImageFormat::Png);

        viewer.apply(Command::NextImage).unwrap();
        assert_eq!(viewer.gallery_position(), Some((2, 2)));
        assert_eq!(viewer.current().unwrap().format, ImageFormat::Jpeg);

        // Wraps around
        viewer.apply(Command::NextImage).unwrap();
        assert_eq!(viewer.gallery_position(), Some((1, 2)));

        viewer.apply(Command::PrevImage).unwrap();
        assert_eq!(viewer.gallery_position(), Some((2, 2)));
    }

    #[test]
    fn fit_to_window_scales_down_large_images_without_upscaling_small_ones() {
        let big = DecodedImage {
            width: 2000,
            height: 1000,
            rgba: vec![0; 2000 * 1000 * 4],
            has_transparency: false,
            format: ImageFormat::Png,
            byte_len: 0,
            path: None,
        };
        let viewer = Viewer::from_decoded(big);
        assert!((viewer.effective_zoom(1000.0, 1000.0) - 0.5).abs() < 1e-4);

        let small = DecodedImage {
            width: 100,
            height: 100,
            rgba: vec![0; 100 * 100 * 4],
            has_transparency: false,
            format: ImageFormat::Png,
            byte_len: 0,
            path: None,
        };
        let viewer_small = Viewer::from_decoded(small);
        assert!((viewer_small.effective_zoom(1000.0, 1000.0) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn flip_vertical_rotate_ccw_and_reset_view() {
        // 1x2 image: top=Red, bottom=Green
        let decoded = DecodedImage {
            width: 1,
            height: 2,
            rgba: vec![255, 0, 0, 255, 0, 255, 0, 255],
            has_transparency: false,
            format: ImageFormat::Png,
            byte_len: 8,
            path: None,
        };
        let mut viewer = Viewer::from_decoded(decoded);
        viewer.apply(Command::FlipVertical).unwrap();
        let (w, h, px) = viewer.transformed_rgba().unwrap();
        assert_eq!((w, h), (1, 2));
        assert_eq!(&px[0..4], &[0, 255, 0, 255]); // top = Green
        assert_eq!(&px[4..8], &[255, 0, 0, 255]); // bottom = Red

        viewer.apply(Command::RotateCcw).unwrap();
        assert_eq!(viewer.display_dimensions(), Some((2, 1)));

        viewer.apply(Command::ResetView).unwrap();
        assert_eq!(viewer.rotation(), Rotation::Deg0);
        assert_eq!(viewer.display_dimensions(), Some((1, 2)));
        let (_, _, px) = viewer.transformed_rgba().unwrap();
        assert_eq!(&px[0..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn transparency_detection_extension_check_and_missing_file_error() {
        assert!(!crate::decode::rgba_has_transparency(&[
            255, 0, 0, 255, 0, 255, 0, 255
        ]));
        assert!(crate::decode::rgba_has_transparency(&[
            255, 0, 0, 255, 0, 255, 0, 128
        ]));
        assert!(crate::decode::is_supported_extension(Path::new(
            "photo.HEIC"
        )));
        assert!(crate::decode::is_supported_extension(Path::new("icon.SVG")));
        assert!(!crate::decode::is_supported_extension(Path::new(
            "notes.txt"
        )));

        let err =
            crate::decode::decode_file(Path::new("/nonexistent/klar_img_missing.png")).unwrap_err();
        assert!(matches!(err, CoreError::Io(_)));
    }
}
