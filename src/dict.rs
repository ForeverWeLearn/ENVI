use fst::Map;
use memmap2::Mmap;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

pub const DICT_MAGIC: &[u8; 8] = b"ENVIDICT";
pub const DICT_VERSION: u32 = 1;
pub const BLOCK_SIZE: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictExample {
    pub english: String,
    pub vietnamese: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictSense {
    pub meaning: String,
    pub examples: Vec<DictExample>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictSection {
    pub pos: Option<String>,
    pub senses: Vec<DictSense>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictEntry {
    pub headword: String,
    pub pronunciation: Option<String>,
    pub sections: Vec<DictSection>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchKind {
    Phrase,
    Exact,
    Lemma,
    Subword,
    OcrCorrection,
}

#[derive(Debug, Clone)]
pub struct LookupMatch {
    pub matched_key: String,
    pub kind: MatchKind,
    pub entry: DictEntry,
}

#[derive(Debug, Clone)]
pub struct LookupResult {
    pub recognized_word: String,
    pub phrase_match: Option<LookupMatch>,
    pub word_match: Option<LookupMatch>,
    pub subword_matches: Vec<LookupMatch>,
}

/// Normalize a dictionary key or lookup token:
/// Unicode NFC, curly apostrophes to ASCII `'`, trim whitespace, lowercase.
pub fn normalize_key(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = true;
    for ch in input.nfc() {
        let mapped = match ch {
            '\u{2018}' | '\u{2019}' | '\u{02BC}' | '`' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            '\u{2013}' | '\u{2014}' => '-',
            '\u{FEFF}' | '\u{200B}' => continue,
            c if c.is_whitespace() => {
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
                continue;
            }
            c => c,
        };
        for lc in mapped.to_lowercase() {
            out.push(lc);
        }
        prev_space = false;
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Strip leading/trailing punctuation from a single hovered token while keeping inner apostrophes/hyphens.
pub fn clean_word_token(raw: &str) -> String {
    let norm = normalize_key(raw);
    let trimmed = norm.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'');
    trimmed.trim_matches('\'').to_string()
}

/// Parse a StarDict raw entry body (Hồ Ngọc Đức / FVDP format) into structured sections.
pub fn parse_stardict_entry(headword: &str, raw_body: &str) -> DictEntry {
    let mut pronunciation: Option<String> = None;
    let mut sections: Vec<DictSection> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut current_pos: Option<String> = None;
    let mut current_senses: Vec<DictSense> = Vec::new();

    let flush_section =
        |pos: &mut Option<String>, senses: &mut Vec<DictSense>, sections: &mut Vec<DictSection>| {
            if pos.is_some() || !senses.is_empty() {
                sections.push(DictSection {
                    pos: pos.take(),
                    senses: std::mem::take(senses),
                });
            }
        };

    for raw_line in raw_body.lines() {
        let line = raw_line.trim().trim_start_matches('\u{FEFF}');
        if line.is_empty() {
            continue;
        }

        if let Some(rest) = line.strip_prefix('@') {
            let rest = rest.trim();
            // Header line like `@computer /kəm'pju:tə/` or domain header `@Chuyên ngành kinh tế`
            if rest.starts_with("Chuyên ngành") || rest.starts_with("Lĩnh vực") {
                flush_section(&mut current_pos, &mut current_senses, &mut sections);
                current_pos = Some(rest.to_string());
            } else if pronunciation.is_none()
                && let Some(slash_start) = rest.find('/')
                && let Some(slash_end_rel) = rest[slash_start + 1..].find('/')
            {
                let ipa = &rest[slash_start..=slash_start + 1 + slash_end_rel];
                pronunciation = Some(ipa.to_string());
            }
        } else if let Some(rest) = line.strip_prefix('*') {
            flush_section(&mut current_pos, &mut current_senses, &mut sections);
            let pos = rest.trim();
            if !pos.is_empty() {
                current_pos = Some(pos.to_string());
            }
        } else if let Some(rest) = line.strip_prefix('-') {
            let meaning = rest.trim();
            if !meaning.is_empty() {
                current_senses.push(DictSense {
                    meaning: meaning.to_string(),
                    examples: Vec::new(),
                });
            }
        } else if let Some(rest) = line.strip_prefix('=') {
            let ex = rest.trim();
            if !ex.is_empty() {
                let example = if let Some((en, vi)) = ex.split_once('+') {
                    DictExample {
                        english: en.trim().to_string(),
                        vietnamese: vi.trim().to_string(),
                    }
                } else {
                    DictExample {
                        english: ex.to_string(),
                        vietnamese: String::new(),
                    }
                };
                if let Some(last) = current_senses.last_mut() {
                    last.examples.push(example);
                } else {
                    current_senses.push(DictSense {
                        meaning: String::new(),
                        examples: vec![example],
                    });
                }
            }
        } else if let Some(rest) = line.strip_prefix('!') {
            let note = rest.trim();
            if !note.is_empty() {
                notes.push(note.to_string());
            }
        } else if let Some(rest) = line.strip_prefix('+') {
            let note = rest.trim();
            if !note.is_empty() {
                if let Some(last) = current_senses.last_mut() {
                    if last.meaning.is_empty() {
                        last.meaning = note.to_string();
                    } else {
                        last.meaning.push_str("; ");
                        last.meaning.push_str(note);
                    }
                } else {
                    notes.push(note.to_string());
                }
            }
        } else {
            // Unprefixed line: attach as a sense or extend last sense
            if current_senses.is_empty() {
                current_senses.push(DictSense {
                    meaning: line.to_string(),
                    examples: Vec::new(),
                });
            } else if let Some(last) = current_senses.last_mut() {
                last.meaning.push(' ');
                last.meaning.push_str(line);
            }
        }
    }

    flush_section(&mut current_pos, &mut current_senses, &mut sections);

    DictEntry {
        headword: headword.to_string(),
        pronunciation,
        sections,
        notes,
    }
}

pub fn merge_entries(target: &mut DictEntry, extra: DictEntry) {
    if target.pronunciation.is_none() {
        target.pronunciation = extra.pronunciation;
    }
    target.sections.extend(extra.sections);
    target.notes.extend(extra.notes);
}

fn write_varint(buf: &mut Vec<u8>, mut v: usize) {
    while v >= 0x80 {
        buf.push(((v as u8) & 0x7F) | 0x80);
        v >>= 7;
    }
    buf.push(v as u8);
}

fn write_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    write_varint(buf, bytes.len());
    buf.extend_from_slice(bytes);
}

fn read_varint(data: &[u8], pos: &mut usize) -> io::Result<usize> {
    let mut result = 0usize;
    let mut shift = 0u32;
    loop {
        let byte = *data
            .get(*pos)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated varint"))?;
        *pos += 1;
        result |= ((byte & 0x7F) as usize) << shift;
        if byte & 0x80 == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift >= 35 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "varint overflow",
            ));
        }
    }
}

fn read_u16(data: &[u8], pos: &mut usize) -> io::Result<u16> {
    if *pos + 2 > data.len() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "truncated u16",
        ));
    }
    let v = u16::from_le_bytes([data[*pos], data[*pos + 1]]);
    *pos += 2;
    Ok(v)
}

