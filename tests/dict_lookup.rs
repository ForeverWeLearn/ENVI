use envi::dict::{Dictionary, MatchKind};
use std::path::Path;

#[test]
fn test_real_dictionary_lookups() {
    let dict_path = Path::new("data/dict.envi");
    assert!(dict_path.exists(), "data/dict.envi must exist");
    let dict = Dictionary::open(dict_path).expect("failed to open dict.envi");

    // 1. Exact word
    let res = dict.lookup_in_line(&["a", "computer", "program"], 1);
    let wm = res.word_match.expect("expected match for computer");
    assert_eq!(wm.kind, MatchKind::Exact);
    assert_eq!(wm.matched_key, "computer");
    assert!(!wm.entry.sections.is_empty());

    // 2. Phrase match (up to 4 words, longest first)
    let res = dict.lookup_in_line(&["please", "take", "off", "your", "coat"], 1);
    let pm = res
        .phrase_match
        .expect("expected phrase match for take off");
    assert_eq!(pm.kind, MatchKind::Phrase);
    assert_eq!(pm.matched_key, "take off");
    let wm = res.word_match.expect("expected single word match for take");
    assert_eq!(wm.matched_key, "take");

    // 3. Irregular lemma (went -> go)
    let res = dict.lookup_in_line(&["she", "went", "home"], 1);
    let wm = res.word_match.expect("expected match for went");
    assert_eq!(wm.matched_key, "go");
    assert!(!wm.entry.sections.is_empty());

    // 4. Suffix inflection (studies -> study)
    let res = dict.lookup_in_line(&["he", "studies", "hard"], 1);
    let wm = res.word_match.expect("expected match for studies");
    assert_eq!(wm.kind, MatchKind::Lemma);
    assert_eq!(wm.matched_key, "study");

    // 5. Hyphenated & camelCase subwords
    let res = dict.lookup_in_line(&["well-documented"], 0);
    let wm = res.word_match.expect("expected match for hyphenated word");
    assert!(wm.kind == MatchKind::Exact || wm.kind == MatchKind::Subword);

    let res = dict.lookup_in_line(&["camelCaseParser"], 0);
    let wm = res.word_match.expect("expected match for camelCase");
    assert_eq!(wm.kind, MatchKind::Subword);

    // 6. One-character OCR confusion (rn -> m)
    let res = dict.lookup_in_line(&["rnachine"], 0);
    let wm = res
        .word_match
        .expect("expected OCR confusion match for rnachine -> machine");
    assert_eq!(wm.kind, MatchKind::OcrCorrection);
    assert_eq!(wm.matched_key, "machine");

    // 7. Unknown word returns recognized_word with None matches
    let res = dict.lookup_in_line(&["xyzzyqwerty"], 0);
    assert_eq!(res.recognized_word, "xyzzyqwerty");
    assert!(res.word_match.is_none());
    assert!(res.phrase_match.is_none());
}
