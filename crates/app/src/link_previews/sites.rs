use std::collections::BTreeSet;

use serde::{Deserialize, Deserializer, Serialize};
use url::{Host, Url};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LinkPreviewSettings {
    pub enabled: bool,
    pub thumbnail: bool,
    pub title: bool,
    pub creator: bool,
    pub description: bool,
    pub site_name: bool,
    pub disabled_sites: BTreeSet<String>,
    #[serde(deserialize_with = "deserialize_custom_sites")]
    pub custom_sites: Vec<CustomSite>,
}

fn deserialize_custom_sites<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<CustomSite>, D::Error> {
    let mut sites = Vec::<CustomSite>::deserialize(deserializer)?;
    for site in &mut sites {
        site.domains = site
            .domains
            .iter()
            .filter_map(|domain| parse_domain(domain))
            .collect();
    }
    sites.retain(|site| !site.domains.is_empty());
    Ok(sites)
}

impl Default for LinkPreviewSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            thumbnail: true,
            title: true,
            creator: true,
            description: true,
            site_name: true,
            disabled_sites: BTreeSet::new(),
            custom_sites: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CustomSite {
    pub id: String,
    pub domains: Vec<String>,
}

impl CustomSite {
    pub fn new(domains: &str) -> Result<Self, String> {
        Ok(Self {
            id: uuid::Uuid::new_v4().to_string(),
            domains: parse_domains(domains)?,
        })
    }

    pub fn name(&self) -> &str {
        self.domains
            .first()
            .map_or("", |domain| domain.trim_start_matches("*."))
    }
}

fn parse_domains(input: &str) -> Result<Vec<String>, String> {
    let mut domains: Vec<String> = Vec::new();
    for entry in input
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|entry| !entry.is_empty())
    {
        let Some(domain) = parse_domain(entry) else {
            return Err(format!("\"{entry}\" isn't a valid domain."));
        };
        if !domains.contains(&domain) {
            domains.push(domain);
        }
    }
    if domains.is_empty() {
        return Err("Enter a domain, such as example.com.".into());
    }
    Ok(domains)
}

pub struct BuiltinSite {
    pub id: &'static str,
    pub name: &'static str,
    pages: &'static [&'static str],
    images: &'static [&'static str],
}