fn read_u32(data: &[u8], pos: &mut usize) -> io::Result<u32> {
    if *pos + 4 > data.len() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "truncated u32",
        ));
    }
    let v = u32::from_le_bytes([data[*pos], data[*pos + 1], data[*pos + 2], data[*pos + 3]]);
    *pos += 4;
    Ok(v)
}

fn read_str(data: &[u8], pos: &mut usize) -> io::Result<String> {
    let len = read_varint(data, pos)?;
    if *pos + len > data.len() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "truncated str",
        ));
    }
    let s = std::str::from_utf8(&data[*pos..*pos + len])
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
        .to_string();
    *pos += len;
    Ok(s)
}

pub fn encode_block(entries: &[DictEntry]) -> Vec<u8> {
    let mut out = Vec::with_capacity(entries.len() * 96);
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    // Reserve offset table for fast single-entry decoding inside a block
    let table_start = out.len();
    out.resize(table_start + entries.len() * 4, 0);

    for (i, entry) in entries.iter().enumerate() {
        let entry_offset = out.len() as u32;
        out[table_start + i * 4..table_start + (i + 1) * 4]
            .copy_from_slice(&entry_offset.to_le_bytes());

        write_str(&mut out, &entry.headword);
        match &entry.pronunciation {
            Some(p) => {
                out.push(1);
                write_str(&mut out, p);
            }
            None => out.push(0),
        }
        write_varint(&mut out, entry.sections.len());
        for sec in &entry.sections {
            match &sec.pos {
                Some(p) => {
                    out.push(1);
                    write_str(&mut out, p);
                }
                None => out.push(0),
            }
            write_varint(&mut out, sec.senses.len());
            for sense in &sec.senses {
                write_str(&mut out, &sense.meaning);
                write_varint(&mut out, sense.examples.len());
                for ex in &sense.examples {
                    write_str(&mut out, &ex.english);
                    write_str(&mut out, &ex.vietnamese);
                }
            }
        }
        write_varint(&mut out, entry.notes.len());
        for note in &entry.notes {
            write_str(&mut out, note);
        }
    }
    out
}

