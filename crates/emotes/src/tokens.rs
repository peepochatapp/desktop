use std::ops::Range;
use std::sync::LazyLock;

use peepochat_model::{BodyToken, ChatGif, Emote};
use regex::Regex;

static MESSAGE_URL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"https?://\S+").expect("valid URL regex"));

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageUrlMatch {
    pub url: String,
    pub range: Range<usize>,
}

pub fn find_message_urls(text: &str) -> Vec<MessageUrlMatch> {
    if !text.contains("://") {
        return Vec::new();
    }
    MESSAGE_URL_RE
        .find_iter(text)
        .map(|matched| MessageUrlMatch {
            url: matched.as_str().to_string(),
            range: matched.start()..matched.end(),
        })
        .collect()
}

fn is_ascii_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn next_chat_mention(bytes: &[u8], mut index: usize) -> Option<Range<usize>> {
    while index < bytes.len() {
        if bytes[index] == b'@' {
            let preceded_by_word = index > 0 && is_ascii_word_byte(bytes[index - 1]);
            if !preceded_by_word {
                let mut end = index + 1;
                while end < bytes.len() && is_ascii_word_byte(bytes[end]) {
                    end += 1;
                }
                if end > index + 1 {
                    return Some(index..end);
                }
            }
        }
        index += 1;
    }
    None
}

pub fn match_chat_mentions(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut mentions = Vec::new();
    let mut index = 0;

    while let Some(range) = next_chat_mention(bytes, index) {
        index = range.end;
        mentions.push(range);
    }

    mentions
}

pub fn text_has_chat_mention(text: &str) -> bool {
    next_chat_mention(text.as_bytes(), 0).is_some()
}

enum MessageBodySpan<'a> {
    Emote {
        start: usize,
        consumed_end: usize,
        emote: &'a Emote,
    },
    Gif {
        start: usize,
        consumed_end: usize,
        gif: &'a ChatGif,
    },
}

impl MessageBodySpan<'_> {
    fn start(&self) -> usize {
        match self {
            MessageBodySpan::Emote { start, .. } | MessageBodySpan::Gif { start, .. } => *start,
        }
    }

    fn consumed_end(&self) -> usize {
        match self {
            MessageBodySpan::Emote { consumed_end, .. }
            | MessageBodySpan::Gif { consumed_end, .. } => *consumed_end,
        }
    }
}

fn is_valid_span(text: &str, start: usize, end: usize) -> bool {
    start < end && end <= text.len() && text.is_char_boundary(start) && text.is_char_boundary(end)
}

fn collect_message_body_spans<'a>(
    text: &str,
    emotes: &'a [Emote],
    gifs: &'a [ChatGif],
) -> Vec<MessageBodySpan<'a>> {
    let mut spans = Vec::with_capacity(gifs.len() + emotes.len());

    for gif in gifs {
        let start = gif.range.start;
        let consumed_end = gif.range.end;
        if is_valid_span(text, start, consumed_end) {
            spans.push(MessageBodySpan::Gif {
                start,
                consumed_end,
                gif,
            });
        }
    }

    for emote in emotes {
        let start = emote.range.start;
        let consumed_end = emote.consumed_end();
        if is_valid_span(text, start, consumed_end) {
            spans.push(MessageBodySpan::Emote {
                start,
                consumed_end,
                emote,
            });
        }
    }

    spans.sort_by_key(MessageBodySpan::start);

    let mut visible = Vec::with_capacity(spans.len());
    let mut last_end = 0;
    for span in spans {
        if span.start() < last_end {
            continue;
        }
        last_end = span.consumed_end();
        visible.push(span);
    }

    visible
}

fn push_plain_text_tokens(tokens: &mut Vec<BodyToken>, text: &str, segment_start: usize) {
    let bytes = text.as_bytes();
    let mut last_index = 0;

    while let Some(mention) = next_chat_mention(bytes, last_index) {
        if mention.start > last_index {
            tokens.push(BodyToken::Text(
                (segment_start + last_index)..(segment_start + mention.start),
            ));
        }

        tokens.push(BodyToken::Mention(
            (segment_start + mention.start)..(segment_start + mention.end),
        ));
        last_index = mention.end;
    }

    if last_index < text.len() {
        tokens.push(BodyToken::Text(
            (segment_start + last_index)..(segment_start + text.len()),
        ));
    }
}

