use proptest::prelude::*;
use rncdu::ui::text::{bar, clean, fit, width, wrap};

#[test]
fn keeps_ordinary_names() {
    for name in ["notes.db", "with space", "Überraschung", "写真", "👩‍👩‍👧.png"] {
        assert_eq!(clean(name.as_bytes(), false), name);
    }
}

#[test]
fn replaces_what_could_control_the_terminal() {
    assert_eq!(clean(b"a\x1b[31mred", false), "a\u{fffd}[31mred");
    assert_eq!(
        clean(b"new\nline\ttab\x7f", false),
        "new\u{fffd}line\u{fffd}tab\u{fffd}"
    );
    // C1 control characters, such as the one byte form of ESC [.
    assert_eq!(clean("x\u{9b}31m".as_bytes(), false), "x\u{fffd}31m");
    // Bidirectional overrides can make gpj.exe look like exe.jpg.
    assert_eq!(
        clean("a\u{202e}gpj.exe".as_bytes(), false),
        "a\u{fffd}gpj.exe"
    );
    assert_eq!(
        clean("a\u{2066}b\u{2069}".as_bytes(), false),
        "a\u{fffd}b\u{fffd}"
    );
}

#[test]
fn replaces_invalid_utf8() {
    assert_eq!(clean(b"caf\xe9.txt", false), "caf\u{fffd}.txt");
}

#[test]
fn ascii_names_have_no_other_characters() {
    assert_eq!(clean("Über\n".as_bytes(), true), "?ber?");
}

#[test]
fn shortens_in_the_middle() {
    assert_eq!(fit("short", 5, "…"), "short");
    assert_eq!(fit("a-long-file-name.tar.gz", 11, "…"), "a-lon…ar.gz");
    assert_eq!(fit("a-long-file-name.tar.gz", 11, "~"), "a-lon~ar.gz");
    assert_eq!(fit("abc", 1, "…"), "…");
    assert_eq!(fit("abc", 0, "…"), "");
}

#[test]
fn never_cuts_a_wide_character_in_half() {
    // Every character is two columns wide.
    assert_eq!(fit("写真写真写真", 6, "…"), "写…真");
    assert_eq!(width("写真"), 4);
}

#[test]
fn wraps_between_words() {
    assert_eq!(
        wrap("the size may be small", 10),
        ["the size", "may be", "small"]
    );
    assert_eq!(wrap("exactly ten", 11), ["exactly ten"]);
    assert_eq!(wrap("a verylongname", 6), ["a", "verylo", "ngname"]);
    assert_eq!(wrap("", 5), [""]);
}

#[test]
fn wrapping_replaces_what_is_wider_than_a_line() {
    // One character on screen: a wide letter with marks that take a column each.
    let wide = "並\u{11d93}";
    assert_eq!(width(wide), 3);
    assert_eq!(wrap(wide, 3), [wide]);
    assert_eq!(wrap(wide, 2), ["\u{fffd}"]);
    assert_eq!(wrap(&format!("ab{wide}c"), 2), ["ab", "\u{fffd}c"]);
}

#[test]
fn bars_use_eighths() {
    assert_eq!(bar(100, 100, 4, false), "████");
    assert_eq!(bar(50, 100, 4, false), "██  ");
    assert_eq!(bar(1, 8, 4, false), "▌   ");
    assert_eq!(
        bar(1, u64::MAX, 4, false),
        "▏   ",
        "never empty for a size above 0"
    );
    assert_eq!(bar(0, 100, 4, false), "    ");
    assert_eq!(bar(0, 0, 4, false), "    ");
    assert_eq!(bar(50, 100, 4, true), "##  ");
    assert_eq!(bar(u64::MAX, u64::MAX, 4, false), "████");
}

proptest! {
    #[test]
    fn cleaned_names_are_harmless(name in proptest::collection::vec(any::<u8>(), 0..60), ascii: bool) {
        let text = clean(&name, ascii);
        let harmful = |c: char| c.is_control()
            || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        prop_assert!(!text.chars().any(harmful), "{:?}", text);
        prop_assert!(!ascii || text.is_ascii());
    }

    #[test]
    fn fitted_text_never_exceeds_the_width(name in "\\PC{0,40}", max in 0usize..30) {
        let text = clean(name.as_bytes(), false);
        let fitted = fit(&text, max, "…");
        prop_assert!(width(&fitted) <= max);
        prop_assert!(width(&text) > max || fitted == text);
    }

    #[test]
    fn wrapped_lines_never_exceed_the_width(name in "\\PC{0,40}", max in 1usize..30) {
        for line in wrap(&clean(name.as_bytes(), false), max) {
            prop_assert!(width(&line) <= max, "{:?}", line);
        }
    }

    #[test]
    fn bars_fill_their_width(value: u64, max: u64, columns in 0usize..30, ascii: bool) {
        prop_assert_eq!(bar(value, max, columns, ascii).chars().count(), columns);
    }
}