pub fn decode_entry_from_block(block: &[u8], entry_idx: usize) -> io::Result<DictEntry> {
    let mut pos = 0;
    let count = read_u16(block, &mut pos)? as usize;
    if entry_idx >= count {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "entry index out of range",
        ));
    }
    let mut offset_pos = pos + entry_idx * 4;
    let entry_offset = read_u32(block, &mut offset_pos)? as usize;
    pos = entry_offset;

    let headword = read_str(block, &mut pos)?;
    let has_pron = *block
        .get(pos)
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "missing pron tag"))?;
    pos += 1;
    let pronunciation = if has_pron != 0 {
        Some(read_str(block, &mut pos)?)
    } else {
        None
    };

    let sec_count = read_varint(block, &mut pos)?;
    let mut sections = Vec::with_capacity(sec_count);
    for _ in 0..sec_count {
        let has_pos = *block
            .get(pos)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "missing pos tag"))?;
        pos += 1;
        let pos_str = if has_pos != 0 {
            Some(read_str(block, &mut pos)?)
        } else {
            None
        };
        let sense_count = read_varint(block, &mut pos)?;
        let mut senses = Vec::with_capacity(sense_count);
        for _ in 0..sense_count {
            let meaning = read_str(block, &mut pos)?;
            let ex_count = read_varint(block, &mut pos)?;
            let mut examples = Vec::with_capacity(ex_count);
            for _ in 0..ex_count {
                let english = read_str(block, &mut pos)?;
                let vietnamese = read_str(block, &mut pos)?;
                examples.push(DictExample {
                    english,
                    vietnamese,
                });
            }
            senses.push(DictSense { meaning, examples });
        }
        sections.push(DictSection {
            pos: pos_str,
            senses,
        });
    }

    let note_count = read_varint(block, &mut pos)?;
    let mut notes = Vec::with_capacity(note_count);
    for _ in 0..note_count {
        notes.push(read_str(block, &mut pos)?);
    }

    Ok(DictEntry {
        headword,
        pronunciation,
        sections,
        notes,
    })
}

#[derive(Debug, Clone, Copy)]
struct BlockMeta {
    offset: u64,
    compressed_len: u32,
    uncompressed_len: u32,
}

enum DictStorage {
    Mapped(Mmap),
    Embedded(&'static [u8]),
}

impl DictStorage {
    fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Mapped(m) => m.as_ref(),
            Self::Embedded(b) => b,
        }
    }
}

pub struct Dictionary {
    storage: DictStorage,
    fst_range: (usize, usize),
    blocks: Vec<BlockMeta>,
}

