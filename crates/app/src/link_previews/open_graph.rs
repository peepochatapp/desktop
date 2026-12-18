use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};
use regex::{Captures, Regex};
use reqwest::header::{ACCEPT, CONTENT_TYPE, LOCATION};
use url::Url;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const PLACEHOLDER_RETRY_DELAY: Duration = Duration::from_millis(750);
const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const MAX_VALUE_BYTES: usize = 8 * 1024;
const MAX_TEXT_CHARS: usize = 500;
const HEAD_END: &[u8] = b"</head";
const SITE_NAME_KEY: &str = "og:site_name";
const TITLE_KEYS: &[&str] = &["og:title", "twitter:title", "title"];
const CREATOR_KEYS: &[&str] = &[
    "link:name",
    "music:musician_description",
    "twitter:creator",
    "author",
    "article:author",
];
const DESCRIPTION_KEYS: &[&str] = &["og:description", "twitter:description", "description"];
const IMAGE_KEYS: &[&str] = &[
    "og:image:secure_url",
    "og:image",
    "og:image:url",
    "twitter:image",
    "twitter:image:src",
];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LinkPreview {
    pub title: Option<String>,
    pub creator: Option<String>,
    pub description: Option<String>,
    pub thumbnail: Option<Url>,
}

pub async fn fetch(
    http: &reqwest::Client,
    url: Url,
    allowed: impl Fn(&Url) -> bool,
) -> anyhow::Result<LinkPreview> {
    tokio::time::timeout(REQUEST_TIMEOUT, async {
        let mut page = read(open(http, url.clone(), &allowed).await?).await?;
        if page.is_placeholder() {
            tokio::time::sleep(PLACEHOLDER_RETRY_DELAY).await;
            page = read(open(http, url, &allowed).await?).await?;
            if page.is_placeholder() {
                anyhow::bail!("the page has no details yet");
            }
        }
        Ok(page.preview())
    })
    .await?
}

async fn open(
    http: &reqwest::Client,
    mut url: Url,
    allowed: impl Fn(&Url) -> bool,
) -> anyhow::Result<reqwest::Response> {
    for _ in 0..=MAX_REDIRECTS {
        if !allowed(&url) {
            anyhow::bail!("{} isn't an allowed site", url.host_str().unwrap_or("host"));
        }
        let response = http
            .get(url.clone())
            .header(ACCEPT, "text/html,application/xhtml+xml")
            .send()
            .await?
            .error_for_status()?;
        if !response.status().is_redirection() {
            return Ok(response);
        }
        let location = response
            .headers()
            .get(LOCATION)
            .ok_or_else(|| anyhow::anyhow!("redirect without a location"))?;
        url = url.join(std::str::from_utf8(location.as_bytes())?)?;
    }
    anyhow::bail!("too many redirects")
}

async fn read(mut response: reqwest::Response) -> anyhow::Result<Page> {
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !content_type.contains("html") {
        anyhow::bail!("not a web page");
    }
    let base = response.url().clone();
    let mut bytes = Vec::new();
    let mut in_head = true;
    while let Some(chunk) = response.chunk().await? {
        let unseen = bytes.len().saturating_sub(HEAD_END.len() - 1);
        bytes.extend_from_slice(&chunk);
        if bytes.len() >= MAX_PAGE_BYTES {
            bytes.truncate(MAX_PAGE_BYTES);
            break;
        }
        let head_ended = in_head
            && bytes[unseen..]
                .windows(HEAD_END.len())
                .any(|window| window.eq_ignore_ascii_case(HEAD_END));
        if head_ended {
            in_head = false;
            let page;
            (page, bytes) = parse(bytes, content_type.clone(), base.clone()).await?;
            if page.is_complete() {
                return Ok(page);
            }
        }
    }
    Ok(parse(bytes, content_type, base).await?.0)
}

async fn parse(bytes: Vec<u8>, content_type: String, url: Url) -> anyhow::Result<(Page, Vec<u8>)> {
    Ok(tokio::task::spawn_blocking(move || {
        let page = Page::new(&decode(&bytes, &content_type), url);
        (page, bytes)
    })
    .await?)
}

fn decode(bytes: &[u8], content_type: &str) -> String {
    static CHARSET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)charset\s*=\s*["']?\s*([a-z0-9_:.-]+)"#).expect("valid charset regex")
    });
    let label =
        |text: &str| Encoding::for_label(CHARSET.captures(text)?.get(1)?.as_str().as_bytes());
    let encoding = label(content_type)
        .or_else(|| {
            label(&String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]))
                .filter(|encoding| *encoding != UTF_16LE && *encoding != UTF_16BE)
        })
        .unwrap_or(UTF_8);
    encoding.decode(bytes).0.into_owned()
}

