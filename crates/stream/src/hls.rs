use std::collections::HashMap;

use chrono::{DateTime, Utc};
use url::Url;

use crate::StreamError;

#[derive(Debug, Clone, PartialEq)]
pub struct StreamQuality {
    pub name: String,
    pub group_id: String,
    pub resolution: Option<(u32, u32)>,
    pub frame_rate: Option<f32>,
    pub bandwidth: u64,
    pub codecs: Option<String>,
    pub audio_only: bool,
    pub url: String,
}

impl StreamQuality {
    pub fn display_label(&self) -> String {
        if self.audio_only {
            return "Audio Only".to_owned();
        }
        if !self.name.is_empty() {
            return self.name.clone();
        }
        if let Some((_, h)) = self.resolution {
            if let Some(fps) = self.frame_rate
                && fps >= 45.0
            {
                return format!("{h}p{}", fps.round() as u32);
            }
            return format!("{h}p");
        }
        self.group_id.clone()
    }

    pub fn height(&self) -> u32 {
        self.resolution.map_or(0, |(_, h)| h)
    }

    pub fn is_source(&self) -> bool {
        self.group_id.eq_ignore_ascii_case("chunked")
            || self.name.to_ascii_lowercase().contains("source")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaSegment {
    pub sequence: u64,
    pub duration: f64,
    pub url: String,
    pub title: String,
    pub is_ad: bool,
    pub program_date_time: Option<DateTime<Utc>>,
    pub map_uri: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefetchSegment {
    pub sequence: u64,
    pub url: String,
    pub map_uri: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MediaPlaylist {
    pub target_duration: f64,
    pub media_sequence: u64,
    pub is_endlist: bool,
    pub has_ad_daterange: bool,
    pub segments: Vec<MediaSegment>,
    pub prefetch_segments: Vec<PrefetchSegment>,
    pub latest_program_date_time: Option<DateTime<Utc>>,
}

impl MediaPlaylist {
    pub fn has_ads(&self) -> bool {
        self.has_ad_daterange || self.segments.iter().any(|s| s.is_ad)
    }
}

pub fn parse_master_playlist(
    body: &str,
    base_url: Option<&Url>,
) -> Result<Vec<StreamQuality>, StreamError> {
    let mut media_names: HashMap<String, (String, bool)> = HashMap::new();
    let mut qualities = Vec::new();
    let mut lines = body.lines().map(str::trim).peekable();

    while let Some(line) = lines.next() {
        if line.is_empty() {
            continue;
        }
        if let Some(attrs_raw) = line.strip_prefix("#EXT-X-MEDIA:") {
            let attrs = parse_attributes(attrs_raw);
            if let Some(group_id) = attrs.get("GROUP-ID") {
                let name = attrs
                    .get("NAME")
                    .cloned()
                    .unwrap_or_else(|| group_id.clone());
                let audio_only = group_id.eq_ignore_ascii_case("audio_only")
                    || attrs
                        .get("TYPE")
                        .is_some_and(|t| t.eq_ignore_ascii_case("AUDIO"))
                        && name.eq_ignore_ascii_case("audio_only");
                media_names.insert(group_id.clone(), (name, audio_only));
            }
            continue;
        }
        if let Some(attrs_raw) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let attrs = parse_attributes(attrs_raw);
            let mut next_url = None;
            while let Some(&candidate) = lines.peek() {
                lines.next();
                if candidate.is_empty() || candidate.starts_with('#') {
                    continue;
                }
                next_url = Some(resolve_url(candidate, base_url)?);
                break;
            }
            let Some(url) = next_url else {
                continue;
            };

            let group_id = attrs
                .get("VIDEO")
                .or_else(|| attrs.get("AUDIO"))
                .cloned()
                .unwrap_or_default();
            let (mapped_name, mapped_audio_only) = media_names
                .get(&group_id)
                .cloned()
                .unwrap_or_else(|| (group_id.clone(), false));
            let resolution = attrs.get("RESOLUTION").and_then(|v| parse_resolution(v));
            let frame_rate = attrs.get("FRAME-RATE").and_then(|v| v.parse::<f32>().ok());
            let bandwidth = attrs
                .get("BANDWIDTH")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            let codecs = attrs.get("CODECS").cloned();
            let audio_only = mapped_audio_only
                || group_id.eq_ignore_ascii_case("audio_only")
                || (resolution.is_none()
                    && codecs.as_deref().is_some_and(|c| {
                        !c.contains("avc") && !c.contains("hev") && !c.contains("av01")
                    }));

            let name = if audio_only {
                "Audio Only".to_owned()
            } else if !mapped_name.is_empty() {
                mapped_name
            } else if let Some((_, h)) = resolution {
                if let Some(fps) = frame_rate
                    && fps >= 45.0
                {
                    format!("{h}p{}", fps.round() as u32)
                } else {
                    format!("{h}p")
                }
            } else {
                format!("{}k", bandwidth / 1000)
            };

            qualities.push(StreamQuality {
                name,
                group_id,
                resolution,
                frame_rate,
                bandwidth,
                codecs,
                audio_only,
                url,
            });
        }
    }

    if qualities.is_empty() {
        return Err(StreamError::NoVariants);
    }

    qualities.sort_by(|a, b| {
        a.audio_only
            .cmp(&b.audio_only)
            .then_with(|| b.is_source().cmp(&a.is_source()))
            .then_with(|| b.height().cmp(&a.height()))
            .then_with(|| b.bandwidth.cmp(&a.bandwidth))
    });

    Ok(qualities)
}

pub fn parse_media_playlist(
    body: &str,
    base_url: Option<&Url>,
) -> Result<MediaPlaylist, StreamError> {
    let mut playlist = MediaPlaylist {
        target_duration: 2.0,
        ..Default::default()
    };

    let mut next_sequence: u64 = 0;
    let mut pending_extinf: Option<(f64, String)> = None;
    let mut pending_pdt: Option<DateTime<Utc>> = None;
    let mut current_map_uri: Option<String> = None;
    let mut last_live_map_uri: Option<String> = None;
    let mut active_ad_daterange = false;

    for raw_line in body.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(val) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            if let Ok(secs) = val.trim().parse::<f64>()
                && secs.is_finite()
                && secs > 0.0
            {
                playlist.target_duration = secs;
            }
            continue;
        }
        if let Some(val) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            if let Ok(seq) = val.trim().parse::<u64>() {
                playlist.media_sequence = seq;
                next_sequence = seq;
            }
            continue;
        }
        if line == "#EXT-X-ENDLIST" {
            playlist.is_endlist = true;
            continue;
        }
        if let Some(val) = line.strip_prefix("#EXT-X-PROGRAM-DATE-TIME:") {
            if let Ok(dt) = DateTime::parse_from_rfc3339(val.trim()) {
                let utc = dt.with_timezone(&Utc);
                pending_pdt = Some(utc);
                playlist.latest_program_date_time = Some(utc);
            }
            continue;
        }
        if let Some(attrs_raw) = line.strip_prefix("#EXT-X-DATERANGE:") {
            let attrs = parse_attributes(attrs_raw);
            let is_stitched_ad = attrs
                .get("CLASS")
                .is_some_and(|c| c.eq_ignore_ascii_case("twitch-stitched-ad"))
                || attrs.contains_key("SCTE35-OUT")
                || attrs.keys().any(|k| k.starts_with("X-TV-TWITCH-AD"));
            if is_stitched_ad {
                playlist.has_ad_daterange = true;
                active_ad_daterange = true;
            }
            continue;
        }
        if let Some(attrs_raw) = line.strip_prefix("#EXT-X-MAP:") {
            let attrs = parse_attributes(attrs_raw);
            if let Some(uri) = attrs.get("URI")
                && let Ok(resolved) = resolve_url(uri, base_url)
            {
                current_map_uri = Some(resolved);
            }
            continue;
        }
        if let Some(val) = line.strip_prefix("#EXT-X-TWITCH-PREFETCH:") {
            let trimmed = val.trim();
            if !trimmed.is_empty()
                && let Ok(url) = resolve_url(trimmed, base_url)
            {
                playlist.prefetch_segments.push(PrefetchSegment {
                    sequence: next_sequence,
                    url,
                    map_uri: last_live_map_uri
                        .clone()
                        .or_else(|| current_map_uri.clone()),
                });
                next_sequence = next_sequence.saturating_add(1);
            }
            continue;
        }
        if let Some(val) = line.strip_prefix("#EXTINF:") {
            let (dur_str, title_str) = match val.split_once(',') {
                Some((d, t)) => (d.trim(), t.trim()),
                None => (val.trim(), ""),
            };
            let duration = dur_str.parse::<f64>().unwrap_or(playlist.target_duration);
            pending_extinf = Some((duration, title_str.to_owned()));
            continue;
        }
        if line.starts_with('#') {
            continue;
        }

        if let Some((duration, title)) = pending_extinf.take() {
            let url = resolve_url(line, base_url)?;
            let is_ad = segment_is_ad(&title, &url, active_ad_daterange);
            if !is_ad && title.eq_ignore_ascii_case("live") {
                active_ad_daterange = false;
            }
            if !is_ad && current_map_uri.is_some() {
                last_live_map_uri = current_map_uri.clone();
            }
            playlist.segments.push(MediaSegment {
                sequence: next_sequence,
                duration,
                url,
                title,
                is_ad,
                program_date_time: pending_pdt.take(),
                map_uri: current_map_uri.clone(),
            });
            next_sequence = next_sequence.saturating_add(1);
        }
    }