impl Dictionary {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = File::open(path)?;
        let mmap = unsafe { Mmap::map(&file)? };
        Self::from_storage(DictStorage::Mapped(mmap))
    }

    pub fn from_bytes(bytes: &'static [u8]) -> io::Result<Self> {
        Self::from_storage(DictStorage::Embedded(bytes))
    }

    fn from_storage(storage: DictStorage) -> io::Result<Self> {
        let data = storage.as_bytes();
        if data.len() < 32 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "dictionary file too small",
            ));
        }
        if &data[0..8] != DICT_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid dictionary magic",
            ));
        }
        let version = u32::from_le_bytes(data[8..12].try_into().unwrap());
        if version != DICT_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported dictionary version {version}"),
            ));
        }
        let fst_offset = u64::from_le_bytes(data[12..20].try_into().unwrap()) as usize;
        let fst_len = u64::from_le_bytes(data[20..28].try_into().unwrap()) as usize;
        let blocks_table_offset = u64::from_le_bytes(data[28..36].try_into().unwrap()) as usize;
        let num_blocks = u32::from_le_bytes(data[36..40].try_into().unwrap()) as usize;

        if fst_offset + fst_len > data.len() || blocks_table_offset + num_blocks * 16 > data.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "corrupted dictionary header",
            ));
        }

        // Validate FST header eagerly
        let _ = Map::new(&data[fst_offset..fst_offset + fst_len])
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        let mut blocks = Vec::with_capacity(num_blocks);
        for i in 0..num_blocks {
            let base = blocks_table_offset + i * 16;
            let offset = u64::from_le_bytes(data[base..base + 8].try_into().unwrap());
            let compressed_len = u32::from_le_bytes(data[base + 8..base + 12].try_into().unwrap());
            let uncompressed_len =
                u32::from_le_bytes(data[base + 12..base + 16].try_into().unwrap());
            if offset as usize + compressed_len as usize > data.len() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "block out of bounds",
                ));
            }
            blocks.push(BlockMeta {
                offset,
                compressed_len,
                uncompressed_len,
            });
        }

        Ok(Self {
            storage,
            fst_range: (fst_offset, fst_offset + fst_len),
            blocks,
        })
    }

    fn fst(&self) -> Map<&[u8]> {
        Map::new(&self.storage.as_bytes()[self.fst_range.0..self.fst_range.1])
            .expect("FST validated on open")
    }

    pub fn contains_key(&self, normalized_key: &str) -> bool {
        self.fst().get(normalized_key.as_bytes()).is_some()
    }

    pub fn get_exact(&self, normalized_key: &str) -> Option<DictEntry> {
        let packed = self.fst().get(normalized_key.as_bytes())?;
        let block_idx = (packed >> 16) as usize;
        let entry_idx = (packed & 0xFFFF) as usize;
        let meta = *self.blocks.get(block_idx)?;
        let start = meta.offset as usize;
        let end = start + meta.compressed_len as usize;
        let compressed = &self.storage.as_bytes()[start..end];

        let mut decompressed = Vec::with_capacity(meta.uncompressed_len as usize);
        let mut decoder = zstd::stream::read::Decoder::new(compressed).ok()?;
        decoder.read_to_end(&mut decompressed).ok()?;
        decode_entry_from_block(&decompressed, entry_idx).ok()
    }

    /// Look up a word and resolve a single `* xem <target>` cross-reference if the entry has no senses.
    fn get_resolved(&self, normalized_key: &str) -> Option<(String, DictEntry)> {
        let entry = self.get_exact(normalized_key)?;
        if let Some(target) = extract_cross_ref(&entry) {
            let norm_target = normalize_key(&target);
            if norm_target != normalized_key
                && let Some(mut resolved) = self.get_exact(&norm_target)
            {
                if resolved.pronunciation.is_none() {
                    resolved.pronunciation = entry.pronunciation;
                }
                return Some((norm_target, resolved));
            }
        }
        Some((normalized_key.to_string(), entry))
    }

    /// Full lookup pipeline following the spec in Section 5:
    /// 1. Phrases containing the hovered word, longest first (up to 4 words)
    /// 2. The exact word
    /// 3. Base form (irregular table, then suffix rules)
    /// 4. Parts of hyphenated or camelCase words
    /// 5. One-character OCR confusions
    pub fn lookup_in_line(&self, tokens: &[&str], hovered_idx: usize) -> LookupResult {
        let raw_hovered = tokens.get(hovered_idx).copied().unwrap_or("");
        let cleaned_hovered = clean_word_token(raw_hovered);

        // 1. Phrases containing hovered word, longest first (4 -> 2 words)
        let mut phrase_match = None;
        if !tokens.is_empty() && hovered_idx < tokens.len() {
            'phrase_search: for window_len in (2..=4).rev() {
                if tokens.len() < window_len {
                    continue;
                }
                let min_start = hovered_idx.saturating_sub(window_len - 1);
                let max_start = hovered_idx.min(tokens.len() - window_len);
                for start in min_start..=max_start {
                    let slice = &tokens[start..start + window_len];
                    let cleaned_parts: Vec<String> =
                        slice.iter().map(|t| clean_word_token(t)).collect();
                    if cleaned_parts.iter().any(|p| p.is_empty()) {
                        continue;
                    }
                    let phrase_key = cleaned_parts.join(" ");
                    if let Some((resolved_key, entry)) = self.get_resolved(&phrase_key) {
                        phrase_match = Some(LookupMatch {
                            matched_key: resolved_key,
                            kind: MatchKind::Phrase,
                            entry,
                        });
                        break 'phrase_search;
                    }
                    // Also try lemmatizing one word in the phrase (e.g. "took off" -> "take off")
                    for (rel_idx, part) in cleaned_parts.iter().enumerate() {
                        for lemma in candidate_lemmas(part) {
                            let mut alt = cleaned_parts.clone();
                            alt[rel_idx] = lemma;
                            let alt_key = alt.join(" ");
                            if let Some((resolved_key, entry)) = self.get_resolved(&alt_key) {
                                phrase_match = Some(LookupMatch {
                                    matched_key: resolved_key,
                                    kind: MatchKind::Phrase,
                                    entry,
                                });
                                break 'phrase_search;
                            }
                        }
                    }
                }
            }
        }

        if cleaned_hovered.is_empty() {
            return LookupResult {
                recognized_word: raw_hovered.to_string(),
                phrase_match,
                word_match: None,
                subword_matches: Vec::new(),
            };
        }

        // 2. Exact word
        if let Some((resolved_key, entry)) = self.get_resolved(&cleaned_hovered) {
            return LookupResult {
                recognized_word: cleaned_hovered.clone(),
                phrase_match,
                word_match: Some(LookupMatch {
                    matched_key: resolved_key,
                    kind: MatchKind::Exact,
                    entry,
                }),
                subword_matches: Vec::new(),
            };
        }

        // 3. Base form: irregular table first, then suffix rules
        for lemma in candidate_lemmas(&cleaned_hovered) {
            if let Some((resolved_key, entry)) = self.get_resolved(&lemma) {
                return LookupResult {
                    recognized_word: cleaned_hovered,
                    phrase_match,
                    word_match: Some(LookupMatch {
                        matched_key: resolved_key,
                        kind: MatchKind::Lemma,
                        entry,
                    }),
                    subword_matches: Vec::new(),
                };
            }
        }

        // 4. Parts of hyphenated or camelCase words
        let parts = split_subwords(raw_hovered);
        if parts.len() > 1 {
            let mut subword_matches = Vec::new();
            for part in parts {
                let clean_part = clean_word_token(&part);
                if clean_part.is_empty() {
                    continue;
                }
                if let Some((resolved_key, entry)) = self.get_resolved(&clean_part) {
                    subword_matches.push(LookupMatch {
                        matched_key: resolved_key,
                        kind: MatchKind::Subword,
                        entry,
                    });
                } else {
                    for lemma in candidate_lemmas(&clean_part) {
                        if let Some((resolved_key, entry)) = self.get_resolved(&lemma) {
                            subword_matches.push(LookupMatch {
                                matched_key: resolved_key,
                                kind: MatchKind::Subword,
                                entry,
                            });
                            break;
                        }
                    }
                }
            }
            if !subword_matches.is_empty() {
                let primary = subword_matches.remove(0);
                return LookupResult {
                    recognized_word: cleaned_hovered,
                    phrase_match,
                    word_match: Some(primary),
                    subword_matches,
                };
            }
        }

        // 5. One-character / digraph OCR confusions
        for variant in ocr_confusion_variants(&cleaned_hovered) {
            if let Some((resolved_key, entry)) = self.get_resolved(&variant) {
                return LookupResult {
                    recognized_word: cleaned_hovered,
                    phrase_match,
                    word_match: Some(LookupMatch {
                        matched_key: resolved_key,
                        kind: MatchKind::OcrCorrection,
                        entry,
                    }),
                    subword_matches: Vec::new(),
                };
            }
            for lemma in candidate_lemmas(&variant) {
                if let Some((resolved_key, entry)) = self.get_resolved(&lemma) {
                    return LookupResult {
                        recognized_word: cleaned_hovered,
                        phrase_match,
                        word_match: Some(LookupMatch {
                            matched_key: resolved_key,
                            kind: MatchKind::OcrCorrection,
                            entry,
                        }),
                        subword_matches: Vec::new(),
                    };
                }
            }
        }

        LookupResult {
            recognized_word: cleaned_hovered,
            phrase_match,
            word_match: None,
            subword_matches: Vec::new(),
        }
    }
}

