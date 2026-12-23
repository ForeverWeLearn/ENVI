use imageproc::point::Point;
use imageproc::rect::Rect;
use ocr_rs::{CharacterSpan, TextBox};

#[derive(Debug, Clone, PartialEq)]
pub struct WordSpan {
    pub text: String,
    pub x_start: f32,
    pub x_end: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PickedWord {
    pub tokens: Vec<String>,
    pub hovered_index: usize,
    pub word: String,
    pub box_rect: Rect,
    pub word_rect: Rect,
}

/// Select the text box containing `(cursor_x, cursor_y)`, or the nearest box within `tolerance` pixels.
pub fn pick_text_box(
    boxes: &[TextBox],
    cursor_x: f32,
    cursor_y: f32,
    tolerance: f32,
) -> Option<usize> {
    if boxes.is_empty() {
        return None;
    }

    // 1. Check boxes that strictly contain the cursor
    let mut best_inside: Option<(usize, u64)> = None;
    for (i, tb) in boxes.iter().enumerate() {
        if point_in_textbox(tb, cursor_x, cursor_y) {
            let area = (tb.rect.width() as u64) * (tb.rect.height() as u64);
            if best_inside.is_none_or(|(_, best_area)| area < best_area) {
                best_inside = Some((i, area));
            }
        }
    }
    if let Some((idx, _)) = best_inside {
        return Some(idx);
    }

    // 2. Otherwise pick the closest box within tolerance
    let mut best_near: Option<(usize, f32)> = None;
    for (i, tb) in boxes.iter().enumerate() {
        let dist = dist_to_rect(tb.rect, cursor_x, cursor_y);
        if dist <= tolerance && best_near.is_none_or(|(_, d)| dist < d) {
            best_near = Some((i, dist));
        }
    }
    best_near.map(|(idx, _)| idx)
}

fn point_in_textbox(tb: &TextBox, x: f32, y: f32) -> bool {
    if let Some(pts) = tb.points {
        return point_in_quad(pts, x, y);
    }
    let left = tb.rect.left() as f32;
    let top = tb.rect.top() as f32;
    let right = left + tb.rect.width() as f32;
    let bottom = top + tb.rect.height() as f32;
    x >= left && x <= right && y >= top && y <= bottom
}

fn point_in_quad(pts: [Point<f32>; 4], x: f32, y: f32) -> bool {
    let mut pos = 0;
    let mut neg = 0;
    for i in 0..4 {
        let a = pts[i];
        let b = pts[(i + 1) % 4];
        let cross = (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x);
        if cross > 0.0 {
            pos += 1;
        } else if cross < 0.0 {
            neg += 1;
        }
    }
    pos == 0 || neg == 0
}

fn dist_to_rect(rect: Rect, x: f32, y: f32) -> f32 {
    let left = rect.left() as f32;
    let top = rect.top() as f32;
    let right = left + rect.width() as f32;
    let bottom = top + rect.height() as f32;

    let dx = if x < left {
        left - x
    } else if x > right {
        x - right
    } else {
        0.0
    };
    let dy = if y < top {
        top - y
    } else if y > bottom {
        y - bottom
    } else {
        0.0
    };
    (dx * dx + dy * dy).sqrt()
}

/// Returns true if the detected box touches or comes within `margin` pixels of the left/right crop edge.
pub fn box_touches_horizontal_edge(tb: &TextBox, crop_width: u32, margin: i32) -> bool {
    let left = tb.rect.left();
    let right = tb.rect.right();
    left <= margin || right >= crop_width as i32 - margin
}

fn is_word_char(ch: char, prev: Option<char>, next: Option<char>) -> bool {
    if ch.is_alphanumeric() {
        return true;
    }
    match ch {
        '\'' | '\u{2019}' | '-' => {
            prev.is_some_and(|c| c.is_alphanumeric()) && next.is_some_and(|c| c.is_alphanumeric())
        }
        _ => false,
    }
}

/// Group CTC `CharacterSpan`s (normalized 0.0..=1.0 across `box_rect`) into word spans in crop x coordinates.
pub fn group_word_spans(spans: &[CharacterSpan], box_left: f32, box_width: f32) -> Vec<WordSpan> {
    let mut words = Vec::new();
    let mut cur_text = String::new();
    let mut cur_start = 0.0f32;
    let mut cur_end = 0.0f32;

    for (i, span) in spans.iter().enumerate() {
        let prev = if i > 0 {
            Some(spans[i - 1].character)
        } else {
            None
        };
        let next = spans.get(i + 1).map(|s| s.character);
        if is_word_char(span.character, prev, next) {
            let abs_start = box_left + span.start * box_width;
            let abs_end = box_left + span.end * box_width;
            if cur_text.is_empty() {
                cur_start = abs_start;
            }
            cur_text.push(span.character);
            cur_end = abs_end;
        } else if !cur_text.is_empty() {
            words.push(WordSpan {
                text: std::mem::take(&mut cur_text),
                x_start: cur_start,
                x_end: cur_end,
            });
        }
    }
    if !cur_text.is_empty() {
        words.push(WordSpan {
            text: cur_text,
            x_start: cur_start,
            x_end: cur_end,
        });
    }
    words
}

/// Pick the word under `cursor_x` from the aligned CTC spans of `box_rect`.
pub fn pick_word_from_spans(
    spans: &[CharacterSpan],
    box_rect: Rect,
    cursor_x: f32,
    gap_tolerance: f32,
) -> Option<PickedWord> {
    let box_left = box_rect.left() as f32;
    let box_width = box_rect.width().max(1) as f32;
    let words = group_word_spans(spans, box_left, box_width);
    if words.is_empty() {
        return None;
    }

    // 1. Direct horizontal hit
    let mut chosen = words
        .iter()
        .enumerate()
        .find(|(_, w)| cursor_x >= w.x_start && cursor_x <= w.x_end)
        .map(|(i, _)| i);

    // 2. Nearest word within gap_tolerance
    if chosen.is_none() {
        let mut best: Option<(usize, f32)> = None;
        for (i, w) in words.iter().enumerate() {
            let d = if cursor_x < w.x_start {
                w.x_start - cursor_x
            } else if cursor_x > w.x_end {
                cursor_x - w.x_end
            } else {
                0.0
            };
            if d <= gap_tolerance && best.is_none_or(|(_, bd)| d < bd) {
                best = Some((i, d));
            }
        }
        chosen = best.map(|(i, _)| i);
    }

    let hovered_index = chosen?;
    let chosen_span = &words[hovered_index];
    let word = chosen_span.text.clone();
    let wl = chosen_span.x_start.floor() as i32;
    let wr = chosen_span.x_end.ceil() as i32;
    let word_rect =
        Rect::at(wl, box_rect.top()).of_size((wr - wl).max(1) as u32, box_rect.height().max(1));
    let tokens = words.into_iter().map(|w| w.text).collect();

    Some(PickedWord {
        tokens,
        hovered_index,
        word,
        box_rect,
        word_rect,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(ch: char, start: f32, end: f32) -> CharacterSpan {
        CharacterSpan {
            character: ch,
            confidence: 0.99,
            start,
            end,
        }
    }

    #[test]
    fn test_pick_text_box_inside_and_nearest() {
        let boxes = vec![
            TextBox::new(Rect::at(10, 10).of_size(200, 24), 0.95),
            TextBox::new(Rect::at(10, 50).of_size(200, 24), 0.95),
        ];
        assert_eq!(pick_text_box(&boxes, 50.0, 20.0, 16.0), Some(0));
        assert_eq!(pick_text_box(&boxes, 50.0, 60.0, 16.0), Some(1));
        assert_eq!(pick_text_box(&boxes, 50.0, 45.0, 16.0), Some(1));
        assert_eq!(pick_text_box(&boxes, 50.0, 120.0, 16.0), None);
    }

    #[test]
    fn test_group_and_pick_word() {
        // "take off." across x=[100..280] (width 180)
        let chars = "take off.";
        let n = chars.len() as f32;
        let spans: Vec<CharacterSpan> = chars
            .chars()
            .enumerate()
            .map(|(i, ch)| span(ch, i as f32 / n, (i + 1) as f32 / n))
            .collect();
        let rect = Rect::at(100, 20).of_size(180, 24);

        let p1 = pick_word_from_spans(&spans, rect, 125.0, 10.0).unwrap();
        assert_eq!(p1.word, "take");
        assert_eq!(p1.hovered_index, 0);
        assert_eq!(p1.tokens, vec!["take", "off"]);
        // "take" is chars 0..4 of 9 across width 180 starting at x=100 -> x=[100..180]
        assert_eq!(p1.word_rect, Rect::at(100, 20).of_size(80, 24));

        let p2 = pick_word_from_spans(&spans, rect, 220.0, 10.0).unwrap();
        assert_eq!(p2.word, "off");
        assert_eq!(p2.hovered_index, 1);
        // "off" is chars 5..8 of 9 across width 180 starting at x=100 -> x=[200..260]
        assert_eq!(p2.word_rect, Rect::at(200, 20).of_size(60, 24));

        // Trailing punctuation within gap_tolerance snaps to "off"
        let p3 = pick_word_from_spans(&spans, rect, 275.0, 15.0).unwrap();
        assert_eq!(p3.word, "off");
    }

    #[test]
    fn test_hyphenated_and_code_delimiters() {
        // "self.well-known(x)"
        let chars = "self.well-known(x)";
        let n = chars.len() as f32;
        let spans: Vec<CharacterSpan> = chars
            .chars()
            .enumerate()
            .map(|(i, ch)| span(ch, i as f32 / n, (i + 1) as f32 / n))
            .collect();
        let words = group_word_spans(&spans, 0.0, 180.0);
        let texts: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, vec!["self", "well-known", "x"]);
    }
}
