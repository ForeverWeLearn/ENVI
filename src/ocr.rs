use crate::pick::{PickedWord, box_touches_horizontal_edge, pick_text_box, pick_word_from_spans};
use image::{DynamicImage, GenericImageView, Rgb, RgbImage};
use imageproc::geometric_transformations::{Interpolation, Projection, warp_into};
use imageproc::point::Point;
use ocr_rs::{
    Backend, DetModel, DetOptions, GpuMemoryMode, InferenceConfig, OcrError, PrecisionMode,
    RecModel, RecOptions, TextBox,
};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendChoice {
    Auto,
    OpenCL,
    Vulkan,
    Cpu,
}

impl BackendChoice {
    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "opencl" => Self::OpenCL,
            "vulkan" => Self::Vulkan,
            "cpu" => Self::Cpu,
            _ => Self::Auto,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::OpenCL => "opencl",
            Self::Vulkan => "vulkan",
            Self::Cpu => "cpu",
        }
    }
}

#[derive(Debug, Clone)]
pub struct OcrPipelineConfig {
    pub det_model_path: PathBuf,
    pub rec_model_path: PathBuf,
    pub keys_path: PathBuf,
    pub backend: BackendChoice,
    pub gpu_cache_dir: Option<PathBuf>,
    pub crash_marker_path: Option<PathBuf>,
    pub upscale_2x: bool,
    pub fixed_pad_width: u32,
    pub fixed_pad_height: u32,
}

impl OcrPipelineConfig {
    pub fn with_defaults(models_dir: &Path) -> Self {
        let det_fp16 = models_dir.join("ppocrv6_tiny_det_fp16.mnn");
        let rec_small_fp16 = models_dir.join("ppocrv6_small_rec_fp16.mnn");
        let rec_tiny_fp16 = models_dir.join("ppocrv6_tiny_rec_fp16.mnn");
        let small_keys = models_dir.join("ppocrv6_small_keys.txt");
        let tiny_keys = models_dir.join("ppocrv6_keys.txt");

        let det_model_path = if det_fp16.exists() {
            det_fp16
        } else {
            models_dir.join("ppocrv6_tiny_det.mnn")
        };
        let (rec_model_path, keys_path) = if rec_small_fp16.exists() && small_keys.exists() {
            (rec_small_fp16, small_keys)
        } else if rec_tiny_fp16.exists() {
            (rec_tiny_fp16, tiny_keys)
        } else {
            (models_dir.join("ppocrv6_tiny_rec.mnn"), tiny_keys)
        };

        Self {
            det_model_path,
            rec_model_path,
            keys_path,
            backend: BackendChoice::Auto,
            gpu_cache_dir: None,
            crash_marker_path: None,
            upscale_2x: true,
            fixed_pad_width: 1024,
            fixed_pad_height: 256,
        }
    }
}

pub struct OcrPipeline {
    det: DetModel,
    rec: RecModel,
    active_backend: Backend,
    config: OcrPipelineConfig,
}

impl OcrPipeline {
    pub fn load(config: OcrPipelineConfig) -> Result<Self, OcrError> {
        let candidates = resolve_backend_candidates(&config);
        let mut last_err: Option<OcrError> = None;

        for backend in candidates {
            let mut marker_guard = None;
            if backend != Backend::CPU {
                if let Some(marker) = &config.crash_marker_path {
                    if let Some(parent) = marker.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let _ = std::fs::write(marker, backend.as_str());
                    marker_guard = Some(marker.clone());
                }
            }

            let inf_cfg = build_inference_config(backend, &config);
            let mut det_opts = DetOptions::fast()
                .with_max_side_len(1280)
                .with_box_threshold(0.4)
                .with_score_threshold(0.2)
                .with_box_border(5);
            det_opts.unclip_ratio = 1.4;

            match (
                DetModel::from_file(&config.det_model_path, Some(inf_cfg.clone())),
                RecModel::from_file(&config.rec_model_path, &config.keys_path, Some(inf_cfg)),
            ) {
                (Ok(det), Ok(rec)) => {
                    let det = det.with_options(det_opts);
                    let rec = rec.with_options(
                        RecOptions::default()
                            .with_batch(false)
                            .with_min_score(0.1)
                            .with_punct_min_score(0.05),
                    );
                    let pipeline = Self {
                        det,
                        rec,
                        active_backend: backend,
                        config: config.clone(),
                    };
                    // Warm up on a fixed-size synthetic image so GPU kernels compile once at startup.
                    if let Err(err) = pipeline.warmup() {
                        last_err = Some(err);
                        if let Some(m) = marker_guard {
                            let _ = std::fs::remove_file(m);
                        }
                        continue;
                    }
                    if let Some(m) = marker_guard {
                        let _ = std::fs::remove_file(m);
                    }
                    return Ok(pipeline);
                }
                (Err(e), _) | (_, Err(e)) => {
                    if let Some(m) = marker_guard {
                        let _ = std::fs::remove_file(m);
                    }
                    last_err = Some(e);
                }
            }
        }

        Err(last_err
            .unwrap_or_else(|| OcrError::InvalidParameter("no available OCR backend".to_string())))
    }