fn extract_cross_ref(entry: &DictEntry) -> Option<String> {
    if entry.sections.len() == 1
        && entry.sections[0].senses.is_empty()
        && let Some(pos) = &entry.sections[0].pos
    {
        let trimmed = pos.trim();
        if let Some(rest) = trimmed.strip_prefix("xem ") {
            let target = rest.split(['(', ',', ';']).next()?.trim();
            if !target.is_empty() {
                return Some(target.to_string());
            }
        }
    }
    None
}

pub fn split_subwords(raw: &str) -> Vec<String> {
    let trimmed = raw.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');
    let mut parts = Vec::new();
    for seg in trimmed.split(['-', '_', '/']) {
        if seg.is_empty() {
            continue;
        }
        // Split camelCase / PascalCase transitions
        let mut current = String::new();
        let chars: Vec<char> = seg.chars().collect();
        for i in 0..chars.len() {
            let c = chars[i];
            let prev = if i > 0 { Some(chars[i - 1]) } else { None };
            let next = chars.get(i + 1).copied();
            let split_here = match (prev, c, next) {
                (Some(p), ch, _) if p.is_lowercase() && ch.is_uppercase() => true,
                (Some(p), ch, Some(n))
                    if p.is_uppercase() && ch.is_uppercase() && n.is_lowercase() =>
                {
                    true
                }
                (Some(p), ch, _) if p.is_alphabetic() && ch.is_ascii_digit() => true,
                (Some(p), ch, _) if p.is_ascii_digit() && ch.is_alphabetic() => true,
                _ => false,
            };
            if split_here && !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
            current.push(c);
        }
        if !current.is_empty() {
            parts.push(current);
        }
    }
    parts
}

