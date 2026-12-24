//! Text that is safe to print and fits its column.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const EIGHTHS: [char; 8] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉'];

/// Turns a file name into text that cannot control the terminal. `ascii` is for
/// terminals that do not use UTF-8: they could read parts of a character as commands.
pub fn clean(name: &[u8], ascii: bool) -> String {
    let replacement = if ascii { '?' } else { '\u{fffd}' };
    let mut out = String::with_capacity(name.len());
    for chunk in name.utf8_chunks() {
        out.extend(chunk.valid().chars().map(|c| {
            if is_harmful(c) || (ascii && !c.is_ascii()) {
                replacement
            } else {
                c
            }
        }));
        if !chunk.invalid().is_empty() {
            out.push(replacement);
        }
    }
    out
}

/// Control characters, line separators and characters that change the direction of
/// the text around them.
fn is_harmful(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Columns that `text` takes. Counted like ratatui does, one grapheme at a time.
pub fn width(text: &str) -> usize {
    text.graphemes(true).map(UnicodeWidthStr::width).sum()
}

/// Shortens `text` to `max` columns by replacing its middle, so that both the start and
/// the extension of a file name stay visible.
pub fn fit(text: &str, max: usize, ellipsis: &str) -> String {
    if width(text) <= max {
        return text.to_owned();
    }
    let Some(room) = max.checked_sub(width(ellipsis)) else {
        return String::new();
    };
    let head = take(text.graphemes(true), room.div_ceil(2));
    let tail = take(text.graphemes(true).rev(), room - width(&text[..head]));
    format!("{}{ellipsis}{}", &text[..head], &text[text.len() - tail..])
}

/// Bytes of the leading graphemes that fit in `max` columns.
fn take<'a>(graphemes: impl Iterator<Item = &'a str>, max: usize) -> usize {
    let mut columns = 0;
    graphemes
        .take_while(|grapheme| {
            columns += grapheme.width();
            columns <= max
        })
        .map(str::len)
        .sum()
}

/// A bar of `columns` characters that shows `value` relative to `max`.
pub fn bar(value: u64, max: u64, columns: usize, ascii: bool) -> String {
    let steps = if ascii { 1 } else { 8 };
    let full = (columns * steps) as u128;
    let mut filled = (u128::from(value.min(max)) * full)
        .checked_div(u128::from(max))
        .unwrap_or(0) as usize;
    if !ascii && value > 0 && max > 0 {
        filled = filled.max(1);
    }
    (0..columns)
        .map(|column| match filled.saturating_sub(column * steps) {
            0 => ' ',
            _ if ascii => '#',
            part if part >= 8 => '█',
            part => EIGHTHS[part],
        })
        .collect()
}
