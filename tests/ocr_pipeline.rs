use envi::ocr::{OcrPipeline, OcrPipelineConfig, PickOutcome};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

struct FixtureCase {
    id: usize,
    image_path: PathBuf,
    cx: f32,
    cy: f32,
    expected: String,
}

fn load_manifest(dir: &Path) -> Vec<FixtureCase> {
    let content = fs::read_to_string(dir.join("manifest.tsv")).expect("missing manifest.tsv");
    let mut cases = Vec::new();
    for line in content.lines() {
        let line = line.trim().trim_start_matches('\u{FEFF}');
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() != 5 {
            continue;
        }
        cases.push(FixtureCase {
            id: parts[0].parse().unwrap(),
            image_path: dir.join(parts[1]),
            cx: parts[2].parse().unwrap(),
            cy: parts[3].parse().unwrap(),
            expected: parts[4].to_string(),
        });
    }
    cases
}

fn run_suite(upscale_2x: bool) -> (usize, usize) {
    let mut cfg = OcrPipelineConfig::with_defaults(Path::new("models"));
    cfg.upscale_2x = upscale_2x;
    cfg.gpu_cache_dir = Some(PathBuf::from("target/gpu_cache"));

    let pipeline = OcrPipeline::load(cfg).expect("failed to load OcrPipeline");
    let cases = load_manifest(Path::new("tests/fixtures"));
    assert!(
        cases.len() >= 50,
        "expected >= 50 fixture cases, got {}",
        cases.len()
    );

    let mut passed = 0usize;
    let mut failures = Vec::new();
    let mut times = Vec::with_capacity(cases.len());

    for case in &cases {
        let img = image::open(&case.image_path).expect("failed to open fixture image");
        let t0 = Instant::now();
        let outcome = pipeline
            .pick_word(&img, case.cx, case.cy, false)
            .expect("pick_word failed");
        times.push(t0.elapsed());

        let got = match outcome {
            PickOutcome::Word(pw) => pw.word,
            PickOutcome::NeedsWiderCapture => "<needs_wider>".to_string(),
            PickOutcome::NoText => "<no_text>".to_string(),
        };

        if got.eq_ignore_ascii_case(&case.expected) {
            passed += 1;
        } else {
            failures.push(format!(
                "  #{:02} {} ({}, {}): expected {:?}, got {:?}",
                case.id,
                case.image_path.file_name().unwrap().to_string_lossy(),
                case.cx,
                case.cy,
                case.expected,
                got
            ));
        }
    }

    times.sort();
    let p50 = times[times.len() / 2];
    let p95 = times[((times.len() as f64 - 1.0) * 0.95).round() as usize];
    let pct = (passed as f64 / cases.len() as f64) * 100.0;
    println!(
        "upscale_2x={upscale_2x} (backend={:?}): {passed}/{} ({pct:.1}%), p50={p50:?}, p95={p95:?}",
        pipeline.active_backend(),
        cases.len()
    );
    for f in &failures {
        println!("{f}");
    }
    (passed, cases.len())
}

#[test]
fn test_ocr_pipeline_fixture_accuracy() {
    let (p1, t1) = run_suite(false);
    let (p2, t2) = run_suite(true);

    // Also benchmark tiny_rec_fp16 for comparison
    let mut tiny_cfg = OcrPipelineConfig::with_defaults(Path::new("models"));
    tiny_cfg.rec_model_path = PathBuf::from("models/ppocrv6_tiny_rec_fp16.mnn");
    tiny_cfg.keys_path = PathBuf::from("models/ppocrv6_keys.txt");
    tiny_cfg.upscale_2x = false;
    tiny_cfg.gpu_cache_dir = Some(PathBuf::from("target/gpu_cache"));
    if let Ok(tiny_pipe) = OcrPipeline::load(tiny_cfg) {
        let cases = load_manifest(Path::new("tests/fixtures"));
        let mut tiny_pass = 0usize;
        for case in &cases {
            let img = image::open(&case.image_path).unwrap();
            if let Ok(PickOutcome::Word(pw)) = tiny_pipe.pick_word(&img, case.cx, case.cy, false) {
                if pw.word.eq_ignore_ascii_case(&case.expected) {
                    tiny_pass += 1;
                }
            }
        }
        println!(
            "tiny_rec_fp16 (1x): {tiny_pass}/{} ({:.1}%)",
            cases.len(),
            (tiny_pass as f64 / cases.len() as f64) * 100.0
        );
    }

    let best_pct = ((p1.max(p2)) as f64 / t1.max(t2) as f64) * 100.0;
    assert!(
        best_pct >= 95.0,
        "OCR fixture accuracy {best_pct:.1}% is below 95.0% (1x: {p1}/{t1}, 2x: {p2}/{t2})"
    );
}

#[test]
fn test_edge_touching_triggers_wider_capture() {
    let mut cfg = OcrPipelineConfig::with_defaults(Path::new("models"));
    cfg.gpu_cache_dir = Some(PathBuf::from("target/gpu_cache"));
    let pipeline = OcrPipeline::load(cfg).expect("failed to load OcrPipeline");

    // Crop the left 120px of browser_light_11.png so the line touches the right edge
    let full = image::open("tests/fixtures/browser_light_11.png").unwrap();
    let narrow = full.crop_imm(0, 0, 120, 120);
    let outcome = pipeline.pick_word(&narrow, 95.0, 22.0, true).unwrap();
    assert!(
        matches!(outcome, PickOutcome::NeedsWiderCapture),
        "expected NeedsWiderCapture for edge-touching box, got {outcome:?}"
    );
}