pub fn candidate_lemmas(word: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_unique = |s: String| {
        if !s.is_empty() && s != word && !out.contains(&s) {
            out.push(s);
        }
    };

    // Strip possessives first
    if let Some(stem) = word.strip_suffix("'s") {
        push_unique(stem.to_string());
    } else if let Some(stem) = word.strip_suffix("s'") {
        push_unique(format!("{stem}s"));
        push_unique(stem.to_string());
    }

    // Irregular lookup table first
    if let Some(base) = irregular_base(word) {
        push_unique(base.to_string());
    }

    // Suffix rules
    if let Some(stem) = word.strip_suffix("ies")
        && stem.len() >= 2
    {
        push_unique(format!("{stem}y"));
    }
    if let Some(stem) = word.strip_suffix("ied")
        && stem.len() >= 2
    {
        push_unique(format!("{stem}y"));
    }
    if let Some(stem) = word.strip_suffix("ves")
        && stem.len() >= 2
    {
        push_unique(format!("{stem}f"));
        push_unique(format!("{stem}fe"));
    }
    if let Some(stem) = word.strip_suffix("es") {
        if stem.ends_with("s")
            || stem.ends_with("sh")
            || stem.ends_with("ch")
            || stem.ends_with("x")
            || stem.ends_with("z")
            || stem.ends_with("o")
        {
            push_unique(stem.to_string());
        }
        if let Some(s_stem) = word.strip_suffix('s') {
            push_unique(s_stem.to_string());
        }
    } else if let Some(stem) = word.strip_suffix('s')
        && stem.len() >= 2
        && !word.ends_with("ss")
    {
        push_unique(stem.to_string());
    }

    if let Some(stem) = word.strip_suffix("ing") {
        if let Some(y_stem) = stem.strip_suffix('y')
            && !y_stem.is_empty()
        {
            push_unique(format!("{y_stem}ie"));
        }
        if stem.len() >= 3 {
            push_unique(stem.to_string());
            push_unique(format!("{stem}e"));
            if let Some(undoubled) = strip_doubled_tail(stem) {
                push_unique(undoubled);
            }
        }
    }

    if let Some(stem) = word.strip_suffix("ed")
        && stem.len() >= 2
    {
        push_unique(stem.to_string());
        push_unique(format!("{stem}e"));
        if let Some(undoubled) = strip_doubled_tail(stem) {
            push_unique(undoubled);
        }
    }

    if let Some(stem) = word.strip_suffix("ier") {
        if stem.len() >= 2 {
            push_unique(format!("{stem}y"));
        }
    } else if let Some(stem) = word.strip_suffix("er")
        && stem.len() >= 2
    {
        push_unique(stem.to_string());
        push_unique(format!("{stem}e"));
        if let Some(undoubled) = strip_doubled_tail(stem) {
            push_unique(undoubled);
        }
    }

    if let Some(stem) = word.strip_suffix("iest") {
        if stem.len() >= 2 {
            push_unique(format!("{stem}y"));
        }
    } else if let Some(stem) = word.strip_suffix("est")
        && stem.len() >= 2
    {
        push_unique(stem.to_string());
        push_unique(format!("{stem}e"));
        if let Some(undoubled) = strip_doubled_tail(stem) {
            push_unique(undoubled);
        }
    }

    if let Some(stem) = word.strip_suffix("ily") {
        if stem.len() >= 2 {
            push_unique(format!("{stem}y"));
        }
    } else if let Some(stem) = word.strip_suffix("ly")
        && stem.len() >= 3
    {
        push_unique(stem.to_string());
        push_unique(format!("{stem}le"));
    }

    out
}

fn strip_doubled_tail(stem: &str) -> Option<String> {
    let mut chars = stem.chars();
    let last = chars.next_back()?;
    let prev = chars.next_back()?;
    if last == prev && is_consonant(last) {
        Some(stem[..stem.len() - last.len_utf8()].to_string())
    } else {
        None
    }
}

fn is_consonant(c: char) -> bool {
    c.is_ascii_alphabetic() && !matches!(c, 'a' | 'e' | 'i' | 'o' | 'u')
}

pub fn ocr_confusion_variants(word: &str) -> Vec<String> {
    let mut variants = Vec::new();
    let mut push = |s: String| {
        if !s.is_empty() && s != word && !variants.contains(&s) {
            variants.push(s);
        }
    };

    // Multi-char / digraph OCR confusions first (e.g. rn <-> m, cl <-> d, vv <-> w)
    const DIGRAPH_PAIRS: &[(&str, &str)] = &[
        ("rn", "m"),
        ("m", "rn"),
        ("cl", "d"),
        ("d", "cl"),
        ("vv", "w"),
        ("w", "vv"),
        ("ri", "n"),
        ("ii", "u"),
    ];
    for &(from, to) in DIGRAPH_PAIRS {
        let mut search_from = 0;
        while let Some(rel) = word[search_from..].find(from) {
            let idx = search_from + rel;
            let mut candidate = String::with_capacity(word.len() + 2);
            candidate.push_str(&word[..idx]);
            candidate.push_str(to);
            candidate.push_str(&word[idx + from.len()..]);
            push(candidate);
            search_from = idx + from.len();
        }
    }

    // Single-character OCR confusions
    const CHAR_SWAPS: &[(char, &[char])] = &[
        ('l', &['i', '1']),
        ('i', &['l', '1']),
        ('1', &['l', 'i']),
        ('0', &['o']),
        ('o', &['0', 'c', 'e']),
        ('c', &['e', 'o']),
        ('e', &['c', 'o']),
        ('5', &['s']),
        ('s', &['5']),
        ('u', &['n', 'v']),
        ('n', &['u', 'h']),
        ('h', &['b', 'n']),
        ('b', &['h']),
        ('g', &['q']),
        ('q', &['g']),
        ('a', &['e']),
    ];

    for (byte_idx, ch) in word.char_indices() {
        for &(from, replacements) in CHAR_SWAPS {
            if ch == from {
                for &to in replacements {
                    let mut candidate = String::with_capacity(word.len());
                    candidate.push_str(&word[..byte_idx]);
                    candidate.push(to);
                    candidate.push_str(&word[byte_idx + ch.len_utf8()..]);
                    push(candidate);
                }
            }
        }
    }

    variants
}

