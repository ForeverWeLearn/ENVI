use envi::dict::{
    BLOCK_SIZE, DICT_MAGIC, DICT_VERSION, DictEntry, encode_block, merge_entries, normalize_key,
    parse_stardict_entry,
};
use flate2::read::MultiGzDecoder;
use fst::MapBuilder;
use std::collections::BTreeMap;
use std::env;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};

fn parse_ifo(path: &Path) -> Result<(usize, bool), Box<dyn std::error::Error>> {
    let text = fs::read_to_string(path)?;
    let mut wordcount = 0usize;
    let mut idx_64 = false;
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "wordcount" => wordcount = v.trim().parse().unwrap_or(0),
                "idxoffsetbits" => idx_64 = v.trim() == "64",
                _ => {}
            }
        }
    }
    Ok((wordcount, idx_64))
}

fn read_dict_data(path: &Path) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let file = File::open(path)?;
    let mut out = Vec::new();
    if path.extension().and_then(|s| s.to_str()) == Some("dz") {
        let mut decoder = MultiGzDecoder::new(file);
        decoder.read_to_end(&mut out)?;
    } else {
        let mut f = file;
        f.read_to_end(&mut out)?;
    }
    Ok(out)
}

fn parse_txt_entries(path: &Path) -> Result<Vec<(String, String)>, Box<dyn std::error::Error>> {
    let text = fs::read_to_string(path)?;
    let mut out = Vec::new();
    let mut current_word: Option<String> = None;
    let mut current_body = String::new();

    for line in text.lines() {
        let clean = line.trim_start_matches('\u{FEFF}');
        if let Some(rest) = clean.strip_prefix('@') {
            let trimmed = rest.trim();
            // A headword line starts a new entry unless it's a domain subheader inside an entry
            if !trimmed.starts_with("Chuyên ngành") && !trimmed.starts_with("Lĩnh vực") {
                if let Some(w) = current_word.take() {
                    out.push((w, std::mem::take(&mut current_body)));
                }
                let head = match trimmed.find('/') {
                    Some(idx) => trimmed[..idx].trim(),
                    None => trimmed,
                };
                // Strip parenthetical alternate headwords like `hello (halloa)`
                let head = match head.find('(') {
                    Some(idx) => head[..idx].trim(),
                    None => head,
                };
                current_word = Some(head.to_string());
            }
        }
        if current_word.is_some() {
            current_body.push_str(clean);
            current_body.push('\n');
        }
    }
    if let Some(w) = current_word.take() {
        out.push((w, current_body));
    }
    Ok(out)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        eprintln!("Usage: build_dict <stardict_prefix_or_txt> <output.envi>");
        eprintln!("  e.g. build_dict scratch/dict_src/star_anhviet data/dict.envi");
        std::process::exit(1);
    }

    let prefix = PathBuf::from(&args[1]);
    let output_path = PathBuf::from(&args[2]);

    let mut map: BTreeMap<String, DictEntry> = BTreeMap::new();
    let mut parsed_count = 0usize;

    if prefix.extension().and_then(|s| s.to_str()) == Some("txt") {
        let entries = parse_txt_entries(&prefix)?;
        println!(
            "Loaded {} entries from text dictionary {}",
            entries.len(),
            prefix.display()
        );
        for (raw_word, body) in entries {
            if raw_word.starts_with("00-") {
                continue;
            }
            let key = normalize_key(&raw_word);
            if key.is_empty() {
                continue;
            }
            let entry = parse_stardict_entry(&raw_word, &body);
            parsed_count += 1;
            if let Some(existing) = map.get_mut(&key) {
                merge_entries(existing, entry);
            } else {
                map.insert(key, entry);
            }
        }
    } else {
        let ifo_path = PathBuf::from(format!("{}.ifo", prefix.display()));
        let idx_path = PathBuf::from(format!("{}.idx", prefix.display()));
        let dz_path = PathBuf::from(format!("{}.dict.dz", prefix.display()));
        let dict_path = if dz_path.exists() {
            dz_path
        } else {
            PathBuf::from(format!("{}.dict", prefix.display()))
        };

        let (expected_count, idx_64) = parse_ifo(&ifo_path)?;
        println!("Reading StarDict: expected {expected_count} entries, idx_64={idx_64}");

        let idx_bytes = fs::read(&idx_path)?;
        let dict_bytes = read_dict_data(&dict_path)?;
        println!(
            "Loaded idx ({} bytes) and dict ({} bytes)",
            idx_bytes.len(),
            dict_bytes.len()
        );

        let mut pos = 0usize;

        while pos < idx_bytes.len() {
            let nul = idx_bytes[pos..]
                .iter()
                .position(|&b| b == 0)
                .ok_or("unterminated word in idx")?;
            let raw_word = std::str::from_utf8(&idx_bytes[pos..pos + nul])
                .unwrap_or("")
                .to_string();
            pos += nul + 1;

            let (offset, size) = if idx_64 {
                let off = u64::from_be_bytes(idx_bytes[pos..pos + 8].try_into()?) as usize;
                let sz = u32::from_be_bytes(idx_bytes[pos + 8..pos + 12].try_into()?) as usize;
                pos += 12;
                (off, sz)
            } else {
                let off = u32::from_be_bytes(idx_bytes[pos..pos + 4].try_into()?) as usize;
                let sz = u32::from_be_bytes(idx_bytes[pos + 4..pos + 8].try_into()?) as usize;
                pos += 8;
                (off, sz)
            };

            if raw_word.starts_with("00-") {
                continue;
            }
            let key = normalize_key(&raw_word);
            if key.is_empty() {
                continue;
            }

            let end = (offset + size).min(dict_bytes.len());
            if offset >= end {
                continue;
            }
            let body = std::str::from_utf8(&dict_bytes[offset..end]).unwrap_or("");
            let entry = parse_stardict_entry(&raw_word, body);
            parsed_count += 1;

            if let Some(existing) = map.get_mut(&key) {
                merge_entries(existing, entry);
            } else {
                map.insert(key, entry);
            }
        }
    }

    println!(
        "Parsed {parsed_count} entries into {} unique normalized keys",
        map.len()
    );

    // Group into blocks and build FST
    let mut fst_buf = Vec::new();
    let mut fst_builder = MapBuilder::new(&mut fst_buf)?;

    let mut block_entries: Vec<DictEntry> = Vec::with_capacity(BLOCK_SIZE);
    let mut compressed_blocks: Vec<(Vec<u8>, u32)> = Vec::new();

    for (key, entry) in map {
        let block_idx = compressed_blocks.len() as u64;
        let entry_idx = block_entries.len() as u64;
        let packed = (block_idx << 16) | (entry_idx & 0xFFFF);
        fst_builder.insert(key.as_bytes(), packed)?;
        block_entries.push(entry);

        if block_entries.len() == BLOCK_SIZE {
            let raw_block = encode_block(&block_entries);
            let comp = zstd::bulk::compress(&raw_block, 19)?;
            compressed_blocks.push((comp, raw_block.len() as u32));
            block_entries.clear();
        }
    }
    if !block_entries.is_empty() {
        let raw_block = encode_block(&block_entries);
        let comp = zstd::bulk::compress(&raw_block, 19)?;
        compressed_blocks.push((comp, raw_block.len() as u32));
    }
    fst_builder.finish()?;

    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let header_size: u64 = 40;
    let fst_offset = header_size;
    let fst_len = fst_buf.len() as u64;
    let blocks_table_offset = fst_offset + fst_len;
    let num_blocks = compressed_blocks.len() as u32;
    let mut data_offset = blocks_table_offset + (num_blocks as u64) * 16;

    let file = File::create(&output_path)?;
    let mut out = BufWriter::new(file);

    out.write_all(DICT_MAGIC)?;
    out.write_all(&DICT_VERSION.to_le_bytes())?;
    out.write_all(&fst_offset.to_le_bytes())?;
    out.write_all(&fst_len.to_le_bytes())?;
    out.write_all(&blocks_table_offset.to_le_bytes())?;
    out.write_all(&num_blocks.to_le_bytes())?;
    out.write_all(&fst_buf)?;

    for (comp, raw_len) in &compressed_blocks {
        out.write_all(&data_offset.to_le_bytes())?;
        out.write_all(&(comp.len() as u32).to_le_bytes())?;
        out.write_all(&raw_len.to_le_bytes())?;
        data_offset += comp.len() as u64;
    }

    for (comp, _) in &compressed_blocks {
        out.write_all(comp)?;
    }
    out.flush()?;

    let total_size = fs::metadata(&output_path)?.len();
    println!(
        "Wrote {} ({:.2} MB): FST {:.2} MB, {} zstd blocks",
        output_path.display(),
        total_size as f64 / (1024.0 * 1024.0),
        fst_len as f64 / (1024.0 * 1024.0),
        num_blocks
    );

    Ok(())
}
