use image::DynamicImage;
use ocr_rs::{Backend, DetOptions, OcrEngine, OcrEngineConfig, PrecisionMode};
use std::env;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn percentile(sorted: &[Duration], p: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn bench_backend(
    name: &str,
    backend: Backend,
    det_path: &PathBuf,
    rec_path: &PathBuf,
    keys_path: &PathBuf,
    img: &DynamicImage,
    cache_dir: &Path,
) {
    println!("\n=== Backend: {name} ({backend:?}) ===");
    println!("Backend::is_available() = {}", backend.is_available());

    let mut cfg = OcrEngineConfig::new()
        .with_backend(backend)
        .with_threads(4)
        .with_det_options(
            DetOptions::fast()
                .with_box_threshold(0.4)
                .with_score_threshold(0.2),
        );

    if backend != Backend::CPU {
        let b_cache = cache_dir.join(name);
        let _ = std::fs::create_dir_all(&b_cache);
        cfg = cfg.with_gpu_cache_dir(b_cache);
    }

    if backend == Backend::Vulkan {
        cfg = cfg.with_precision(PrecisionMode::High);
    }

    let t0 = Instant::now();
    let engine = match OcrEngine::new(det_path, rec_path, keys_path, Some(cfg)) {
        Ok(e) => e,
        Err(e) => {
            println!("  FAILED to create engine: {e}");
            return;
        }
    };
    println!("  Cold create: {:?}", t0.elapsed());

    let t1 = Instant::now();
    let warmup = match engine.recognize_with_alignment(img) {
        Ok(r) => r,
        Err(e) => {
            println!("  FAILED warmup inference: {e}");
            return;
        }
    };
    println!(
        "  Warmup infer: {:?}, detected {} boxes",
        t1.elapsed(),
        warmup.len()
    );

    for (i, res) in warmup.iter().enumerate() {
        println!(
            "  Box[{i}]: {:?} (conf={:.3}) rect=({}, {}, {}x{}), chars={}",
            res.text,
            res.confidence,
            res.bbox.rect.left(),
            res.bbox.rect.top(),
            res.bbox.rect.width(),
            res.bbox.rect.height(),
            res.characters.len()
        );
        for ch in res.characters.iter().take(12) {
            print!(
                "    '{}'[{:.0}..{:.0}] ",
                ch.character, ch.points[0].x, ch.points[1].x
            );
        }
        if !res.characters.is_empty() {
            println!();
        }
    }

    let iters = 20;
    let mut times = Vec::with_capacity(iters);
    for _ in 0..iters {
        let start = Instant::now();
        let _ = engine
            .recognize_with_alignment(img)
            .expect("inference failed");
        times.push(start.elapsed());
    }
    times.sort();
    let p50 = percentile(&times, 0.50);
    let p95 = percentile(&times, 0.95);
    let min = times[0];
    let max = *times.last().unwrap();
    println!("  Warm ({iters} runs): min={min:?}, p50={p50:?}, p95={p95:?}, max={max:?}");
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let img_path = args
        .get(1)
        .map(PathBuf::from)
        .expect("Usage: spike_ocr <image_path> [fp16|fp32] [all|cpu|vulkan|opencl]");
    let use_fp16 = args.get(2).map(|s| s == "fp16").unwrap_or(false);
    let filter = args.get(3).map(|s| s.as_str()).unwrap_or("all");

    let (det_name, rec_name) = if use_fp16 {
        (
            "models/ppocrv6_tiny_det_fp16.mnn",
            "models/ppocrv6_tiny_rec_fp16.mnn",
        )
    } else {
        ("models/ppocrv6_tiny_det.mnn", "models/ppocrv6_tiny_rec.mnn")
    };

    let det_path = PathBuf::from(det_name);
    let rec_path = PathBuf::from(rec_name);
    let keys_path = PathBuf::from("models/ppocrv6_keys.txt");
    let cache_dir = PathBuf::from("target/gpu_cache");

    let img = image::open(&img_path).expect("failed to open image");
    println!(
        "Image: {} ({}x{}), models: {}, {}",
        img_path.display(),
        img.width(),
        img.height(),
        det_name,
        rec_name
    );
    println!(
        "ocr-rs v{}, MNN v{}",
        ocr_rs::version(),
        ocr_rs::mnn_version()
    );

    if filter == "all" || filter == "cpu" {
        bench_backend(
            "cpu",
            Backend::CPU,
            &det_path,
            &rec_path,
            &keys_path,
            &img,
            &cache_dir,
        );
    }
    if filter == "all" || filter == "vulkan" {
        bench_backend(
            "vulkan",
            Backend::Vulkan,
            &det_path,
            &rec_path,
            &keys_path,
            &img,
            &cache_dir,
        );
    }
    if filter == "all" || filter == "opencl" {
        bench_backend(
            "opencl",
            Backend::OpenCL,
            &det_path,
            &rec_path,
            &keys_path,
            &img,
            &cache_dir,
        );
    }
}
