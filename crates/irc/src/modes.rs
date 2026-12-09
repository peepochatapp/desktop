use peepochat_model::{ChatModes, ChatModesPatch};

pub const DEFAULT_SLOW_MODE_SECONDS: u64 = 30;
pub const DEFAULT_FOLLOWERS_ONLY_MINUTES: u64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DurationOption {
    pub value: u64,
    pub label: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormattedDurationOption {
    pub value: String,
    pub label: String,
}

pub const FOLLOWERS_ONLY_DURATION_OPTIONS: [DurationOption; 8] = [
    DurationOption {
        value: 0,
        label: "0 minutes",
    },
    DurationOption {
        value: 10,
        label: "10 minutes",
    },
    DurationOption {
        value: 30,
        label: "30 minutes",
    },
    DurationOption {
        value: 60,
        label: "1 hour",
    },
    DurationOption {
        value: 1440,
        label: "1 day",
    },
    DurationOption {
        value: 10080,
        label: "1 week",
    },
    DurationOption {
        value: 43200,
        label: "1 month",
    },
    DurationOption {
        value: 129600,
        label: "3 months",
    },
];

pub const SLOW_MODE_DURATION_OPTIONS: [DurationOption; 7] = [
    DurationOption {
        value: 3,
        label: "3 seconds",
    },
    DurationOption {
        value: 5,
        label: "5 seconds",
    },
    DurationOption {
        value: 10,
        label: "10 seconds",
    },
    DurationOption {
        value: 20,
        label: "20 seconds",
    },
    DurationOption {
        value: 30,
        label: "30 seconds",
    },
    DurationOption {
        value: 60,
        label: "1 minute",
    },
    DurationOption {
        value: 120,
        label: "2 minutes",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatModesVisibility {
    Always,
    WhenPermitted,
    Hidden,
}

pub fn merge_chat_modes(current: Option<ChatModes>, patch: &ChatModesPatch) -> ChatModes {
    let mut modes = current.unwrap_or_default();
    modes.apply(patch);
    modes
}

pub fn should_show_chat_modes_menu(visibility: ChatModesVisibility, can_manage: bool) -> bool {
    match visibility {
        ChatModesVisibility::Hidden => false,
        ChatModesVisibility::WhenPermitted => can_manage,
        ChatModesVisibility::Always => true,
    }
}

pub fn has_any_chat_mode_enabled(modes: &ChatModes) -> bool {
    modes.emote_only
        || modes.subscribers_only
        || modes.followers_only
        || modes.slow_mode
        || modes.unique_mode
}

pub fn format_followers_only_duration(minutes: u64) -> String {
    match minutes {
        0 => "0 minutes".to_owned(),
        60 => "1 hour".to_owned(),
        1440 => "1 day".to_owned(),
        10080 => "1 week".to_owned(),
        43200 => "1 month".to_owned(),
        129600 => "3 months".to_owned(),
        _ if minutes.is_multiple_of(1440) => {
            let days = minutes / 1440;
            format!("{days} day{}", if days == 1 { "" } else { "s" })
        }
        _ if minutes.is_multiple_of(60) => {
            let hours = minutes / 60;
            format!("{hours} hour{}", if hours == 1 { "" } else { "s" })
        }
        _ => format!("{minutes} minute{}", if minutes == 1 { "" } else { "s" }),
    }
}

pub fn format_slow_mode_duration(seconds: u64) -> String {
    match seconds {
        60 => "1 minute".to_owned(),
        120 => "2 minutes".to_owned(),
        _ if seconds > 0 && seconds.is_multiple_of(60) => {
            let minutes = seconds / 60;
            format!("{minutes} minute{}", if minutes == 1 { "" } else { "s" })
        }
        0 => "0 minutes".to_owned(),
        _ => format!("{seconds} second{}", if seconds == 1 { "" } else { "s" }),
    }
}

pub(crate) fn join_english_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [first, second] => format!("{first} and {second}"),
        [init @ .., last] => format!("{}, and {last}", init.join(", ")),
    }
}

pub fn format_chat_modes_notice(modes: &ChatModes) -> Option<String> {
    let mut parts = Vec::new();

    if modes.emote_only {
        parts.push("emote-only mode".to_owned());
    }
    if modes.subscribers_only {
        parts.push("subscribers-only mode".to_owned());
    }
    if modes.followers_only {
        if modes.followers_only_minutes > 0 {
            parts.push(format!(
                "followers-only mode ({})",
                format_followers_only_duration(modes.followers_only_minutes)
            ));
        } else {
            parts.push("followers-only mode".to_owned());
        }
    }
    if modes.slow_mode {
        parts.push(format!(
            "slow mode ({})",
            format_slow_mode_duration(modes.slow_mode_seconds)
        ));
    }
    if modes.unique_mode {
        parts.push("unique chat mode".to_owned());
    }

    if parts.is_empty() {
        return None;
    }

    Some(format!("This room is in {}.", join_english_list(&parts)))
}

pub fn duration_options_with_current(
    options: &[DurationOption],
    current: u64,
    format_label: fn(u64) -> String,
) -> Vec<FormattedDurationOption> {
    let mapped: Vec<FormattedDurationOption> = options
        .iter()
        .map(|option| FormattedDurationOption {
            value: option.value.to_string(),
            label: option.label.to_owned(),
        })
        .collect();

    if options.iter().any(|option| option.value == current) {
        return mapped;
    }

    let mut result = Vec::with_capacity(mapped.len() + 1);
    result.push(FormattedDurationOption {
        value: current.to_string(),
        label: format_label(current),
    });
    result.extend(mapped);
    result
}

#[cfg(test)]
mod tests {
    use peepochat_model::{ChatModes, ChatModesPatch};
    use pretty_assertions::assert_eq;

    use super::{
        ChatModesVisibility, FOLLOWERS_ONLY_DURATION_OPTIONS, FormattedDurationOption,
        SLOW_MODE_DURATION_OPTIONS, duration_options_with_current, format_chat_modes_notice,
        format_followers_only_duration, format_slow_mode_duration, has_any_chat_mode_enabled,
        merge_chat_modes, should_show_chat_modes_menu,
    };

    #[test]
    fn merge_chat_modes_applies_patch_over_defaults_and_preserves_unpatched() {
        let merged = merge_chat_modes(
            None,
            &ChatModesPatch {
                slow_mode: Some(true),
                slow_mode_seconds: Some(5),
                ..Default::default()
            },
        );
        assert_eq!(
            merged,
            ChatModes {
                slow_mode: true,
                slow_mode_seconds: 5,
                ..Default::default()
            }
        );

        let current = ChatModes {
            emote_only: true,
            followers_only: true,
            ..Default::default()
        };
        let next = merge_chat_modes(
            Some(current),
            &ChatModesPatch {
                emote_only: Some(false),
                ..Default::default()
            },
        );
        assert_eq!(
            next,
            ChatModes {
                followers_only: true,
                ..Default::default()
            }
        );
        assert!(current.emote_only);
    }

    #[test]
    fn should_show_chat_modes_menu_respects_visibility() {
        assert!(should_show_chat_modes_menu(
            ChatModesVisibility::Always,
            false
        ));
        assert!(!should_show_chat_modes_menu(
            ChatModesVisibility::Hidden,
            true
        ));
        assert!(should_show_chat_modes_menu(
            ChatModesVisibility::WhenPermitted,
            true
        ));
        assert!(!should_show_chat_modes_menu(
            ChatModesVisibility::WhenPermitted,
            false
        ));
    }

    #[test]
    fn has_any_chat_mode_enabled_ignores_durations_when_off() {
        assert!(!has_any_chat_mode_enabled(&ChatModes {
            slow_mode_seconds: 30,
            followers_only_minutes: 10,
            ..Default::default()
        }));
        assert!(has_any_chat_mode_enabled(&ChatModes {
            unique_mode: true,
            ..Default::default()
        }));
    }

    #[test]
    fn format_chat_modes_notice_formats_lists() {
        assert_eq!(format_chat_modes_notice(&ChatModes::default()), None);
        assert_eq!(
            format_chat_modes_notice(&ChatModes {
                emote_only: true,
                ..Default::default()
            }),
            Some("This room is in emote-only mode.".to_owned())
        );
        assert_eq!(
            format_chat_modes_notice(&ChatModes {
                emote_only: true,
                unique_mode: true,
                ..Default::default()
            }),
            Some("This room is in emote-only mode and unique chat mode.".to_owned())
        );
        assert_eq!(
            format_chat_modes_notice(&ChatModes {
                emote_only: true,
                subscribers_only: true,
                followers_only: true,
                followers_only_minutes: 0,
                slow_mode: true,
                slow_mode_seconds: 30,
                unique_mode: true,
            }),
            Some(
                "This room is in emote-only mode, subscribers-only mode, followers-only mode, slow mode (30 seconds), and unique chat mode.".to_owned()
            )
        );
        assert_eq!(
            format_chat_modes_notice(&ChatModes {
                followers_only: true,
                followers_only_minutes: 1440,
                ..Default::default()
            }),
            Some("This room is in followers-only mode (1 day).".to_owned())
        );
    }

    #[test]
    fn duration_formatting_matches_cases_and_presets() {
        let follower_cases = [
            (1, "1 minute"),
            (45, "45 minutes"),
            (60, "1 hour"),
            (90, "90 minutes"),
            (120, "2 hours"),
            (2880, "2 days"),
            (4320, "3 days"),
            (10080, "1 week"),
            (129600, "3 months"),
        ];
        for (minutes, expected) in follower_cases {
            assert_eq!(format_followers_only_duration(minutes), expected);
        }

        let slow_cases = [
            (1, "1 second"),
            (45, "45 seconds"),
            (60, "1 minute"),
            (90, "90 seconds"),
            (180, "3 minutes"),
        ];
        for (seconds, expected) in slow_cases {
            assert_eq!(format_slow_mode_duration(seconds), expected);
        }

        for option in FOLLOWERS_ONLY_DURATION_OPTIONS {
            assert_eq!(format_followers_only_duration(option.value), option.label);
        }
        for option in SLOW_MODE_DURATION_OPTIONS {
            assert_eq!(format_slow_mode_duration(option.value), option.label);
        }
    }

    #[test]
    fn duration_options_with_current_handles_presets_and_custom_values() {
        let preset = duration_options_with_current(
            &SLOW_MODE_DURATION_OPTIONS,
            30,
            format_slow_mode_duration,
        );
        assert_eq!(preset.len(), SLOW_MODE_DURATION_OPTIONS.len());
        assert_eq!(
            preset[0],
            FormattedDurationOption {
                value: "3".to_owned(),
                label: "3 seconds".to_owned(),
            }
        );

        let custom = duration_options_with_current(
            &SLOW_MODE_DURATION_OPTIONS,
            45,
            format_slow_mode_duration,
        );
        assert_eq!(
            custom[0],
            FormattedDurationOption {
                value: "45".to_owned(),
                label: "45 seconds".to_owned(),
            }
        );
        assert_eq!(custom.len(), SLOW_MODE_DURATION_OPTIONS.len() + 1);
    }
}
