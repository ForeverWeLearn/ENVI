# Third-Party Notices and Licences

This distribution bundles or links the following third-party components:

## ENVI
- **Licence:** GNU General Public License v3.0 or later (`GPL-3.0-or-later`)

## English–Vietnamese Dictionary Data
- **Source:** Free Vietnamese Dictionary Project (FVDP), compiled by Dr. Hồ Ngọc Đức and contributors (`anhviet109K.txt`, converted to `data/dict.envi`).
- **Original URL:** http://www.informatik.uni-leipzig.de/~duc/Dict/
- **Licence:** GNU General Public License v2.0 or later (`GPL-2.0-or-later`). Individual terms may carry upstream attributions; verify the source notice before redistribution.

## PaddleOCR PP-OCRv6 Models
- **Source:** PaddlePaddle official ONNX models mirrored at `https://huggingface.co/Q-P1NG/pp-ocrv6-onnx`, converted to FP16 MNN format:
  - `models/ppocrv6_tiny_det_fp16.mnn`
  - `models/ppocrv6_small_rec_fp16.mnn`
  - `models/ppocrv6_small_keys.txt`
- **Licence:** Apache License 2.0 (`Apache-2.0`). See `licenses/APACHE-2.0-PaddleOCR.txt`.

## MNN & ocr-rs
- **MNN** (Alibaba Mobile Neural Network): Apache License 2.0 (`Apache-2.0`)
- **ocr-rs** (`https://github.com/zibo-chen/ocr-rs`, pinned revision `664a945953e46186b37203fa4902a20d60a32809`): Apache License 2.0 (`Apache-2.0`)
- **Rust crates:** See `Cargo.lock` for pinned versions (`windows`, `image`, `imageproc`, `fst`, `zstd`, `memmap2`, `flate2`, `unicode-normalization`, `serde`, `toml`, etc.).