fn push_text_tokens(tokens: &mut Vec<BodyToken>, text: &str, segment_start: usize) {
    if text.is_empty() {
        return;
    }

    if !text.contains("://") {
        push_plain_text_tokens(tokens, text, segment_start);
        return;
    }

    let mut last_idx = 0;
    let mut found_url = false;
    for matched in MESSAGE_URL_RE.find_iter(text) {
        found_url = true;
        if matched.start() > last_idx {
            push_plain_text_tokens(
                tokens,
                &text[last_idx..matched.start()],
                segment_start + last_idx,
            );
        }

        tokens.push(BodyToken::Url {
            range: (segment_start + matched.start())..(segment_start + matched.end()),
            url: matched.as_str().to_string(),
        });
        last_idx = matched.end();
    }

    if !found_url {
        push_plain_text_tokens(tokens, text, segment_start);
        return;
    }

    if last_idx < text.len() {
        push_plain_text_tokens(tokens, &text[last_idx..], segment_start + last_idx);
    }
}

pub fn tokenize_body(text: &str, emotes: &[Emote], gifs: &[ChatGif]) -> Vec<BodyToken> {
    let mut tokens = Vec::new();
    if emotes.is_empty() && gifs.is_empty() {
        push_text_tokens(&mut tokens, text, 0);
        tokens.shrink_to_fit();
        return tokens;
    }

    let spans = collect_message_body_spans(text, emotes, gifs);

    if spans.is_empty() {
        push_text_tokens(&mut tokens, text, 0);
        tokens.shrink_to_fit();
        return tokens;
    }

    let mut last_idx = 0;
    for span in spans {
        let span_start = span.start();
        let span_end = span.consumed_end();

        if span_start > last_idx {
            push_text_tokens(&mut tokens, &text[last_idx..span_start], last_idx);
        }

        match span {
            MessageBodySpan::Gif { gif, .. } => {
                tokens.push(BodyToken::Gif(Box::new(gif.clone())))
            }
            MessageBodySpan::Emote { emote, .. } => {
                tokens.push(BodyToken::Emote(Box::new(emote.clone())))
            }
        }

        last_idx = span_end;
    }

    if last_idx < text.len() {
        push_text_tokens(&mut tokens, &text[last_idx..], last_idx);
    }

    tokens.shrink_to_fit();
    tokens
}

#[cfg(test)]
mod tests {
    use peepochat_model::{EmoteImage, EmoteProvider};
    use pretty_assertions::assert_eq;

    use super::*;

    fn emote_at(text: &str, code: &str, from: usize) -> Emote {
        let rel = text[from..].find(code).expect("code present");
        let start = from + rel;
        Emote {
            id: code.to_string(),
            code: code.to_string(),
            provider: EmoteProvider::SevenTv,
            image: EmoteImage::single(format!("https://example.test/{code}")),
            range: start..(start + code.len()),
            cheermote: None,
            overlays: Vec::new(),
        }
    }

    fn render(text: &str, tokens: &[BodyToken]) -> Vec<String> {
        tokens
            .iter()
            .map(|token| match token {
                BodyToken::Emote(emote) => format!("emote:{}", emote.code),
                BodyToken::Gif(gif) => format!("gif:{}", gif.id),
                BodyToken::Url { url, .. } => format!("url:{url}"),
                BodyToken::Mention(range) => format!("mention:{}", &text[range.clone()]),
                BodyToken::Text(range) => format!("text:{}", &text[range.clone()]),
            })
            .collect()
    }

    #[test]
    fn mentions_find_every_mention_with_byte_range() {
        let text = "@alice hi @Bob_2, and @carol!";
        let found: Vec<(&str, Range<usize>)> = match_chat_mentions(text)
            .into_iter()
            .map(|r| (&text[r.clone()], r))
            .collect();
        assert_eq!(
            found,
            vec![("@alice", 0..6), ("@Bob_2", 10..16), ("@carol", 22..28)]
        );
    }

    #[test]
    fn mentions_ignore_at_preceded_by_word_char() {
        assert!(match_chat_mentions("mail me at user@example.com").is_empty());
        assert!(match_chat_mentions("x_@nope").is_empty());
    }

    #[test]
    fn mentions_allow_punctuation_and_repeated_at() {
        let text = "(@alice) @@bob";
        let found: Vec<(&str, usize)> = match_chat_mentions(text)
            .into_iter()
            .map(|r| (&text[r.clone()], r.start))
            .collect();
        assert_eq!(found, vec![("@alice", 1), ("@bob", 10)]);
    }

    #[test]
    fn mentions_ignore_bare_at_and_non_ascii_names() {
        assert!(match_chat_mentions("@ @ @日本").is_empty());
    }

    #[test]
    fn mentions_allow_non_ascii_prefix_before_at() {
        let text = "日本@alice";
        let found = match_chat_mentions(text);
        assert_eq!(found, vec![6..12]);
        assert_eq!(&text[found[0].clone()], "@alice");
    }

