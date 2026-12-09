pub fn format_viewer_count(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().enumerate() {
        let remaining = digits.len() - idx;
        if idx > 0 && remaining.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn format_compact_viewer_count(count: u64) -> String {
    const UNITS: &[(f64, &str)] = &[(1_000_000_000.0, "B"), (1_000_000.0, "M"), (1_000.0, "K")];

    if count < 1_000 {
        return count.to_string();
    }

    let value = count as f64;
    for &(threshold, suffix) in UNITS {
        if value >= threshold {
            let scaled = (value / threshold * 10.0).round() / 10.0;
            if scaled >= 1_000.0 && suffix == "K" {
                return "1M".to_string();
            }
            if scaled >= 1_000.0 && suffix == "M" {
                return "1B".to_string();
            }
            let formatted = format!("{scaled:.1}");
            let trimmed = formatted.strip_suffix(".0").unwrap_or(&formatted);
            return format!("{trimmed}{suffix}");
        }
    }

    count.to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamHeadlineOptions<'a> {
    pub title: &'a str,
    pub game_name: &'a str,
    pub show_title: bool,
    pub show_category: bool,
    pub live: bool,
}

pub fn format_stream_headline(options: StreamHeadlineOptions<'_>) -> String {
    let mut parts = Vec::new();
    let trimmed_title = options.title.trim();
    let trimmed_game = options.game_name.trim();

    if options.show_category && !trimmed_game.is_empty() {
        parts.push(trimmed_game);
    }
    if options.show_title && !trimmed_title.is_empty() {
        parts.push(trimmed_title);
    }
    if !parts.is_empty() {
        return parts.join(" — ");
    }
    if !options.live {
        return "Offline".to_string();
    }
    if options.show_title {
        return "Untitled stream".to_string();
    }
    String::new()
}

pub fn format_stream_uptime(duration_ms: i64) -> String {
    let total_seconds = if duration_ms <= 0 {
        0u64
    } else {
        (duration_ms / 1000) as u64
    };
    let days = total_seconds / 86_400;
    let hours = (total_seconds % 86_400) / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let seconds = total_seconds % 60;

    if days > 0 {
        return format!("{days}d {hours}h");
    }
    if hours > 0 {
        return format!("{hours}h {minutes}m");
    }
    if minutes > 0 {
        return format!("{minutes}m");
    }
    format!("{seconds}s")
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn formats_viewer_counts() {
        assert_eq!(format_viewer_count(0), "0");
        assert_eq!(format_viewer_count(999), "999");
        assert_eq!(format_viewer_count(1_234), "1,234");
        assert_eq!(format_viewer_count(1_234_567), "1,234,567");

        assert_eq!(format_compact_viewer_count(999), "999");
        assert_eq!(format_compact_viewer_count(1_000), "1K");
        assert_eq!(format_compact_viewer_count(1_250), "1.3K");
        assert_eq!(format_compact_viewer_count(12_340), "12.3K");
        assert_eq!(format_compact_viewer_count(1_500_000), "1.5M");
        assert_eq!(format_compact_viewer_count(1_000_000_000), "1B");
    }

    #[test]
    fn formats_stream_headline() {
        let base = StreamHeadlineOptions {
            title: "  Speedrunning all day  ",
            game_name: " Celeste ",
            show_title: true,
            show_category: true,
            live: true,
        };
        assert_eq!(
            format_stream_headline(base),
            "Celeste — Speedrunning all day"
        );
        assert_eq!(
            format_stream_headline(StreamHeadlineOptions {
                show_category: false,
                ..base
            }),
            "Speedrunning all day"
        );
        assert_eq!(
            format_stream_headline(StreamHeadlineOptions {
                show_title: false,
                ..base
            }),
            "Celeste"
        );
        assert_eq!(
            format_stream_headline(StreamHeadlineOptions {
                game_name: "   ",
                ..base
            }),
            "Speedrunning all day"
        );
        assert_eq!(
            format_stream_headline(StreamHeadlineOptions {
                title: " ",
                game_name: "",
                live: false,
                ..base
            }),
            "Offline"
        );
        assert_eq!(
            format_stream_headline(StreamHeadlineOptions {
                show_title: false,
                show_category: false,
                live: false,
                ..base
            }),
            "Offline"
        );
        assert_eq!(
            format_stream_headline(StreamHeadlineOptions {
                title: "",
                game_name: "",
                ..base
            }),
            "Untitled stream"
        );
        assert_eq!(
            format_stream_headline(StreamHeadlineOptions {
                title: "",
                game_name: "",
                show_title: false,
                ..base
            }),
            ""
        );
    }

    #[test]
    fn formats_stream_uptime() {
        assert_eq!(format_stream_uptime(0), "0s");
        assert_eq!(format_stream_uptime(59_999), "59s");
        assert_eq!(format_stream_uptime(60_000), "1m");
        assert_eq!(format_stream_uptime(3_599_000), "59m");
        assert_eq!(format_stream_uptime(3_600_000), "1h 0m");
        assert_eq!(
            format_stream_uptime((5 * 3600 + 7 * 60 + 30) * 1000),
            "5h 7m"
        );
        assert_eq!(format_stream_uptime(86_400_000), "1d 0h");
        assert_eq!(
            format_stream_uptime((2 * 86_400 + 3 * 3600 + 59 * 60) * 1000),
            "2d 3h"
        );
        assert_eq!(format_stream_uptime(-5_000), "0s");
    }
}
