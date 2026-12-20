use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::Result;
use serde::Deserialize;

use super::storage::{Cancelled, Storage};

const CDN: &str = "https://cdn.jsdelivr.net/npm";
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

static LANGUAGES: LazyLock<Vec<Language>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../assets/dictionaries.json")).unwrap_or_else(|error| {
        tracing::error!(%error, "failed to read the dictionary catalog");
        Vec::new()
    })
});

#[derive(Debug, Deserialize)]
struct Asset {
    size: u64,
    digest: String,
}

#[derive(Debug, Deserialize)]
pub struct Language {
    pub code: String,
    pub name: String,
    pub native: String,
    version: String,
    aff: Asset,
    dic: Asset,
}

impl Language {
    pub fn all() -> &'static [Self] {
        &LANGUAGES
    }

    pub fn size(&self) -> u64 {
        self.aff.size + self.dic.size
    }

    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        self.code.eq_ignore_ascii_case(&query)
            || self.name.to_lowercase().contains(&query)
            || self.native.to_lowercase().contains(&query)
    }

    pub fn for_locale(locale: &str) -> Option<&'static Self> {
        let locale = locale.split(['.', '@']).next()?.replace('_', "-");
        let locale = match locale.split_once('-') {
            Some(("no", _)) => "nb".to_owned(),
            None if locale == "no" => "nb".to_owned(),
            _ => locale,
        };
        Self::all()
            .iter()
            .filter(|language| {
                let code = &language.code;
                locale
                    .get(..code.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(code))
                    && matches!(locale.as_bytes().get(code.len()), None | Some(b'-'))
            })
            .max_by_key(|language| language.code.len())
    }

    pub async fn download(&self, storage: Arc<Storage>, cancelled: Cancelled) -> Result<()> {
        self.download_from(CDN, &storage, &cancelled).await
    }

    async fn download_from(
        &self,
        cdn: &str,
        storage: &Storage,
        cancelled: &Cancelled,
    ) -> Result<()> {
        let staging = storage.staging()?;
        let package = format!(
            "{cdn}/dictionary-{}@{}",
            self.code.to_lowercase(),
            self.version
        );
        for (name, asset) in [("index.aff", &self.aff), ("index.dic", &self.dic)] {
            crate::download::verified(
                &format!("{package}/{name}"),
                asset.size,
                &asset.digest,
                DOWNLOAD_TIMEOUT,
                &staging.path().join(name),
            )
            .await?;
        }
        storage.install(self, &staging, cancelled)
    }
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    fn code(locale: &str) -> Option<&'static str> {
        Language::for_locale(locale).map(|language| language.code.as_str())
    }

    #[test]
    fn the_catalog_is_complete_and_unambiguous() {
        assert!(Language::all().len() > 50);
        let mut codes = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        for language in Language::all() {
            assert!(codes.insert(language.code.to_lowercase()));
            assert!(names.insert(&language.name));
            for asset in [&language.aff, &language.dic] {
                assert!(asset.size > 0 && asset.digest.len() == 71);
            }
        }
    }

    #[test]
    fn locales_pick_the_closest_dictionary() {
        for (locale, expected) in [
            ("en-US", Some("en")),
            ("en_GB.UTF-8", Some("en-GB")),
            ("pt-BR", Some("pt")),
            ("pt-PT", Some("pt-PT")),
            ("es-419", Some("es")),
            ("sr-Latn-RS", Some("sr-Latn")),
            ("no", Some("nb")),
            ("nb-NO", Some("nb")),
            ("de_DE@euro", Some("de")),
            ("ja-JP", None),
            ("C", None),
            ("", None),
        ] {
            assert_eq!(code(locale), expected, "{locale}");
        }
    }

    #[test]
    fn languages_are_found_by_code_and_either_name() {
        let german = Language::for_locale("de").unwrap();
        for query in ["de", "germ", " Deutsch "] {
            assert!(german.matches(query), "{query}");
        }
        assert!(!german.matches("french"));
    }

    async fn serve(files: [&'static str; 2]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cdn = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            for file in files {
                let (mut client, _) = listener.accept().await.unwrap();
                let mut request = [0; 4096];
                let _ = client.read(&mut request).await.unwrap();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{file}",
                    file.len()
                );
                let _ = client.write_all(response.as_bytes()).await;
            }
        });
        cdn
    }

    fn asset(content: &str) -> Asset {
        Asset {
            size: content.len() as u64,
            digest: crate::download::format_digest(&Sha256::digest(content)),
        }
    }

    #[tokio::test]
    async fn only_verified_downloads_replace_an_installed_dictionary() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dictionaries");
        let storage = Storage::new(root.clone());
        let active = Cancelled::default();
        let language = Language {
            code: "en".into(),
            name: "English".into(),
            native: "English".into(),
            version: "1.0.0".into(),
            aff: asset("affixes"),
            dic: asset("words"),
        };
        let download = async |files| {
            let cdn = serve(files).await;
            language.download_from(&cdn, &storage, &active).await
        };
        let read = || storage.read(&language).unwrap();
        download(["affixes", "words"]).await.unwrap();
        assert_eq!(read(), ("affixes".into(), "words".into()));
        std::fs::write(root.join("en/index.dic"), "older").unwrap();

        for files in [["affixes", "wrong"], ["affixes", "oversized"]] {
            assert!(download(files).await.is_err());
            assert_eq!(read().1, "older");
        }
        active.cancel();
        assert!(download(["affixes", "words"]).await.is_err());
        assert_eq!(read().1, "older");

        let active = Cancelled::default();
        let cdn = serve(["affixes", "words"]).await;
        language
            .download_from(&cdn, &storage, &active)
            .await
            .unwrap();
        assert_eq!(read().1, "words");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
    }

    #[tokio::test]
    #[ignore = "downloads a dictionary from the CDN"]
    async fn a_listed_dictionary_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let language = Language::for_locale("da").unwrap();
        let storage = Arc::new(Storage::new(dir.path().to_owned()));
        language
            .download(storage.clone(), Cancelled::default())
            .await
            .unwrap();
        assert_eq!(storage.installed().len(), 1);
    }
}