fn metadata(html: &str) -> HashMap<String, String> {
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?is)<!--.*?(?:-->|\z)|<script\b.*?(?:</script|\z)|<style\b.*?(?:</style|\z)",
            r"|<title\b[^>]*>(?<title>[^<]*)",
            r#"|<(?<tag>meta|link)\b(?<attributes>(?:=\s*"[^"]*"|=\s*'[^']*'|[^>])*)>"#,
        ))
        .expect("valid tag regex")
    });
    static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"([^\s"'<>/=]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>][^\s>]*))"#)
            .expect("valid attribute regex")
    });
    let mut values = HashMap::new();
    let mut insert = |key: String, value: &str| {
        if !value.trim().is_empty() {
            values.entry(key).or_insert_with(|| value.to_owned());
        }
    };
    for tag in TAG.captures_iter(html) {
        if let Some(title) = tag.name("title") {
            insert("title".into(), title.as_str());
            continue;
        }
        let (Some(name), Some(attributes)) = (tag.name("tag"), tag.name("attributes")) else {
            continue;
        };
        let (mut key, mut item, mut content) = (None, None, None);
        for attribute in ATTRIBUTE.captures_iter(attributes.as_str()) {
            let value = (2..=4)
                .find_map(|group| attribute.get(group))
                .map_or("", |value| value.as_str());
            match attribute[1].to_ascii_lowercase().as_str() {
                "property" => key = Some(value),
                "name" => key = key.or(Some(value)),
                "itemprop" => item = Some(value),
                "content" => content = Some(value),
                _ => {}
            }
        }
        let Some(content) = content else {
            continue;
        };
        if name.as_str().eq_ignore_ascii_case("link") {
            if item == Some("name") {
                insert("link:name".into(), content);
            }
        } else if let Some(key) = key {
            let key = key.trim().to_ascii_lowercase();
            let known = [TITLE_KEYS, CREATOR_KEYS, DESCRIPTION_KEYS, IMAGE_KEYS]
                .iter()
                .any(|keys| keys.contains(&key.as_str()));
            if known || key == SITE_NAME_KEY {
                insert(key, content);
            }
        }
    }
    values
}

struct Page {
    url: Url,
    values: HashMap<String, String>,
}

impl Page {
    fn new(html: &str, url: Url) -> Self {
        Self {
            url,
            values: metadata(html),
        }
    }

    fn is_complete(&self) -> bool {
        self.values.contains_key("og:title") && self.values.contains_key("og:image")
    }

    fn is_placeholder(&self) -> bool {
        self.url.path() != "/"
            && self
                .values
                .get("og:title")
                .is_some_and(|title| self.values.get(SITE_NAME_KEY) == Some(title))
    }

    fn find<T>(&self, keys: &[&str], read: impl Fn(&str) -> Option<T>) -> Option<T> {
        keys.iter()
            .find_map(|key| self.values.get(*key).and_then(|value| read(value)))
    }

    fn preview(&self) -> LinkPreview {
        let decoded = |value: &str| decode_entities(truncated(value, MAX_VALUE_BYTES));
        LinkPreview {
            title: self.find(TITLE_KEYS, |value| clean_text(&decoded(value))),
            creator: self.find(CREATOR_KEYS, |value| {
                clean_text(&decoded(value)).filter(|text| !text.contains("://"))
            }),
            description: self.find(DESCRIPTION_KEYS, |value| description_text(&decoded(value))),
            thumbnail: self.find(IMAGE_KEYS, |value| {
                (value.len() <= MAX_VALUE_BYTES)
                    .then(|| image_url(&decode_entities(value), &self.url))
                    .flatten()
            }),
        }
    }
}

fn image_url(image: &str, base: &Url) -> Option<Url> {
    let mut url = base.join(image.trim()).ok()?;
    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    (url.scheme() == "https").then_some(url)
}

fn description_text(text: &str) -> Option<String> {
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)</?(?:a|b|br|div|em|i|li|p|span|strong|u|ul)(?:\s[^>]*)?/?>")
            .expect("valid markup regex")
    });
    clean_text(&TAG.replace_all(text, " "))
}

fn is_invisible_format(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}'
    )
}

fn truncated(text: &str, max_bytes: usize) -> &str {
    &text[..text.floor_char_boundary(max_bytes)]
}

