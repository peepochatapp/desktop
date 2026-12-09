use crate::util::encode_uri_component;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeoutPreset {
    pub label: &'static str,
    pub seconds: u64,
}

pub const MODERATION_TIMEOUT_PRESETS: &[TimeoutPreset] = &[
    TimeoutPreset {
        label: "30s",
        seconds: 30,
    },
    TimeoutPreset {
        label: "1m",
        seconds: 60,
    },
    TimeoutPreset {
        label: "10m",
        seconds: 600,
    },
    TimeoutPreset {
        label: "1h",
        seconds: 3600,
    },
    TimeoutPreset {
        label: "12h",
        seconds: 43200,
    },
    TimeoutPreset {
        label: "1d",
        seconds: 86400,
    },
    TimeoutPreset {
        label: "7d",
        seconds: 604800,
    },
];

pub const CHATLOGS_URL: &str = "https://logs.rcw.lol";

pub fn twitch_viewer_card_url(channel_login: &str, username: &str) -> String {
    format!(
        "https://www.twitch.tv/popout/{}/viewercard/{}",
        encode_uri_component(channel_login),
        encode_uri_component(username)
    )
}

pub fn twitch_report_user_url(username: &str) -> String {
    format!(
        "https://www.twitch.tv/{}/report",
        encode_uri_component(username)
    )
}

pub fn chatlogs_user_url(channel_login: &str, username: &str) -> String {
    format!(
        "{CHATLOGS_URL}/?channel={}&user={}",
        encode_uri_component(channel_login),
        encode_uri_component(username)
    )
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use url::Url;

    use super::*;

    #[test]
    fn builds_encoded_moderation_tool_urls() {
        assert_eq!(
            twitch_viewer_card_url("streamer", "viewer_1"),
            "https://www.twitch.tv/popout/streamer/viewercard/viewer_1"
        );
        let viewer_url = Url::parse(&twitch_viewer_card_url("a/b", "日本 語")).unwrap();
        assert_eq!(
            viewer_url.path(),
            "/popout/a%2Fb/viewercard/%E6%97%A5%E6%9C%AC%20%E8%AA%9E"
        );

        assert_eq!(
            twitch_report_user_url("viewer_1"),
            "https://www.twitch.tv/viewer_1/report"
        );
        let report_url = Url::parse(&twitch_report_user_url("a/b")).unwrap();
        assert_eq!(report_url.path(), "/a%2Fb/report");

        let logs_url = Url::parse(&chatlogs_user_url("room&x=1", "user#2")).unwrap();
        let params: std::collections::HashMap<_, _> = logs_url.query_pairs().into_owned().collect();
        assert_eq!(params.get("channel").map(String::as_str), Some("room&x=1"));
        assert_eq!(params.get("user").map(String::as_str), Some("user#2"));
        assert_eq!(logs_url.fragment(), None);
    }
}
