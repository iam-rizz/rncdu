use rncdu::format::{ago, count, size};

#[test]
fn sizes() {
    assert_eq!(size(0), "0 B");
    assert_eq!(size(1023), "1023 B");
    assert_eq!(size(1024), "1.0 KiB");
    assert_eq!(size(1536), "1.5 KiB");
    assert_eq!(size(1024 * 1024 - 1), "1.0 MiB");
    assert_eq!(size(u64::MAX), "16.0 EiB");
}

#[test]
fn counts() {
    assert_eq!(count(0), "0");
    assert_eq!(count(999), "999");
    assert_eq!(count(1000), "1,000");
    assert_eq!(count(1234567), "1,234,567");
}

#[test]
fn ago_uses_the_largest_whole_unit() {
    const DAY: i64 = 86_400;
    for (seconds, text) in [
        (0, "just now"),
        (59, "just now"),
        (60, "1 minute ago"),
        (3_599, "59 minutes ago"),
        (7_200, "2 hours ago"),
        (DAY, "1 day ago"),
        (29 * DAY, "29 days ago"),
        (30 * DAY, "1 month ago"),
        (364 * DAY, "12 months ago"),
        (365 * DAY, "1 year ago"),
        (56 * 365 * DAY, "56 years ago"),
        (-60, "in the future"),
    ] {
        assert_eq!(ago(1_800_000_000, 1_800_000_000 - seconds), text);
    }
    assert_eq!(ago(i64::MAX, i64::MIN + 1), ago(i64::MAX, 0));
}