fn clean_text(text: &str) -> Option<String> {
    let mut cleaned = String::new();
    let visible: String = text
        .chars()
        .filter(|c| !is_invisible_format(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    for word in visible.split_whitespace() {
        if !cleaned.is_empty() {
            cleaned.push(' ');
        }
        cleaned.push_str(word);
    }
    if let Some((end, _)) = cleaned.char_indices().nth(MAX_TEXT_CHARS) {
        cleaned.truncate(end);
        cleaned.push('…');
    }
    (!cleaned.is_empty()).then_some(cleaned)
}

fn decode_entities(text: &str) -> String {
    decode_entities_once(&decode_entities_once(text))
}

fn decode_entities_once(text: &str) -> String {
    static ENTITY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"&(?:#(\d{1,7})|#[xX]([0-9a-fA-F]{1,6})|([a-zA-Z]+));")
            .expect("valid entity regex")
    });
    ENTITY
        .replace_all(text, |entity: &Captures| {
            let code = match (entity.get(1), entity.get(2)) {
                (Some(decimal), _) => decimal.as_str().parse().ok(),
                (_, Some(hex)) => u32::from_str_radix(hex.as_str(), 16).ok(),
                _ => None,
            };
            let decoded = match entity.get(3).map(|name| name.as_str()) {
                Some("amp") => Some('&'),
                Some("lt") => Some('<'),
                Some("gt") => Some('>'),
                Some("quot") => Some('"'),
                Some("apos") => Some('\''),
                Some("nbsp") => Some(' '),
                Some("ndash") => Some('–'),
                Some("mdash") => Some('—'),
                Some("hellip") => Some('…'),
                Some("lsquo") => Some('‘'),
                Some("rsquo") => Some('’'),
                Some("ldquo") => Some('“'),
                Some("rdquo") => Some('”'),
                Some("middot") => Some('·'),
                Some("bull") => Some('•'),
                _ => code.and_then(char::from_u32),
            };
            decoded.map_or_else(|| entity[0].to_owned(), String::from)
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn parsed(html: &str) -> LinkPreview {
        Page::new(html, Url::parse("https://example.com/videos/1").unwrap()).preview()
    }

    fn image(url: &str) -> Option<Url> {
        Some(Url::parse(url).unwrap())
    }

    #[test]
    fn reads_open_graph_tags() {
        assert_eq!(
            parsed(
                r#"<html><head><title>Ignored</title>
                <META content="  Tom &amp;amp; &quot;Jerry&#x27;s&quot;
                    > show " property="og:title"/>
                <meta property='og:description' content='a &lt;a href="https://b.test"&gt;link&lt;/a&gt;&lt;br&gt;in Vec<T>'>
                <meta property=og:image content=http://i.example.com/a.jpg?b=1&amp;amp;c=2>
                <meta property="og:image" content="https://second.test/b.jpg">
                <link itemprop="name" content="&#x202e;Rick Astley"><meta name="author" content="Other">
                </head>"#
            ),
            LinkPreview {
                title: Some("Tom & \"Jerry's\" > show".into()),
                creator: Some("Rick Astley".into()),
                description: Some("a link in Vec<T>".into()),
                thumbnail: image("https://i.example.com/a.jpg?b=1&c=2"),
            }
        );
    }

    #[test]
    fn falls_back_to_other_tags() {
        let preview = parsed(
            r#"<title lang="en">Page &ndash; Site</title><meta property="og:title" content=" ">
            <meta name="description" content="About"><meta name="twitter:image" content="/a.png">
            <meta property="article:author" content="https://example.com/me">"#,
        );
        assert_eq!(
            preview,
            LinkPreview {
                title: Some("Page – Site".into()),
                creator: None,
                description: Some("About".into()),
                thumbnail: image("https://example.com/a.png"),
            }
        );
    }

    #[test]
    fn scripts_comments_and_broken_markup_are_ignored() {
        assert_eq!(
            parsed(
                r#"<script>"<meta property='og:title' content='script'>"</script>
                <style>/*<title>style</title>*/</style>
                <!-- <meta property="og:title" content="comment"> -->
                <meta><meta property="og:title"><meta content="a">
                <meta property="og:image" content="data:image/png;base64,AA=="><script>"#
            ),
            LinkPreview::default()
        );
        assert_eq!(parsed(""), LinkPreview::default());
        let long = clean_text(&"é".repeat(MAX_TEXT_CHARS + 10)).unwrap();
        assert_eq!(long.chars().count(), MAX_TEXT_CHARS + 1);
    }

    #[test]
    fn invisible_characters_are_removed_but_emoji_sequences_survive() {
        let hidden = "\u{200f}\u{200e}\u{61c}\u{200b}\u{feff}\u{2060}\u{ad}\u{202e}\u{2066}";
        assert_eq!(clean_text(hidden), None);
        assert_eq!(clean_text(&format!("a{hidden}b")).as_deref(), Some("ab"));
        let family = "👨\u{200d}👩\u{200d}👧 ❤\u{fe0f}";
        assert_eq!(clean_text(family).as_deref(), Some(family));
    }

    #[test]
    fn unusual_and_oversized_attributes_are_handled() {
        let preview = parsed(
            "<meta name=author content=Bob's><meta property='og:title' content='a > b'><meta property=\"og:description\" content=\"it's\">",
        );
        assert_eq!(preview.creator.as_deref(), Some("Bob's"));
        assert_eq!(preview.title.as_deref(), Some("a > b"));
        assert_eq!(preview.description.as_deref(), Some("it's"));

        let long = "é".repeat(MAX_VALUE_BYTES);
        let preview = parsed(&format!(
            "<meta property=og:title content={long}><meta property=og:image content=/{long}><meta name=unknown content=a>"
        ));
        assert_eq!(preview.title.unwrap().chars().count(), MAX_TEXT_CHARS + 1);
        assert_eq!(preview.thumbnail, None);
        assert!(metadata("<meta name=unknown content=a>").is_empty());
    }

    #[test]
    fn declared_charsets_are_respected() {
        let html = b"<meta charset=\"shift_jis\"><title>\x93\xfa\x96\x7b</title>";
        assert_eq!(
            parsed(&decode(html, "text/html")).title.as_deref(),
            Some("日本")
        );
        let html = b"<title>caf\xe9</title>";
        assert_eq!(
            decode(html, "text/html; charset=iso-8859-1"),
            "<title>café</title>"
        );
        assert_eq!(decode("é".as_bytes(), "text/html"), "é");
        let html = "<meta charset=utf-16><title>é</title>";
        assert_eq!(decode(html.as_bytes(), "text/html"), html);
    }

    async fn serve(responses: Vec<String>) -> (Url, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let hit = counter.fetch_add(1, Ordering::SeqCst);
                let response = &responses[hit.min(responses.len() - 1)];
                let mut request = [0; 4096];
                let _ = client.read(&mut request).await;
                let _ = client.write_all(response.as_bytes()).await;
            }
        });
        (Url::parse(&url).unwrap(), hits)
    }

    fn page(status: &str, content_type: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn redirect(to: &str) -> String {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn fetch_reads_pages_and_rejects_everything_else() {
        let html = "text/html; charset=utf-8";
        let late =
            r#"<head><title>Site</title></head><body><meta property="og:title" content="hi">"#;
        for (response, expected) in [
            (page("200 OK", html, "<title>hi</title>"), Some("hi")),
            (page("200 OK", html, late), Some("hi")),
            (page("404 Not Found", html, "<title>hi</title>"), None),
            (page("200 OK", "image/png", "<title>hi</title>"), None),
        ] {
            let (url, _) = serve(vec![response]).await;
            let preview = fetch(&client(), url, |_| true).await;
            assert_eq!(
                preview.ok().and_then(|preview| preview.title).as_deref(),
                expected
            );
        }
    }

    #[tokio::test]
    async fn placeholder_pages_are_retried_once() {
        let html = |title: &str| {
            let body = format!(
                "<meta property=og:site_name content=Site><meta property=og:title content={title}></head>"
            );
            page("200 OK", "text/html", &body)
        };
        let (url, hits) = serve(vec![html("Site"), html("Clip")]).await;
        let clip = url.join("/clip").unwrap();
        let preview = fetch(&client(), clip, |_| true).await.unwrap();
        assert_eq!(preview.title.as_deref(), Some("Clip"));
        assert_eq!(hits.load(Ordering::SeqCst), 2);

        let (url, hits) = serve(vec![html("Site")]).await;
        assert!(
            fetch(&client(), url.join("/clip").unwrap(), |_| true)
                .await
                .is_err()
        );
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert!(fetch(&client(), url, |_| true).await.is_ok());
        assert_eq!(hits.load(Ordering::SeqCst), 3);

        let (url, hits) = serve(vec![html("Site"), html("Clip")]).await;
        let checks = AtomicUsize::new(0);
        let once = |_: &Url| checks.fetch_add(1, Ordering::SeqCst) == 0;
        let revoked = fetch(&client(), url.join("/clip").unwrap(), once).await;
        assert!(revoked.is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn redirects_never_reach_hosts_that_are_not_allowed() {
        let html = page("200 OK", "text/html", "<title>hi</title>");
        let (target, target_hits) = serve(vec![html]).await;
        let (start, start_hits) = serve(vec![redirect(target.as_str())]).await;

        let blocked = target.clone();
        let result = fetch(&client(), start.clone(), move |url| *url != blocked).await;
        assert!(result.is_err());
        assert_eq!(start_hits.load(Ordering::SeqCst), 1);
        assert_eq!(target_hits.load(Ordering::SeqCst), 0);

        let preview = fetch(&client(), start.clone(), |_| true).await.unwrap();
        assert_eq!(preview.title.as_deref(), Some("hi"));
        assert!(fetch(&client(), start, |_| false).await.is_err());
        assert_eq!(start_hits.load(Ordering::SeqCst), 2);

        let (looping, hits) = serve(vec![redirect("/")]).await;
        assert!(fetch(&client(), looping, |_| true).await.is_err());
        assert_eq!(hits.load(Ordering::SeqCst), MAX_REDIRECTS + 1);
    }
}