pub const BUILTIN_SITES: &[BuiltinSite] = &[
    BuiltinSite {
        id: "youtube",
        name: "YouTube",
        pages: &[
            "youtube.com",
            "youtu.be",
            "m.youtube.com",
            "music.youtube.com",
        ],
        images: &["*.ytimg.com", "yt3.googleusercontent.com", "yt3.ggpht.com"],
    },
    BuiltinSite {
        id: "twitch",
        name: "Twitch",
        pages: &["twitch.tv", "clips.twitch.tv", "m.twitch.tv"],
        images: &["static-cdn.jtvnw.net", "vod-secure.twitch.tv"],
    },
    BuiltinSite {
        id: "kick",
        name: "Kick",
        pages: &["kick.com"],
        images: &["*.kick.com"],
    },
    BuiltinSite {
        id: "x",
        name: "X (Twitter)",
        pages: &["x.com", "twitter.com", "mobile.x.com", "mobile.twitter.com"],
        images: &["*.twimg.com"],
    },
    BuiltinSite {
        id: "bluesky",
        name: "Bluesky",
        pages: &["bsky.app"],
        images: &["*.bsky.app"],
    },
    BuiltinSite {
        id: "threads",
        name: "Threads",
        pages: &["threads.com", "threads.net"],
        images: &["*.cdninstagram.com", "*.fbcdn.net"],
    },
    BuiltinSite {
        id: "instagram",
        name: "Instagram",
        pages: &["instagram.com"],
        images: &["*.cdninstagram.com", "*.fbcdn.net"],
    },
    BuiltinSite {
        id: "facebook",
        name: "Facebook",
        pages: &["facebook.com", "m.facebook.com", "fb.watch"],
        images: &["*.fbcdn.net"],
    },
    BuiltinSite {
        id: "discord",
        name: "Discord",
        pages: &["discord.com", "discord.gg"],
        images: &["cdn.discordapp.com"],
    },
    BuiltinSite {
        id: "imgur",
        name: "Imgur",
        pages: &["imgur.com", "i.imgur.com", "m.imgur.com"],
        images: &[],
    },
    BuiltinSite {
        id: "giphy",
        name: "GIPHY",
        pages: &["giphy.com"],
        images: &["*.giphy.com"],
    },
    BuiltinSite {
        id: "streamable",
        name: "Streamable",
        pages: &["streamable.com"],
        images: &["*.streamable.com"],
    },
    BuiltinSite {
        id: "medal",
        name: "Medal",
        pages: &["medal.tv"],
        images: &["*.medal.tv"],
    },
    BuiltinSite {
        id: "vimeo",
        name: "Vimeo",
        pages: &["vimeo.com"],
        images: &["*.vimeocdn.com"],
    },
    BuiltinSite {
        id: "spotify",
        name: "Spotify",
        pages: &["open.spotify.com"],
        images: &["*.scdn.co", "*.spotifycdn.com"],
    },
    BuiltinSite {
        id: "apple-music",
        name: "Apple Music",
        pages: &["music.apple.com"],
        images: &["*.mzstatic.com"],
    },
    BuiltinSite {
        id: "soundcloud",
        name: "SoundCloud",
        pages: &["soundcloud.com", "m.soundcloud.com", "on.soundcloud.com"],
        images: &["*.sndcdn.com"],
    },
    BuiltinSite {
        id: "bandcamp",
        name: "Bandcamp",
        pages: &["*.bandcamp.com"],
        images: &["*.bcbits.com"],
    },
    BuiltinSite {
        id: "steam",
        name: "Steam",
        pages: &["store.steampowered.com", "steamcommunity.com"],
        images: &["*.steamstatic.com", "*.steamusercontent.com"],
    },
    BuiltinSite {
        id: "roblox",
        name: "Roblox",
        pages: &["roblox.com"],
        images: &["*.rbxcdn.com"],
    },
    BuiltinSite {
        id: "osu",
        name: "osu!",
        pages: &["osu.ppy.sh"],
        images: &["*.ppy.sh"],
    },
    BuiltinSite {
        id: "chess",
        name: "Chess.com",
        pages: &["chess.com"],
        images: &["*.chesscomfiles.com"],
    },
    BuiltinSite {
        id: "patreon",
        name: "Patreon",
        pages: &["patreon.com"],
        images: &["*.patreonusercontent.com"],
    },
    BuiltinSite {
        id: "github",
        name: "GitHub",
        pages: &["github.com", "gist.github.com"],
        images: &[
            "*.githubassets.com",
            "repository-images.githubusercontent.com",
            "avatars.githubusercontent.com",
        ],
    },
    BuiltinSite {
        id: "wikipedia",
        name: "Wikipedia",
        pages: &["*.wikipedia.org"],
        images: &["*.wikimedia.org"],
    },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewRequest {
    pub site: String,
    pub url: Url,
}

impl LinkPreviewSettings {
    pub fn request_for(&self, link: &str) -> Option<PreviewRequest> {
        if !self.enabled || !self.needs_details() {
            return None;
        }
        let url = parse_link(link)?;
        let site = self.page_site(&url)?.to_owned();
        Some(PreviewRequest { site, url })
    }

    pub fn allows_request(&self, url: &Url) -> bool {
        self.needs_details() && self.allows_page(url)
    }

    fn allows_page(&self, url: &Url) -> bool {
        self.page_site(url).is_some()
    }

    pub fn allows_image(&self, url: &Url) -> bool {
        self.allows_page(url)
            || (self.enabled
                && secure_host(url).is_some_and(|host| {
                    self.builtin_sites()
                        .any(|site| covers(site.images.iter().copied(), host))
                }))
    }

    pub fn add_site(&mut self, domains: &str) -> Result<(), String> {
        let site = CustomSite::new(domains)?;
        self.ensure_unused(&site.domains, None)?;
        self.custom_sites.push(site);
        Ok(())
    }

    pub fn edit_site(&mut self, id: &str, domains: &str) -> Result<(), String> {
        let domains = parse_domains(domains)?;
        self.ensure_unused(&domains, Some(id))?;
        if let Some(site) = self.custom_sites.iter_mut().find(|site| site.id == id) {
            site.domains = domains;
        }
        Ok(())
    }

    fn ensure_unused(&self, domains: &[String], editing: Option<&str>) -> Result<(), String> {
        let used = domains.iter().find(|domain| {
            self.custom_sites
                .iter()
                .any(|site| Some(site.id.as_str()) != editing && site.domains.contains(domain))
        });
        match used {
            Some(domain) => Err(format!("{domain} is already in your sites.")),
            None => Ok(()),
        }
    }

    pub fn untrusted_domain(&self, link: &str) -> Option<String> {
        if !self.enabled {
            return None;
        }
        let url = parse_link(link)?;
        if self.allows_page(&url) {
            return None;
        }
        parse_domain(secure_host(&url)?)
    }

    pub fn trust(&mut self, link: &str) -> Option<String> {
        let domain = self.untrusted_domain(link)?;
        let builtin = BUILTIN_SITES
            .iter()
            .find(|site| covers(site.pages.iter().copied(), &domain));
        match builtin {
            Some(site) => {
                self.disabled_sites.remove(site.id);
            }
            None => self.custom_sites.push(CustomSite {
                id: uuid::Uuid::new_v4().to_string(),
                domains: vec![domain.clone()],
            }),
        }
        Some(domain)
    }

    fn page_site(&self, url: &Url) -> Option<&str> {
        if !self.enabled {
            return None;
        }
        let host = secure_host(url)?;
        self.builtin_sites()
            .find(|site| covers(site.pages.iter().copied(), host))
            .map(|site| site.name)
            .or_else(|| {
                self.custom_sites
                    .iter()
                    .find(|site| covers(site.domains.iter().map(String::as_str), host))
                    .map(CustomSite::name)
            })
    }

    fn builtin_sites(&self) -> impl Iterator<Item = &'static BuiltinSite> {
        BUILTIN_SITES
            .iter()
            .filter(|site| !self.disabled_sites.contains(site.id))
    }

    fn needs_details(&self) -> bool {
        self.thumbnail || self.title || self.creator || self.description
    }
}