    Ok(playlist)
}

pub fn select_quality<'a>(
    qualities: &'a [StreamQuality],
    preference: &str,
) -> Option<&'a StreamQuality> {
    if qualities.is_empty() {
        return None;
    }
    let pref = preference.trim().to_ascii_lowercase();
    if pref.is_empty() || pref == "auto" || pref == "best" || pref == "source" || pref == "chunked"
    {
        return qualities
            .iter()
            .find(|q| !q.audio_only)
            .or(qualities.first());
    }
    if pref == "audio_only" || pref == "audio only" || pref == "audio" {
        return qualities.iter().find(|q| q.audio_only).or(qualities.last());
    }
    if pref == "worst" {
        return qualities
            .iter()
            .rev()
            .find(|q| !q.audio_only)
            .or(qualities.last());
    }
    if let Some(exact) = qualities
        .iter()
        .find(|q| q.name.eq_ignore_ascii_case(&pref) || q.group_id.eq_ignore_ascii_case(&pref))
    {
        return Some(exact);
    }
    if let Some(target_height) = parse_target_height(&pref) {
        let wants_high_fps = pref.ends_with("60");
        let video_variants: Vec<&StreamQuality> =
            qualities.iter().filter(|q| !q.audio_only).collect();
        if let Some(exact_height) = video_variants
            .iter()
            .copied()
            .filter(|q| q.height() == target_height)
            .max_by_key(|q| {
                let high_fps = q.frame_rate.is_some_and(|fps| fps >= 45.0);
                (high_fps == wants_high_fps, q.bandwidth)
            })
        {
            return Some(exact_height);
        }
        if let Some(nearest) = video_variants
            .iter()
            .copied()
            .min_by_key(|q| q.height().abs_diff(target_height))
        {
            return Some(nearest);
        }
    }
    qualities
        .iter()
        .find(|q| !q.audio_only)
        .or(qualities.first())
}