    pub fn active_backend(&self) -> Backend {
        self.active_backend
    }

    pub fn config(&self) -> &OcrPipelineConfig {
        &self.config
    }

    fn warmup(&self) -> Result<(), OcrError> {
        let dummy = DynamicImage::ImageRgb8(RgbImage::from_pixel(
            self.config.fixed_pad_width.min(512),
            self.config.fixed_pad_height.min(128),
            Rgb([255, 255, 255]),
        ));
        let _ = self.det.detect(&dummy)?;
        let line = DynamicImage::ImageRgb8(RgbImage::from_pixel(160, 48, Rgb([255, 255, 255])));
        let _ = self.rec.recognize_with_alignment(&line)?;
        Ok(())
    }

    /// Run single-line OCR and word selection for a crop centered near `(cursor_x, cursor_y)` in crop coordinates.
    /// Returns `Ok(PickOutcome::NeedsWiderCapture)` if the selected line box touches the left or right crop boundary.
    pub fn pick_word(
        &self,
        crop: &DynamicImage,
        cursor_x: f32,
        cursor_y: f32,
        allow_edge_retry: bool,
    ) -> Result<PickOutcome, OcrError> {
        let scale = if self.config.upscale_2x { 2.0 } else { 1.0 };
        let (orig_w, orig_h) = crop.dimensions();
        if orig_w < 4 || orig_h < 4 {
            return Ok(PickOutcome::NoText);
        }

        let work_img = if self.config.upscale_2x {
            let luma = DynamicImage::ImageLuma8(crop.to_luma8());
            DynamicImage::ImageRgb8(
                luma.resize_exact(
                    orig_w * 2,
                    orig_h * 2,
                    image::imageops::FilterType::CatmullRom,
                )
                .to_rgb8(),
            )
        } else {
            crop.clone()
        };

        let (work_w, work_h) = work_img.dimensions();
        let det_input = pad_to_fixed(
            &work_img,
            self.config.fixed_pad_width,
            self.config.fixed_pad_height,
        );
        let scaled_cx = cursor_x * scale;
        let scaled_cy = cursor_y * scale;

        let raw_boxes = self.det.detect(&det_input)?;
        if raw_boxes.is_empty() {
            return Ok(PickOutcome::NoText);
        }

        // Expand boxes just like OcrEngine::detect_expanded, clamped to work_img bounds
        let box_border = self.det.options().box_border;
        let boxes: Vec<TextBox> = raw_boxes
            .into_iter()
            .filter(|b| b.rect.left() < work_w as i32 && b.rect.top() < work_h as i32)
            .map(|b| b.expand(box_border, work_w, work_h))
            .collect();

        let tolerance = 16.0 * scale;
        let Some(chosen_idx) = pick_text_box(&boxes, scaled_cx, scaled_cy, tolerance) else {
            return Ok(PickOutcome::NoText);
        };
        let chosen_box = &boxes[chosen_idx];

        if allow_edge_retry && box_touches_horizontal_edge(chosen_box, work_w, (4.0 * scale) as i32)
        {
            return Ok(PickOutcome::NeedsWiderCapture);
        }

        // Recognize that one line only
        let line_img = crop_single_box(&work_img, chosen_box);
        let aligned = self.rec.recognize_with_alignment(&line_img)?;
        if aligned.text.trim().is_empty() {
            return Ok(PickOutcome::NoText);
        }

        let gap_tol = 10.0 * scale;
        match pick_word_from_spans(&aligned.characters, chosen_box.rect, scaled_cx, gap_tol) {
            Some(picked) => Ok(PickOutcome::Word(picked)),
            None => Ok(PickOutcome::NoText),
        }
    }
}