fn secure_host(url: &Url) -> Option<&str> {
    if url.scheme() != "https" || url.port().is_some() || has_credentials(url) {
        return None;
    }
    url.domain()
}

fn has_credentials(url: &Url) -> bool {
    !url.username().is_empty() || url.password().is_some()
}

fn covers<'a>(mut domains: impl Iterator<Item = &'a str>, host: &str) -> bool {
    domains.any(|domain| match domain.strip_prefix("*.") {
        Some(parent) => {
            host == parent
                || host
                    .strip_suffix(parent)
                    .is_some_and(|rest| rest.ends_with('.'))
        }
        None => without_www(host) == domain || host == domain,
    })
}

fn without_www(host: &str) -> &str {
    host.strip_prefix("www.")
        .filter(|rest| rest.contains('.') && !rest.starts_with("www."))
        .unwrap_or(host)
}

fn parse_domain(input: &str) -> Option<String> {
    let rest = match input.split_once("://") {
        Some((scheme, rest))
            if scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http") =>
        {
            rest
        }
        Some(_) => return None,
        None => input,
    };
    let (wildcard, rest) = match rest.strip_prefix("*.") {
        Some(rest) => ("*.", rest),
        None => ("", rest),
    };
    let url = Url::parse(&format!("https://{rest}")).ok()?;
    if url.port().is_some() || has_credentials(&url) {
        return None;
    }
    let Some(Host::Domain(host)) = url.host() else {
        return None;
    };
    let host = if wildcard.is_empty() {
        without_www(host)
    } else {
        host
    };
    let valid = host.contains('.')
        && host.split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        });
    valid.then(|| format!("{wildcard}{host}"))
}

fn parse_link(link: &str) -> Option<Url> {
    let mut url = Url::parse(trim_trailing_punctuation(link)).ok()?;
    if url.scheme() == "http" && url.port().is_none() {
        url.set_scheme("https").ok()?;
    }
    url.set_fragment(None);
    Some(url)
}

