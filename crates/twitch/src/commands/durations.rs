const SECOND: u64 = 1;
const MINUTE: u64 = 60 * SECOND;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;
const MONTH: u64 = 30 * DAY;

pub const TIMEOUT_MIN_SECONDS: u64 = 1;
pub const TIMEOUT_MAX_SECONDS: u64 = 2 * WEEK;
pub const FOLLOWERS_MIN_MINUTES: u64 = 0;
pub const FOLLOWERS_MAX_MINUTES: u64 = (3 * MONTH) / MINUTE;
pub const SLOW_MIN_SECONDS: u64 = 3;
pub const SLOW_MAX_SECONDS: u64 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurationParseError {
    Invalid,
    OutOfRange,
}

fn unit_seconds(unit: &str) -> Option<u64> {
    match unit.to_ascii_lowercase().as_str() {
        "s" | "sec" | "secs" | "second" | "seconds" => Some(SECOND),
        "m" | "min" | "mins" | "minute" | "minutes" => Some(MINUTE),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(HOUR),
        "d" | "day" | "days" => Some(DAY),
        "w" | "wk" | "wks" | "week" | "weeks" => Some(WEEK),
        "mo" | "mos" | "month" | "months" => Some(MONTH),
        _ => None,
    }
}

fn is_plain_integer(input: &str) -> bool {
    !input.is_empty() && input.bytes().all(|b| b.is_ascii_digit())
}

fn parse_unit_duration_seconds(input: &str) -> Result<u64, DurationParseError> {
    let bytes = input.as_bytes();
    let mut index = 0usize;
    let mut total = 0u64;
    let mut components = 0usize;
    let mut overflowed = false;

    while index < bytes.len() {
        let digits_start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == digits_start {
            return Err(DurationParseError::Invalid);
        }
        let digits_str = &input[digits_start..index];

        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }

        let unit_start = index;
        while index < bytes.len() && bytes[index].is_ascii_alphabetic() {
            index += 1;
        }
        if index == unit_start {
            return Err(DurationParseError::Invalid);
        }
        let unit_str = &input[unit_start..index];

        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }

        let multiplier = unit_seconds(unit_str).ok_or(DurationParseError::Invalid)?;
        match digits_str
            .parse::<u64>()
            .ok()
            .and_then(|n| n.checked_mul(multiplier))
            .and_then(|part| total.checked_add(part))
        {
            Some(next) => total = next,
            None => overflowed = true,
        }
        components += 1;
    }

    if components == 0 {
        return Err(DurationParseError::Invalid);
    }
    if overflowed {
        return Err(DurationParseError::OutOfRange);
    }
    Ok(total)
}

fn parse_duration_in_units(
    input: &str,
    plain_unit_seconds: u64,
) -> Result<u64, DurationParseError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(DurationParseError::Invalid);
    }

    if is_plain_integer(trimmed) {
        return trimmed
            .parse::<u64>()
            .ok()
            .and_then(|n| n.checked_mul(plain_unit_seconds))
            .ok_or(DurationParseError::OutOfRange);
    }

    parse_unit_duration_seconds(trimmed)
}

fn to_ranged_result(
    seconds: Result<u64, DurationParseError>,
    unit_seconds: u64,
    min: u64,
    max: u64,
) -> Result<u64, DurationParseError> {
    let seconds = seconds?;
    if !seconds.is_multiple_of(unit_seconds) {
        return Err(DurationParseError::Invalid);
    }
    let value = seconds / unit_seconds;
    if value < min || value > max {
        return Err(DurationParseError::OutOfRange);
    }
    Ok(value)
}

pub fn looks_like_duration(token: &str) -> bool {
    let bytes = token.trim().as_bytes();
    let mut index = 0usize;
    if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
        index += 1;
    }
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
    }
    index < bytes.len() && bytes[index].is_ascii_digit()
}

pub fn parse_timeout_duration(input: &str) -> Result<u64, DurationParseError> {
    to_ranged_result(
        parse_duration_in_units(input, SECOND),
        SECOND,
        TIMEOUT_MIN_SECONDS,
        TIMEOUT_MAX_SECONDS,
    )
}