#[derive(Debug, Clone)]
pub enum PickOutcome {
    Word(PickedWord),
    NeedsWiderCapture,
    NoText,
}

fn resolve_backend_candidates(config: &OcrPipelineConfig) -> Vec<Backend> {
    let crash_marker_present = config
        .crash_marker_path
        .as_ref()
        .is_some_and(|p| p.exists());

    match config.backend {
        BackendChoice::Cpu => vec![Backend::CPU],
        BackendChoice::Vulkan => {
            if Backend::Vulkan.is_available() {
                vec![Backend::Vulkan, Backend::CPU]
            } else {
                vec![Backend::CPU]
            }
        }
        BackendChoice::OpenCL => {
            if Backend::OpenCL.is_available() {
                vec![Backend::OpenCL, Backend::CPU]
            } else {
                vec![Backend::CPU]
            }
        }
        BackendChoice::Auto => {
            if crash_marker_present {
                // Previous GPU startup crashed; start safely on CPU and remove marker.
                if let Some(m) = &config.crash_marker_path {
                    let _ = std::fs::remove_file(m);
                }
                vec![Backend::CPU]
            } else if Backend::OpenCL.is_available() {
                vec![Backend::OpenCL, Backend::CPU]
            } else {
                vec![Backend::CPU]
            }
        }
    }
}

fn build_inference_config(backend: Backend, config: &OcrPipelineConfig) -> InferenceConfig {
    let mut inf = InferenceConfig::new()
        .with_backend(backend)
        .with_gpu_memory_mode(GpuMemoryMode::Buffer)
        .with_threads(4);

    if backend == Backend::Vulkan {
        inf = inf.with_precision(PrecisionMode::High);
    }

    if backend != Backend::CPU {
        if let Some(dir) = &config.gpu_cache_dir {
            let sub = dir.join(backend.as_str());
            let _ = std::fs::create_dir_all(&sub);
            inf = inf.with_gpu_cache_dir(sub);
        }
    }
    inf
}

fn pad_to_fixed(img: &DynamicImage, target_w: u32, target_h: u32) -> DynamicImage {
    let (w, h) = img.dimensions();
    if w >= target_w && h >= target_h {
        return img.clone();
    }
    let out_w = target_w.max(w);
    let out_h = target_h.max(h);
    let rgb = img.to_rgb8();
    // Estimate background color from top-left pixel so padding blends smoothly in dark or light mode
    let bg = *rgb.get_pixel(0, 0);
    let mut canvas = RgbImage::from_pixel(out_w, out_h, bg);
    image::imageops::overlay(&mut canvas, &rgb, 0, 0);
    DynamicImage::ImageRgb8(canvas)
}

fn crop_single_box(image: &DynamicImage, text_box: &TextBox) -> DynamicImage {
    if let Some(points) = text_box.points {
        let rgb = image.to_rgb8();
        if let Some(warped) = crop_rotated(&rgb, points) {
            return warped;
        }
    }
    let (w, h) = image.dimensions();
    let x = text_box.rect.left().max(0) as u32;
    let y = text_box.rect.top().max(0) as u32;
    let cw = text_box.rect.width().min(w.saturating_sub(x)).max(1);
    let ch = text_box.rect.height().min(h.saturating_sub(y)).max(1);
    image.crop_imm(x, y, cw, ch)
}

fn crop_rotated(source: &RgbImage, points: [Point<f32>; 4]) -> Option<DynamicImage> {
    let dist = |a: Point<f32>, b: Point<f32>| ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt();
    let cw = dist(points[0], points[1])
        .max(dist(points[3], points[2]))
        .round()
        .max(1.0) as u32;
    let ch = dist(points[0], points[3])
        .max(dist(points[1], points[2]))
        .round()
        .max(1.0) as u32;
    if cw <= 1 || ch <= 1 {
        return None;
    }
    let src_pts = points.map(|p| (p.x, p.y));
    let dst_pts = [
        (0.0, 0.0),
        ((cw - 1) as f32, 0.0),
        ((cw - 1) as f32, (ch - 1) as f32),
        (0.0, (ch - 1) as f32),
    ];
    let proj = Projection::from_control_points(src_pts, dst_pts)?;
    let mut out = RgbImage::new(cw, ch);
    warp_into(
        source,
        &proj,
        Interpolation::Bilinear,
        Rgb([255, 255, 255]),
        &mut out,
    );
    Some(DynamicImage::ImageRgb8(out))
}