fn trim_trailing_punctuation(mut link: &str) -> &str {
    while let Some(last) = link.chars().next_back() {
        let unbalanced = |open: char| link.matches(last).count() > link.matches(open).count();
        let trim = match last {
            '.' | ',' | '!' | '?' | ';' | ':' | '"' | '\'' | '>' => true,
            ')' => unbalanced('('),
            ']' => unbalanced('['),
            '}' => unbalanced('{'),
            _ => false,
        };
        if !trim {
            break;
        }
        link = &link[..link.len() - last.len_utf8()];
    }
    link
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enabled() -> LinkPreviewSettings {
        LinkPreviewSettings {
            enabled: true,
            ..Default::default()
        }
    }

    fn site(settings: &LinkPreviewSettings, link: &str) -> Option<String> {
        settings.request_for(link).map(|request| request.site)
    }

    fn allows_image(settings: &LinkPreviewSettings, url: &str) -> bool {
        settings.allows_image(&Url::parse(url).unwrap())
    }

    #[test]
    fn nothing_is_allowed_until_previews_are_enabled() {
        let link = "https://youtu.be/dQw4w9WgXcQ";
        let image = "https://i.ytimg.com/vi/a/b.jpg";
        let disabled = LinkPreviewSettings::default();
        assert_eq!(disabled.request_for(link), None);
        assert!(!allows_image(&disabled, image));
        assert_eq!(site(&enabled(), link).as_deref(), Some("YouTube"));
        assert!(allows_image(&enabled(), image));
        let hidden = LinkPreviewSettings {
            thumbnail: false,
            title: false,
            creator: false,
            description: false,
            ..enabled()
        };
        assert_eq!(hidden.request_for(link), None);
    }

    #[test]
    fn only_listed_hosts_are_allowed() {
        for (link, expected) in [
            ("https://www.youtube.com/watch?v=a&t=4", Some("YouTube")),
            ("http://YouTube.com/watch?v=a", Some("YouTube")),
            ("https://m.youtube.com/shorts/abc", Some("YouTube")),
            ("https://x.com/jack/status/20", Some("X (Twitter)")),
            ("https://tycho.bandcamp.com/album/dive", Some("Bandcamp")),
            ("https://de.wikipedia.org/wiki/Rust", Some("Wikipedia")),
            ("https://evil.test/www.youtube.com/watch?v=1", None),
            ("https://notyoutube.com/watch?v=1", None),
            ("https://youtube.com.evil.test/watch?v=1", None),
            ("https://evil.youtube.com/", None),
            ("https://evilbandcamp.com/", None),
            ("https://user:pass@youtu.be/abc", None),
            ("https://youtu.be@evil.test/abc", None),
            ("https://youtu.be:8443/abc", None),
            ("http://youtu.be:8080/abc", None),
            ("https://youtu.be\\@evil.test/abc", Some("YouTube")),
            ("https://i.ytimg.com/vi/a/b.jpg", None),
            ("https://127.0.0.1/", None),
            ("ftp://youtu.be/abc", None),
            ("https://", None),
        ] {
            assert_eq!(site(&enabled(), link).as_deref(), expected, "{link}");
        }
        for (image, expected) in [
            ("https://i.ytimg.com/vi/a/b.jpg", true),
            ("https://github.com/opengraph.png", true),
            ("http://i.ytimg.com/vi/a/b.jpg", false),
            ("https://evil.test/i.ytimg.com", false),
            ("https://evilytimg.com/a.jpg", false),
        ] {
            assert_eq!(allows_image(&enabled(), image), expected, "{image}");
        }
        for site in BUILTIN_SITES {
            for domain in site.pages.iter().chain(site.images) {
                assert_eq!(parse_domain(domain).as_deref(), Some(*domain));
            }
        }
    }

    #[test]
    fn disabled_sites_are_skipped() {
        let mut settings = enabled();
        settings.disabled_sites.insert("youtube".into());
        assert_eq!(site(&settings, "https://youtu.be/abc"), None);
        assert!(!allows_image(&settings, "https://i.ytimg.com/a.jpg"));
        assert!(site(&settings, "https://vimeo.com/1").is_some());
    }

    #[test]
    fn links_are_upgraded_and_trimmed() {
        assert_eq!(
            enabled()
                .request_for("http://x.com/jack/status/20?a=b#frag),")
                .unwrap()
                .url
                .as_str(),
            "https://x.com/jack/status/20?a=b"
        );
        for (link, expected) in [
            ("https://a.test/b).", "https://a.test/b"),
            ("https://a.test/b_(c)", "https://a.test/b_(c)"),
            ("https://a.test/b_(c))", "https://a.test/b_(c)"),
            ("https://a.test/b!?\"", "https://a.test/b"),
            ("https://a.test/b", "https://a.test/b"),
        ] {
            assert_eq!(trim_trailing_punctuation(link), expected);
        }
    }

    #[test]
    fn custom_sites_are_normalized_and_matched_exactly() {
        let custom =
            CustomSite::new(" https://www.Example.com/a/b, *.cdn.test example.com bücher.example ")
                .unwrap();
        assert_eq!(
            custom.domains,
            ["example.com", "*.cdn.test", "xn--bcher-kva.example"]
        );
        assert_eq!(custom.name(), "example.com");
        let mut settings = enabled();
        settings.custom_sites.push(custom);
        for (link, allowed) in [
            ("https://example.com/post", true),
            ("https://www.example.com/post", true),
            ("https://sub.example.com/post", false),
            ("https://cdn.test/a", true),
            ("https://a.b.cdn.test/a", true),
            ("https://evilcdn.test/a", false),
            ("https://bücher.example/a", true),
        ] {
            assert_eq!(site(&settings, link).is_some(), allowed, "{link}");
            assert_eq!(allows_image(&settings, link), allowed, "{link}");
        }
        for domain in [
            "",
            " , ",
            "*",
            "*.",
            "*.com",
            "com",
            "localhost",
            "127.0.0.1",
            "2130706433",
            "[::1]",
            "a*.test",
            "example.com:8080",
            "user@example.com",
            "ftp://example.com",
            "a..b",
            "example.com, /path",
        ] {
            assert!(CustomSite::new(domain).is_err(), "{domain}");
        }
    }

    #[test]
    fn sites_can_be_edited_without_duplicating_each_other() {
        let mut settings = enabled();
        settings.add_site("a.test").unwrap();
        settings.add_site("b.test").unwrap();
        assert!(settings.add_site("www.a.test").is_err());
        let id = settings.custom_sites[0].id.clone();
        let before = settings.clone();
        for invalid in ["", "nope", "a.test, b.test"] {
            assert!(settings.edit_site(&id, invalid).is_err());
            assert_eq!(settings, before);
        }
        settings.edit_site(&id, "a.test, *.c.test").unwrap();
        assert_eq!(settings.custom_sites[0].id, id);
        assert_eq!(settings.custom_sites[0].domains, ["a.test", "*.c.test"]);
    }

    #[test]
    fn links_can_be_trusted_once() {
        let link = "http://www.new.test/a?b=c";
        assert_eq!(LinkPreviewSettings::default().untrusted_domain(link), None);
        let mut settings = enabled();
        assert_eq!(settings.untrusted_domain(link).as_deref(), Some("new.test"));
        settings.trust(link);
        assert_eq!(site(&settings, link).as_deref(), Some("new.test"));
        assert_eq!(settings.untrusted_domain(link), None);
        let trusted = settings.clone();
        settings.trust(link);
        assert_eq!(settings, trusted);
        assert_eq!(
            settings
                .untrusted_domain("https://sub.new.test/")
                .as_deref(),
            Some("sub.new.test")
        );
        for link in [
            "https://youtu.be/a",
            "https://127.0.0.1/",
            "https://localhost/",
            "https://new.test:8443/",
            "https://a@other.test/",
        ] {
            assert_eq!(settings.untrusted_domain(link), None, "{link}");
        }

        settings.disabled_sites.insert("youtube".into());
        let video = "https://www.youtube.com/watch?v=a";
        assert_eq!(
            settings.untrusted_domain(video).as_deref(),
            Some("youtube.com")
        );
        settings.trust(video);
        assert_eq!(settings, trusted);
    }

    #[test]
    fn repeated_www_labels_are_not_widened() {
        let mut settings = enabled();
        for link in [
            "https://www.www.youtube.com/a",
            "https://www.www.new.test/a",
        ] {
            let domain = settings.trust(link).unwrap();
            assert_eq!(Some(domain.as_str()), Url::parse(link).unwrap().domain());
            assert_eq!(settings.untrusted_domain(link), None);
            let id = settings.custom_sites.last().unwrap().id.clone();
            let before = settings.clone();
            settings.edit_site(&id, &domain).unwrap();
            assert_eq!(settings, before);
        }
        assert_eq!(site(&settings, "https://www.new.test/"), None);
        assert_eq!(
            parse_domain("*.www.a.test").as_deref(),
            Some("*.www.a.test")
        );
        assert_eq!(site(&settings, "https://youtube.com./watch?v=a"), None);
        assert_eq!(settings.untrusted_domain("https://new.test./"), None);
    }

    #[test]
    fn saved_settings_are_validated() {
        let settings: LinkPreviewSettings = serde_json::from_str(
            r#"{"enabled":true,"customSites":[{"id":"a"},{"id":"b","domains":["*.com","*.","localhost"]},{"id":"c","domains":["*.com","www.c.test"]}]}"#,
        )
        .unwrap();
        assert!(settings.enabled && settings.title);
        assert_eq!(settings.custom_sites.len(), 1);
        assert_eq!(settings.custom_sites[0].domains, ["c.test"]);
    }
}
