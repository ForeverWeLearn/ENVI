# ENVI

Offline English → Vietnamese hover dictionary for Windows. Point at an English word, press **Alt+Q**, and read its Vietnamese definition in a lightweight Direct2D popup.

## Features
- Fully offline (no network code)
- System tray app with Pause, Start with Windows, Open config, About and licences, and Exit
- GPU-accelerated OCR via MNN (`ocr-rs`) with OpenCL/Vulkan support and automatic CPU fallback + crash marker protection
- PP-OCRv6 (`tiny_det_fp16` + `small_rec_fp16`) with CTC character-position alignment
- Memory-mapped FST + zstd-compressed dictionary (`data/dict.envi`, ~103K unique keys from Hồ Ngọc Đức's FVDP dataset)
- Lookup order: phrases (up to 4 words, longest first) → exact word → irregular & suffix lemmas → hyphenated/camelCase subwords → OCR confusion corrections
- Per-monitor DPI awareness v2, light/dark system theme, mouse wheel scrolling, dismiss on Esc / outside click / next lookup

## Configuration
Located at `%APPDATA%\ENVI\config.toml` (auto-created on first run):

```toml
hotkey = "Alt+Q"
backend = "auto" # auto | opencl | vulkan | cpu
font_size = 13.5
start_with_windows = false
```

GPU kernel caches and logs (containing no recognized text or images) are stored in `%LOCALAPPDATA%\ENVI\`.

## Building & Running
```powershell
# Build the app (release, static CRT, LTO, stripped)
cargo build --release

# Build the dictionary from a StarDict prefix or anhviet109K.txt
cargo run --release --bin build_dict -- path\to\anhviet109K.txt data\dict.envi

# Run tests
cargo test --lib
cargo test --test dict_lookup
cargo test --release --test ocr_pipeline -- --nocapture
```

## Licence
GPL-3.0-or-later. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for bundled model, dictionary, and library licences.