fn irregular_base(word: &str) -> Option<&'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    let table = MAP.get_or_init(|| {
        HashMap::from([
            // be / have / do
            ("am", "be"),
            ("is", "be"),
            ("are", "be"),
            ("was", "be"),
            ("were", "be"),
            ("been", "be"),
            ("being", "be"),
            ("has", "have"),
            ("had", "have"),
            ("having", "have"),
            ("does", "do"),
            ("did", "do"),
            ("done", "do"),
            // common irregular verbs
            ("arose", "arise"),
            ("arisen", "arise"),
            ("awoke", "awake"),
            ("awoken", "awake"),
            ("bore", "bear"),
            ("born", "bear"),
            ("borne", "bear"),
            ("beat", "beat"),
            ("beaten", "beat"),
            ("became", "become"),
            ("began", "begin"),
            ("begun", "begin"),
            ("bent", "bend"),
            ("bet", "bet"),
            ("bound", "bind"),
            ("bit", "bite"),
            ("bitten", "bite"),
            ("bled", "bleed"),
            ("blew", "blow"),
            ("blown", "blow"),
            ("broke", "break"),
            ("broken", "break"),
            ("bred", "breed"),
            ("brought", "bring"),
            ("built", "build"),
            ("burnt", "burn"),
            ("bought", "buy"),
            ("caught", "catch"),
            ("chose", "choose"),
            ("chosen", "choose"),
            ("came", "come"),
            ("crept", "creep"),
            ("dealt", "deal"),
            ("dug", "dig"),
            ("dove", "dive"),
            ("drew", "draw"),
            ("drawn", "draw"),
            ("dreamt", "dream"),
            ("drank", "drink"),
            ("drunk", "drink"),
            ("drove", "drive"),
            ("driven", "drive"),
            ("ate", "eat"),
            ("eaten", "eat"),
            ("fell", "fall"),
            ("fallen", "fall"),
            ("fed", "feed"),
            ("felt", "feel"),
            ("fought", "fight"),
            ("found", "find"),
            ("fled", "flee"),
            ("flew", "fly"),
            ("flown", "fly"),
            ("forbade", "forbid"),
            ("forbidden", "forbid"),
            ("forgot", "forget"),
            ("forgotten", "forget"),
            ("forgave", "forgive"),
            ("forgiven", "forgive"),
            ("froze", "freeze"),
            ("frozen", "freeze"),
            ("got", "get"),
            ("gotten", "get"),
            ("gave", "give"),
            ("given", "give"),
            ("went", "go"),
            ("gone", "go"),
            ("grew", "grow"),
            ("grown", "grow"),
            ("hung", "hang"),
            ("heard", "hear"),
            ("hid", "hide"),
            ("hidden", "hide"),
            ("held", "hold"),
            ("kept", "keep"),
            ("knelt", "kneel"),
            ("knew", "know"),
            ("known", "know"),
            ("laid", "lay"),
            ("led", "lead"),
            ("leant", "lean"),
            ("leapt", "leap"),
            ("learnt", "learn"),
            ("left", "leave"),
            ("lent", "lend"),
            ("lay", "lie"),
            ("lain", "lie"),
            ("lit", "light"),
            ("lost", "lose"),
            ("made", "make"),
            ("meant", "mean"),
            ("met", "meet"),
            ("paid", "pay"),
            ("ran", "run"),
            ("rang", "ring"),
            ("rung", "ring"),
            ("rose", "rise"),
            ("risen", "rise"),
            ("rode", "ride"),
            ("ridden", "ride"),
            ("said", "say"),
            ("saw", "see"),
            ("seen", "see"),
            ("sought", "seek"),
            ("sold", "sell"),
            ("sent", "send"),
            ("shook", "shake"),
            ("shaken", "shake"),
            ("shone", "shine"),
            ("shot", "shoot"),
            ("showed", "show"),
            ("shown", "show"),
            ("shrank", "shrink"),
            ("shrunk", "shrink"),
            ("sang", "sing"),
            ("sung", "sing"),
            ("sank", "sink"),
            ("sunk", "sink"),
            ("sat", "sit"),
            ("slept", "sleep"),
            ("slid", "slide"),
            ("smelt", "smell"),
            ("spoke", "speak"),
            ("spoken", "speak"),
            ("sped", "speed"),
            ("spelt", "spell"),
            ("spent", "spend"),
            ("spilt", "spill"),
            ("spun", "spin"),
            ("spat", "spit"),
            ("spoilt", "spoil"),
            ("sprang", "spring"),
            ("sprung", "spring"),
            ("stood", "stand"),
            ("stole", "steal"),
            ("stolen", "steal"),
            ("stuck", "stick"),
            ("stung", "sting"),
            ("stank", "stink"),
            ("stunk", "stink"),
            ("struck", "strike"),
            ("strung", "string"),
            ("strove", "strive"),
            ("striven", "strive"),
            ("swore", "swear"),
            ("sworn", "swear"),
            ("swept", "sweep"),
            ("swelled", "swell"),
            ("swollen", "swell"),
            ("swam", "swim"),
            ("swum", "swim"),
            ("swung", "swing"),
            ("took", "take"),
            ("taken", "take"),
            ("taught", "teach"),
            ("tore", "tear"),
            ("torn", "tear"),
            ("told", "tell"),
            ("thought", "think"),
            ("threw", "throw"),
            ("thrown", "throw"),
            ("understood", "understand"),
            ("underwent", "undergo"),
            ("undergone", "undergo"),
            ("woke", "wake"),
            ("woken", "wake"),
            ("wore", "wear"),
            ("worn", "wear"),
            ("wove", "weave"),
            ("woven", "weave"),
            ("wept", "weep"),
            ("won", "win"),
            ("wound", "wind"),
            ("withdrew", "withdraw"),
            ("withdrawn", "withdraw"),
            ("wrote", "write"),
            ("written", "write"),
            // irregular nouns & comparatives
            ("children", "child"),
            ("men", "man"),
            ("women", "woman"),
            ("people", "person"),
            ("mice", "mouse"),
            ("geese", "goose"),
            ("teeth", "tooth"),
            ("feet", "foot"),
            ("oxen", "ox"),
            ("criteria", "criterion"),
            ("phenomena", "phenomenon"),
            ("indices", "index"),
            ("matrices", "matrix"),
            ("vertices", "vertex"),
            ("analyses", "analysis"),
            ("axes", "axis"),
            ("crises", "crisis"),
            ("theses", "thesis"),
            ("better", "good"),
            ("best", "good"),
            ("worse", "bad"),
            ("worst", "bad"),
            ("farther", "far"),
            ("farthest", "far"),
            ("further", "far"),
            ("furthest", "far"),
        ])
    });
    table.get(word).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_and_clean() {
        assert_eq!(normalize_key("  Don’t\u{00A0}Stop  "), "don't stop");
        assert_eq!(clean_word_token("“computer,”"), "computer");
        assert_eq!(clean_word_token("it’s"), "it's");
    }

    #[test]
    fn test_parse_stardict_entry() {
        let raw = "@computer /kəm'pju:tə/\n* danh từ\n- máy điện toán\n=electronic computer+ máy tính điện tử\n!to compute\n@Chuyên ngành kỹ thuật\n-máy tính";
        let entry = parse_stardict_entry("computer", raw);
        assert_eq!(entry.headword, "computer");
        assert_eq!(entry.pronunciation.as_deref(), Some("/kəm'pju:tə/"));
        assert_eq!(entry.sections.len(), 2);
        assert_eq!(entry.sections[0].pos.as_deref(), Some("danh từ"));
        assert_eq!(entry.sections[0].senses[0].meaning, "máy điện toán");
        assert_eq!(
            entry.sections[0].senses[0].examples[0].english,
            "electronic computer"
        );
        assert_eq!(
            entry.sections[0].senses[0].examples[0].vietnamese,
            "máy tính điện tử"
        );
        assert_eq!(
            entry.sections[1].pos.as_deref(),
            Some("Chuyên ngành kỹ thuật")
        );
        assert_eq!(entry.notes, vec!["to compute"]);
    }

    #[test]
    fn test_block_roundtrip() {
        let entries = vec![
            parse_stardict_entry("go", "@go /gou/\n* danh từ\n- sự đi"),
            parse_stardict_entry("study", "@study /'stʌdi/\n* danh từ\n- sự học tập"),
        ];
        let encoded = encode_block(&entries);
        assert_eq!(decode_entry_from_block(&encoded, 0).unwrap(), entries[0]);
        assert_eq!(decode_entry_from_block(&encoded, 1).unwrap(), entries[1]);
    }

    #[test]
    fn test_candidate_lemmas() {
        assert!(candidate_lemmas("went").iter().any(|i| i == "go"));
        assert!(candidate_lemmas("studies").iter().any(|i| i == "study"));
        assert!(candidate_lemmas("running").iter().any(|i| i == "run"));
        assert!(candidate_lemmas("making").iter().any(|i| i == "make"));
        assert!(candidate_lemmas("stopped").iter().any(|i| i == "stop"));
        assert!(candidate_lemmas("wolves").iter().any(|i| i == "wolf"));
    }

    #[test]
    fn test_split_subwords() {
        assert_eq!(split_subwords("well-known"), vec!["well", "known"]);
        assert_eq!(
            split_subwords("getElementById"),
            vec!["get", "Element", "By", "Id"]
        );
    }

    #[test]
    fn test_ocr_confusion_variants() {
        assert!(
            ocr_confusion_variants("rnachine")
                .iter()
                .any(|i| i == "machine")
        );
        assert!(ocr_confusion_variants("c1oud").iter().any(|i| i == "cloud"));
    }
}