    #[test]
    fn text_has_chat_mention_stable_across_calls() {
        assert!(text_has_chat_mention("hey @alice"));
        assert!(text_has_chat_mention("hey @alice"));
        assert!(text_has_chat_mention("@a"));
        assert!(!text_has_chat_mention("no mention"));
        assert!(!text_has_chat_mention("a@b"));
    }

    #[test]
    fn tokenize_body_returns_empty_for_empty_text() {
        assert_eq!(tokenize_body("", &[], &[]), vec![]);
    }

    #[test]
    fn tokenize_body_splits_plain_text_into_text_and_mentions() {
        let text = "hi @alice and @bob";
        let tokens = tokenize_body(text, &[], &[]);
        assert_eq!(
            render(text, &tokens),
            vec!["text:hi ", "mention:@alice", "text: and ", "mention:@bob"]
        );
    }

    #[test]
    fn tokenize_body_extracts_urls_and_ignores_at_inside_urls() {
        let text = "see https://x.test/@bob ok @carol";
        let tokens = tokenize_body(text, &[], &[]);
        assert_eq!(
            render(text, &tokens),
            vec![
                "text:see ",
                "url:https://x.test/@bob",
                "text: ok ",
                "mention:@carol"
            ]
        );
    }

    #[test]
    fn tokenize_body_interleaves_emotes_urls_mentions_in_order() {
        let text = "Kappa @alice https://a.test Kappa end";
        let emotes = vec![emote_at(text, "Kappa", 1), emote_at(text, "Kappa", 0)];
        let tokens = tokenize_body(text, &emotes, &[]);

        assert_eq!(
            render(text, &tokens),
            vec![
                "emote:Kappa",
                "text: ",
                "mention:@alice",
                "text: ",
                "url:https://a.test",
                "text: ",
                "emote:Kappa",
                "text: end"
            ]
        );

        let last_text = tokens
            .iter()
            .rev()
            .find_map(|token| match token {
                BodyToken::Text(range) => Some(range.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(last_text, (text.len() - 4)..text.len());
    }

    #[test]
    fn tokenize_body_skips_overlapping_emotes_and_consumes_zero_width_overlays() {
        let text = "PogU RainTime tail";
        let mut base = emote_at(text, "PogU", 0);
        let overlay = emote_at(text, "RainTime", 0);
        base.overlays.push(overlay);

        let mut overlapping = emote_at(text, "PogU", 0);
        overlapping.id = "dup".to_string();
        overlapping.code = "dup".to_string();

        let tokens = tokenize_body(text, &[base, overlapping], &[]);
        assert_eq!(render(text, &tokens), vec!["emote:PogU", "text: tail"]);
    }

    #[test]
    fn tokenize_body_places_gifs_alongside_emotes_by_position() {
        let text = "Kappa gifcode after";
        let gif = ChatGif {
            id: "g1".to_string(),
            url: "https://example.test/g1.gif".to_string(),
            range: 6..13,
        };
        let tokens = tokenize_body(text, &[emote_at(text, "Kappa", 0)], &[gif]);
        assert_eq!(
            render(text, &tokens),
            vec!["emote:Kappa", "text: ", "gif:g1", "text: after"]
        );
    }

    #[test]
    fn tokenize_body_handles_multibyte_utf8_around_emotes() {
        let text = "😀 Kappa ✨";
        let tokens = tokenize_body(text, &[emote_at(text, "Kappa", 0)], &[]);
        assert_eq!(
            render(text, &tokens),
            vec!["text:😀 ", "emote:Kappa", "text: ✨"]
        );
    }

    #[test]
    fn tokenize_body_never_panics_on_malformed_ranges() {
        let text = "😀 Kappa";
        let bad_mid_char = Emote {
            id: "bad1".to_string(),
            code: "x".to_string(),
            provider: EmoteProvider::Twitch,
            image: EmoteImage::single("https://example.test/x"),
            range: 1..3,
            cheermote: None,
            overlays: Vec::new(),
        };
        let bad_oob = Emote {
            id: "bad2".to_string(),
            code: "y".to_string(),
            provider: EmoteProvider::Twitch,
            image: EmoteImage::single("https://example.test/y"),
            range: 5..999,
            cheermote: None,
            overlays: Vec::new(),
        };
        let bad_reversed = Emote {
            id: "bad3".to_string(),
            code: "z".to_string(),
            provider: EmoteProvider::Twitch,
            image: EmoteImage::single("https://example.test/z"),
            range: std::ops::Range { start: 8, end: 5 },
            cheermote: None,
            overlays: Vec::new(),
        };

        let tokens = tokenize_body(text, &[bad_mid_char, bad_oob, bad_reversed], &[]);
        assert_eq!(render(text, &tokens), vec!["text:😀 Kappa"]);
    }
}
