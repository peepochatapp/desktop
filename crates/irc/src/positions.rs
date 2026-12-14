use std::ops::Range;

pub fn code_point_range_to_byte_range(
    text: &str,
    code_point_start: usize,
    code_point_end_inclusive: usize,
) -> Option<Range<usize>> {
    if code_point_end_inclusive < code_point_start || text.is_empty() {
        return None;
    }

    if text.is_ascii() {
        if code_point_start >= text.len() {
            return None;
        }
        let end = code_point_end_inclusive.saturating_add(1).min(text.len());
        return (code_point_start < end).then_some(code_point_start..end);
    }

    let mut byte_start = None;
    let mut byte_end = None;
    let mut last_end = 0;

    for (cp_index, (byte_index, ch)) in text.char_indices().enumerate() {
        let char_end = byte_index + ch.len_utf8();
        last_end = char_end;
        if cp_index == code_point_start {
            byte_start = Some(byte_index);
        }
        if cp_index == code_point_end_inclusive {
            byte_end = Some(char_end);
            break;
        }
    }

    let start = byte_start?;
    let end = byte_end.unwrap_or(last_end);

    if start < end && text.is_char_boundary(start) && text.is_char_boundary(end) {
        Some(start..end)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::code_point_range_to_byte_range;

    #[test]
    fn returns_byte_range_for_ascii_text() {
        let text = "hello Kappa";
        let range = code_point_range_to_byte_range(text, 6, 10);
        assert_eq!(range, Some(6..11));
        assert_eq!(&text[range.unwrap()], "Kappa");
    }

    #[test]
    fn shifts_indices_past_a_preceding_astral_emoji() {
        let text = "😀 Kappa";
        let range = code_point_range_to_byte_range(text, 2, 6);
        assert_eq!(range, Some(5..10));
        assert_eq!(&text[range.unwrap()], "Kappa");
    }

    #[test]
    fn covers_full_utf8_bytes_when_range_ends_on_an_astral_character() {
        let text = "Kappa 😀";
        let range = code_point_range_to_byte_range(text, 6, 6);
        assert_eq!(range, Some(6..10));
        assert_eq!(&text[range.unwrap()], "😀");
    }

    #[test]
    fn handles_multiple_emoji_before_the_emote() {
        let text = "👍👍👍 LUL";
        let range = code_point_range_to_byte_range(text, 4, 6);
        assert_eq!(range, Some(13..16));
        assert_eq!(&text[range.unwrap()], "LUL");
    }

    #[test]
    fn clamps_an_end_past_the_text_to_the_last_character() {
        let text = "abc";
        let range = code_point_range_to_byte_range(text, 1, 50);
        assert_eq!(range, Some(1..3));
        assert_eq!(&text[range.unwrap()], "bc");
    }

    #[test]
    fn rejects_inverted_ranges_and_out_of_bounds_starts() {
        assert_eq!(code_point_range_to_byte_range("abc", 2, 1), None);
        assert_eq!(code_point_range_to_byte_range("abc", 3, 4), None);
        assert_eq!(code_point_range_to_byte_range("", 0, 0), None);
    }
}