pub fn parse_followers_duration(input: &str) -> Result<u64, DurationParseError> {
    to_ranged_result(
        parse_duration_in_units(input, MINUTE),
        MINUTE,
        FOLLOWERS_MIN_MINUTES,
        FOLLOWERS_MAX_MINUTES,
    )
}

pub fn parse_slow_mode_wait_time(input: &str) -> Result<u64, DurationParseError> {
    let trimmed = input.trim();
    if !is_plain_integer(trimmed) {
        return Err(DurationParseError::Invalid);
    }
    let parsed = trimmed
        .parse::<u64>()
        .map_err(|_| DurationParseError::OutOfRange);
    to_ranged_result(parsed, SECOND, SLOW_MIN_SECONDS, SLOW_MAX_SECONDS)
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn looks_like_duration_matches_leading_numeric_tokens() {
        for token in ["10", "10m", "10x", "0", "-5", "+5", ".5", "3w"] {
            assert!(looks_like_duration(token), "expected true for {token}");
        }
        for token in ["", "spam", "m10", "@user", "-", "x10"] {
            assert!(!looks_like_duration(token), "expected false for {token}");
        }
    }

    #[test]
    fn parses_timeout_durations() {
        for (input, expected) in [
            ("1", 1),
            ("600", 600),
            ("30s", 30),
            ("10m", 600),
            ("10M", 600),
            ("1h", 3600),
            ("1d", 86_400),
            ("1w", 604_800),
            ("2w", 1_209_600),
            ("1d2h", 93_600),
            ("1w7d", 1_209_600),
            ("10min", 600),
            ("1209600", 1_209_600),
        ] {
            assert_eq!(parse_timeout_duration(input), Ok(expected));
        }

        for input in ["10x", "abc", "", "-5", "+5", "1.5h", "m", "10m5", "10 m x"] {
            assert_eq!(
                parse_timeout_duration(input),
                Err(DurationParseError::Invalid),
                "expected invalid for {input}"
            );
        }

        for input in [
            "0",
            "0s",
            "3w",
            "1209601",
            "15d",
            "1mo",
            "99999999999999999999",
        ] {
            assert_eq!(
                parse_timeout_duration(input),
                Err(DurationParseError::OutOfRange),
                "expected out_of_range for {input}"
            );
        }
    }

    #[test]
    fn parses_followers_durations() {
        for (input, expected) in [
            ("0", 0),
            ("30", 30),
            ("30m", 30),
            ("1h", 60),
            ("1H", 60),
            ("1d", 1440),
            ("1w", 10_080),
            ("1 week", 10_080),
            ("5 days 12 hours", 7920),
            ("1mo", 43_200),
            ("3 months", 129_600),
            ("120s", 2),
            ("129600", 129_600),
        ] {
            assert_eq!(parse_followers_duration(input), Ok(expected));
        }

        for input in ["soon", "", "-5", "10x", "90s", "1.5h", "10 foo"] {
            assert_eq!(
                parse_followers_duration(input),
                Err(DurationParseError::Invalid)
            );
        }

        for input in ["129601", "4mo", "13w"] {
            assert_eq!(
                parse_followers_duration(input),
                Err(DurationParseError::OutOfRange)
            );
        }
    }

    #[test]
    fn parses_slow_mode_wait_times() {
        for (input, expected) in [("3", 3), ("30", 30), ("120", 120)] {
            assert_eq!(parse_slow_mode_wait_time(input), Ok(expected));
        }

        for input in ["abc", "10abc", "10s", "", "-5", "1.5"] {
            assert_eq!(
                parse_slow_mode_wait_time(input),
                Err(DurationParseError::Invalid)
            );
        }

        for input in ["0", "2", "121"] {
            assert_eq!(
                parse_slow_mode_wait_time(input),
                Err(DurationParseError::OutOfRange)
            );
        }
    }
}