fn segment_is_ad(title: &str, url: &str, active_ad_daterange: bool) -> bool {
    let lower_title = title.trim().to_ascii_lowercase();
    if !lower_title.is_empty() && lower_title != "live" {
        return true;
    }
    let lower_url = url.to_ascii_lowercase();
    if lower_url.contains("/stitched/")
        || lower_url.contains("amazon-adsystem")
        || lower_url.contains("twitch-stitched-ad")
    {
        return true;
    }
    active_ad_daterange && lower_title != "live"
}

fn parse_target_height(pref: &str) -> Option<u32> {
    let digits: String = pref.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u32>().ok().filter(|&h| h >= 144)
}

fn parse_resolution(raw: &str) -> Option<(u32, u32)> {
    let (w, h) = raw.split_once('x').or_else(|| raw.split_once('X'))?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

fn resolve_url(raw: &str, base_url: Option<&Url>) -> Result<String, StreamError> {
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return Ok(raw.to_owned());
    }
    if let Some(base) = base_url {
        return base
            .join(raw)
            .map(|u| u.to_string())
            .map_err(|err| StreamError::PlaylistParse(err.to_string()));
    }
    Ok(raw.to_owned())
}

fn parse_attributes(input: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let bytes = input.as_bytes();
    let mut idx = 0;

    while idx < bytes.len() {
        while idx < bytes.len() && (bytes[idx] == b',' || bytes[idx].is_ascii_whitespace()) {
            idx += 1;
        }
        let key_start = idx;
        while idx < bytes.len() && bytes[idx] != b'=' && bytes[idx] != b',' {
            idx += 1;
        }
        if idx >= bytes.len() || bytes[idx] != b'=' {
            break;
        }
        let key = input[key_start..idx].trim().to_ascii_uppercase();
        idx += 1;

        let value = if idx < bytes.len() && bytes[idx] == b'"' {
            idx += 1;
            let val_start = idx;
            while idx < bytes.len() && bytes[idx] != b'"' {
                idx += 1;
            }
            let v = input[val_start..idx].to_owned();
            if idx < bytes.len() && bytes[idx] == b'"' {
                idx += 1;
            }
            v
        } else {
            let val_start = idx;
            while idx < bytes.len() && bytes[idx] != b',' {
                idx += 1;
            }
            input[val_start..idx].trim().to_owned()
        };

        if !key.is_empty() {
            map.insert(key, value);
        }
    }

    map
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_MASTER: &str = r#"#EXTM3U
#EXT-X-TWITCH-INFO:NODE="video-edge-c2c444.iad05",LOW-LATENCY="true"
#EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID="chunked",NAME="1080p60 (source)",AUTOSELECT=YES,DEFAULT=YES
#EXT-X-STREAM-INF:BANDWIDTH=6420000,CODECS="avc1.64002A,mp4a.40.2",RESOLUTION=1920x1080,VIDEO="chunked",FRAME-RATE=60.000
https://video-weaver.iad05.hls.ttvnw.net/v1/playlist/source.m3u8
#EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID="720p60",NAME="720p60",AUTOSELECT=YES,DEFAULT=YES
#EXT-X-STREAM-INF:BANDWIDTH=3400000,CODECS="avc1.4D4020,mp4a.40.2",RESOLUTION=1280x720,VIDEO="720p60",FRAME-RATE=60.000
https://video-weaver.iad05.hls.ttvnw.net/v1/playlist/720p60.m3u8
#EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID="360p30",NAME="360p",AUTOSELECT=YES,DEFAULT=YES
#EXT-X-STREAM-INF:BANDWIDTH=630000,CODECS="avc1.4D401F,mp4a.40.2",RESOLUTION=640x360,VIDEO="360p30",FRAME-RATE=30.000
https://video-weaver.iad05.hls.ttvnw.net/v1/playlist/360p.m3u8
#EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID="audio_only",NAME="audio_only",AUTOSELECT=NO,DEFAULT=NO
#EXT-X-STREAM-INF:BANDWIDTH=128000,CODECS="mp4a.40.2",VIDEO="audio_only"
https://video-weaver.iad05.hls.ttvnw.net/v1/playlist/audio.m3u8
"#;

    const SAMPLE_MEDIA_WITH_PREFETCH_AND_AD: &str = r#"#EXTM3U
#EXT-X-VERSION:3
#EXT-X-TARGETDURATION:2
#EXT-X-MEDIA-SEQUENCE:500
#EXT-X-PROGRAM-DATE-TIME:2026-12-20T20:00:00.000Z
#EXTINF:2.000,live
seg500.ts
#EXT-X-DATERANGE:ID="stitched-ad-1",CLASS="twitch-stitched-ad",START-DATE="2026-12-20T20:00:02.000Z",DURATION=15.0
#EXTINF:2.000,Amazon|123456
https://d2nvs31859zcd8.cloudfront.net/stitched/ad1.ts
#EXT-X-PROGRAM-DATE-TIME:2026-12-20T20:00:04.000Z
#EXTINF:2.000,live
seg502.ts
#EXT-X-TWITCH-PREFETCH:https://video-edge.ttvnw.net/v1/segment/prefetch503.ts
#EXT-X-TWITCH-PREFETCH:https://video-edge.ttvnw.net/v1/segment/prefetch504.ts
"#;

    #[test]
    fn parses_master_playlist_and_selects_qualities() {
        let qualities = parse_master_playlist(SAMPLE_MASTER, None).unwrap();
        assert_eq!(qualities.len(), 4);
        assert_eq!(qualities[0].name, "1080p60 (source)");
        assert!(qualities[0].is_source());
        assert_eq!(qualities[0].resolution, Some((1920, 1080)));
        assert_eq!(qualities[3].name, "Audio Only");
        assert!(qualities[3].audio_only);

        assert_eq!(
            select_quality(&qualities, "auto").unwrap().group_id,
            "chunked"
        );
        assert_eq!(
            select_quality(&qualities, "720p60").unwrap().group_id,
            "720p60"
        );
        assert_eq!(
            select_quality(&qualities, "480p").unwrap().group_id,
            "360p30"
        );
        assert_eq!(
            select_quality(&qualities, "audio_only").unwrap().group_id,
            "audio_only"
        );
    }

    #[test]
    fn parses_media_playlist_with_ads_and_prefetch_segments() {
        let base = Url::parse("https://video-weaver.iad05.hls.ttvnw.net/v1/playlist/").unwrap();
        let playlist =
            parse_media_playlist(SAMPLE_MEDIA_WITH_PREFETCH_AND_AD, Some(&base)).unwrap();
        assert_eq!(playlist.media_sequence, 500);
        assert!(playlist.has_ad_daterange);
        assert!(playlist.has_ads());
        assert_eq!(playlist.segments.len(), 3);
        assert!(!playlist.segments[0].is_ad);
        assert_eq!(
            playlist.segments[0].url,
            "https://video-weaver.iad05.hls.ttvnw.net/v1/playlist/seg500.ts"
        );
        assert!(playlist.segments[1].is_ad);
        assert!(!playlist.segments[2].is_ad);
        assert_eq!(playlist.prefetch_segments.len(), 2);
        assert_eq!(playlist.prefetch_segments[0].sequence, 503);
        assert_eq!(playlist.prefetch_segments[1].sequence, 504);
        assert_eq!(
            playlist.prefetch_segments[0].url,
            "https://video-edge.ttvnw.net/v1/segment/prefetch503.ts"
        );
    }

    #[test]
    fn parses_ext_x_map_init_segments_for_fmp4_playlists() {
        let raw = r#"#EXTM3U
#EXT-X-TARGETDURATION:2
#EXT-X-MEDIA-SEQUENCE:100
#EXT-X-MAP:URI="init-ad.mp4"
#EXTINF:2.000,Amazon|ad
ad100.mp4
#EXT-X-MAP:URI="init-live.mp4"
#EXTINF:2.000,live
live101.mp4
#EXT-X-TWITCH-PREFETCH:prefetch102.mp4
"#;
        let base = Url::parse("https://cdn.example.com/v1/").unwrap();
        let playlist = parse_media_playlist(raw, Some(&base)).unwrap();
        assert_eq!(playlist.segments.len(), 2);
        assert!(playlist.segments[0].is_ad);
        assert_eq!(
            playlist.segments[0].map_uri.as_deref(),
            Some("https://cdn.example.com/v1/init-ad.mp4")
        );
        assert!(!playlist.segments[1].is_ad);
        assert_eq!(
            playlist.segments[1].map_uri.as_deref(),
            Some("https://cdn.example.com/v1/init-live.mp4")
        );
        assert_eq!(
            playlist.prefetch_segments[0].map_uri.as_deref(),
            Some("https://cdn.example.com/v1/init-live.mp4")
        );
    }
}
