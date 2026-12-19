use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use image::ImageFormat;
use regex::{Captures, Regex};
use reqwest::header::LOCATION;
use reqwest::multipart::{Form, Part};
use reqwest::{Body, Response, StatusCode};
use serde_json::Value;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt};
use url::Url;

use super::settings::Endpoint;

const CHUNK_BYTES: usize = 64 * 1024;
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_DETAIL_CHARS: usize = 200;
const STALL_TIMEOUT: Duration = Duration::from_secs(60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

static PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{([^{}]+)\}").expect("valid placeholder pattern"));

#[derive(Clone)]
pub enum Content {
    File(PathBuf),
    Memory(Arc<[u8]>),
}

#[derive(Clone)]
pub struct UploadFile {
    pub name: String,
    pub mime: String,
    pub content: Content,
}

impl UploadFile {
    pub fn from_path(path: PathBuf) -> Self {
        Self {
            name: path.file_name().map_or_else(
                || "file".to_owned(),
                |name| name.to_string_lossy().into_owned(),
            ),
            mime: mime_guess::from_path(&path)
                .first_or_octet_stream()
                .to_string(),
            content: Content::File(path),
        }
    }

    pub fn display_name(&self) -> String {
        let name = printable(&self.name);
        if name.trim().is_empty() {
            "file".into()
        } else {
            name
        }
    }

    pub fn is_image(&self) -> bool {
        self.mime.starts_with("image/")
    }

    async fn into_portable(self) -> Result<Self, UploadError> {
        let Content::Memory(bytes) = &self.content else {
            return Ok(self);
        };
        let format = match self.mime.as_str() {
            "image/bmp" => ImageFormat::Bmp,
            "image/tiff" => ImageFormat::Tiff,
            _ => return Ok(self),
        };
        let bytes = bytes.clone();
        let converted = tokio::task::spawn_blocking(move || {
            let image = image::load_from_memory_with_format(&bytes, format)?;
            let mut png = Cursor::new(Vec::new());
            image.write_to(&mut png, ImageFormat::Png)?;
            Ok::<_, image::ImageError>(png.into_inner())
        })
        .await;
        let Ok(Ok(png)) = converted else {
            return Err(UploadError::Convert);
        };
        Ok(Self {
            name: "image.png".into(),
            mime: "image/png".into(),
            content: Content::Memory(png.into()),
        })
    }

    pub async fn read(&self, limit: u64) -> Result<Option<Arc<[u8]>>, UploadError> {
        let (reader, _) = open(self).await?;
        let mut bytes = Vec::new();
        reader.take(limit + 1).read_to_end(&mut bytes).await?;
        Ok((bytes.len() as u64 <= limit).then(|| bytes.into()))
    }

    pub async fn size(&self) -> Result<u64, UploadError> {
        match &self.content {
            Content::Memory(bytes) => Ok(bytes.len() as u64),
            Content::File(path) => file_size(&tokio::fs::metadata(path).await?),
        }
    }
}

#[derive(Debug, Default)]
pub struct Progress {
    sent: AtomicU64,
    total: AtomicU64,
}

impl Progress {
    pub fn set_total(&self, total: u64) {
        self.total.store(total, Ordering::Relaxed);
    }

    pub fn sent(&self) -> u64 {
        self.sent.load(Ordering::Relaxed)
    }

    pub fn fraction(&self) -> f32 {
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 {
            return 0.;
        }
        (self.sent() as f64 / total as f64).clamp(0., 1.) as f32
    }

    fn add(&self, bytes: u64) {
        self.sent.fetch_add(bytes, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uploaded {
    pub link: String,
    pub deletion_link: Option<String>,
}

#[derive(Debug, Error)]
pub enum UploadError {
    #[error("the file couldn't be read ({0})")]
    Read(#[from] io::Error),
    #[error("folders can't be uploaded")]
    NotAFile,
    #[error("the image couldn't be converted")]
    Convert,
    #[error("the server couldn't be reached")]
    Unreachable,
    #[error("the connection was interrupted")]
    Interrupted,
    #[error("the server stopped responding")]
    Stalled,
    #[error("the request URL redirects to {0}")]
    Redirected(String),
    #[error("the server returned {0}")]
    Rejected(String),
    #[error("the server's response didn't contain a link")]
    NoLink,
}

impl From<reqwest::Error> for UploadError {
    fn from(error: reqwest::Error) -> Self {
        let connect = error.is_connect();
        tracing::warn!(error = %error.without_url(), "file upload request failed");
        if connect {
            Self::Unreachable
        } else {
            Self::Interrupted
        }
    }
}

pub async fn prepare(
    files: Vec<UploadFile>,
) -> Result<(Vec<UploadFile>, u64), (String, UploadError)> {
    let mut prepared = Vec::with_capacity(files.len());
    let mut total = 0u64;
    for file in files {
        let name = file.display_name();
        let ready = async {
            let file = file.into_portable().await?;
            let size = file.size().await?;
            Ok((file, size))
        };
        let (file, size) = ready.await.map_err(|error| (name, error))?;
        total = total.saturating_add(size);
        prepared.push(file);
    }
    Ok((prepared, total))
}

pub async fn upload(
    http: reqwest::Client,
    endpoint: Arc<Endpoint>,
    file: UploadFile,
    progress: Arc<Progress>,
) -> Result<Uploaded, UploadError> {
    let (reader, length) = open(&file).await?;
    let body = Body::wrap_stream(read_chunks(reader, progress.clone()));
    let name: String = file.name.chars().filter(|c| !c.is_control()).collect();
    let part = Part::stream_with_length(body, length)
        .file_name(name)
        .mime_str(&file.mime)?;
    let form = Form::new()
        .percent_encode_noop()
        .part(endpoint.form_field.clone(), part);
    let request = http
        .post(endpoint.url.clone())
        .headers(endpoint.headers.clone())
        .multipart(form)
        .timeout(REQUEST_TIMEOUT);
    let exchange = async {
        let response = request.send().await?;
        let status = response.status();
        if status.is_redirection() {
            return Err(UploadError::Redirected(redirect_target(
                &endpoint.url,
                &response,
            )));
        }
        let body = read_body(response).await?;
        if !status.is_success() {
            return Err(UploadError::Rejected(rejection(status, &body)));
        }
        Ok(body)
    };
    let body = tokio::select! {
        body = exchange => body?,
        () = stalled(&progress) => return Err(UploadError::Stalled),
    };
    let link = expand(&endpoint.link, &body)
        .filter(|link| is_link(link))
        .ok_or(UploadError::NoLink)?;
    let deletion_link = (!endpoint.deletion_link.is_empty())
        .then(|| expand(&endpoint.deletion_link, &body))
        .flatten()
        .filter(|link| is_link(link));
    Ok(Uploaded {
        link,
        deletion_link,
    })
}

type Reader = Pin<Box<dyn AsyncRead + Send>>;

async fn open(file: &UploadFile) -> Result<(Reader, u64), UploadError> {
    Ok(match &file.content {
        Content::File(path) => {
            let (source, length) = open_path(path).await?;
            (Box::pin(source.take(length)), length)
        }
        Content::Memory(bytes) => (Box::pin(Cursor::new(bytes.clone())), bytes.len() as u64),
    })
}

async fn open_path(path: &Path) -> Result<(tokio::fs::File, u64), UploadError> {
    file_size(&tokio::fs::metadata(path).await?)?;
    let source = tokio::fs::File::open(path).await?;
    let length = file_size(&source.metadata().await?)?;
    Ok((source, length))
}

fn file_size(metadata: &std::fs::Metadata) -> Result<u64, UploadError> {
    if metadata.is_file() {
        Ok(metadata.len())
    } else {
        Err(UploadError::NotAFile)
    }
}

fn read_chunks(
    reader: Reader,
    progress: Arc<Progress>,
) -> impl futures::Stream<Item = io::Result<Vec<u8>>> + Send {
    futures::stream::try_unfold((reader, progress), |(mut reader, progress)| async move {
        let mut chunk = vec![0; CHUNK_BYTES];
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            return Ok(None);
        }
        chunk.truncate(read);
        progress.add(read as u64);
        Ok(Some((chunk, (reader, progress))))
    })
}

async fn stalled(progress: &Progress) {
    let mut last = progress.sent();
    loop {
        tokio::time::sleep(STALL_TIMEOUT).await;
        let sent = progress.sent();
        if sent == last {
            return;
        }
        last = sent;
    }
}

async fn read_body(mut response: Response) -> Result<String, UploadError> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        let remaining = MAX_RESPONSE_BYTES - body.len();
        body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
        if body.len() == MAX_RESPONSE_BYTES {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

fn redirect_target(url: &Url, response: &Response) -> String {
    response
        .headers()
        .get(LOCATION)
        .and_then(|location| location.to_str().ok())
        .and_then(|location| url.join(location).ok())
        .map(|mut target| {
            target.set_query(None);
            target.set_fragment(None);
            let _ = target.set_username("");
            let _ = target.set_password(None);
            target.to_string()
        })
        .unwrap_or_else(|| "another address".into())
}

fn rejection(status: StatusCode, body: &str) -> String {
    let detail = serde_json::from_str::<Value>(body).ok().and_then(|body| {
        ["error", "message"].iter().find_map(|key| {
            let value = body.get(key)?;
            value
                .as_str()
                .or_else(|| value.get("message")?.as_str())
                .map(|detail| printable(detail.trim()))
                .filter(|detail| !detail.is_empty())
                .map(|detail| detail.chars().take(MAX_DETAIL_CHARS).collect::<String>())
        })
    });
    match detail {
        Some(detail) => format!("{status}: {detail}"),
        None => status.to_string(),
    }
}

fn expand(template: &str, body: &str) -> Option<String> {
    if template.is_empty() {
        return Some(body.trim().to_owned());
    }
    if !PLACEHOLDER.is_match(template) {
        return Some(template.to_owned());
    }
    let response: Value = serde_json::from_str(body).ok()?;
    let mut complete = true;
    let expanded = PLACEHOLDER.replace_all(template, |captures: &Captures| {
        lookup(&response, &captures[1]).unwrap_or_else(|| {
            complete = false;
            String::new()
        })
    });
    let expanded = expanded.trim().to_owned();
    complete.then_some(expanded)
}

fn lookup(response: &Value, path: &str) -> Option<String> {
    let value = path
        .trim()
        .split('.')
        .try_fold(response, |value, key| match value {
            Value::Object(entries) => entries.get(key),
            Value::Array(items) => items.get(key.parse::<usize>().ok()?),
            _ => None,
        })?;
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Null => Some(String::new()),
        _ => None,
    }
}

fn is_invisible(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{AD}'
                | '\u{61C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{E0000}'..='\u{E0FFF}'
        )
}

fn printable(text: &str) -> String {
    text.chars().filter(|c| !is_invisible(*c)).collect()
}

fn is_link(link: &str) -> bool {
    if !link.starts_with(|c: char| c.is_alphanumeric())
        || link.contains(|c: char| c.is_whitespace() || is_invisible(c))
    {
        return false;
    }
    let safe = |url: &Url| url.has_host() && url.username().is_empty() && url.password().is_none();
    match Url::parse(link) {
        Ok(url) => matches!(url.scheme(), "http" | "https") && safe(&url),
        Err(_) => Url::parse(&format!("https://{link}")).is_ok_and(|url| {
            safe(&url)
                && url.path().len() > 1
                && url.host_str().is_some_and(|host| host.contains('.'))
        }),
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;

    use super::*;
    use crate::uploads::UploaderSettings;

    async fn serve(response: &'static str) -> (String, tokio::task::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/upload?key=secret",
            listener.local_addr().unwrap()
        );
        let request = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            loop {
                let mut chunk = [0; 8192];
                let read = socket.read(&mut chunk).await.unwrap();
                assert_ne!(read, 0);
                request.extend_from_slice(&chunk[..read]);
                let text = String::from_utf8_lossy(&request);
                let Some(end) = text.find("\r\n\r\n") else {
                    continue;
                };
                let length: usize = text[..end]
                    .lines()
                    .find_map(|line| {
                        line.to_lowercase()
                            .strip_prefix("content-length: ")
                            .map(|length| length.parse().unwrap())
                    })
                    .unwrap();
                if request.len() >= end + 4 + length {
                    break;
                }
            }
            socket.write_all(response.as_bytes()).await.unwrap();
            request
        });
        (url, request)
    }

    fn endpoint(request_url: String, link: &str, deletion_link: &str) -> Arc<Endpoint> {
        let settings = UploaderSettings {
            enabled: true,
            request_url,
            form_field: "file".into(),
            headers: "Authorization: token".into(),
            link: link.into(),
            deletion_link: deletion_link.into(),
        };
        Arc::new(settings.endpoint().unwrap())
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap()
    }

    fn memory(bytes: Vec<u8>) -> UploadFile {
        UploadFile {
            name: "my \"cat\".png".into(),
            mime: "image/png".into(),
            content: Content::Memory(bytes.into()),
        }
    }

    #[tokio::test]
    async fn uploads_a_file_as_multipart_and_reports_progress() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my log.txt");
        let content = vec![b'x'; CHUNK_BYTES * 2 + 10];
        std::fs::write(&path, &content).unwrap();
        let (url, request) = serve(
            "HTTP/1.1 200 OK\r\nContent-Length: 62\r\nConnection: close\r\n\r\n{\"link\":\"https://host.test/a\",\"ext\":\".txt\",\"delete\":\"bad one\"}",
        )
        .await;
        let (mut files, total) = prepare(vec![UploadFile::from_path(path)]).await.unwrap();
        let progress = Arc::new(Progress::default());
        progress.set_total(total);
        assert_eq!(progress.fraction(), 0.);
        let uploaded = upload(
            client(),
            endpoint(url, "{link}{ext}", "{delete}"),
            files.remove(0),
            progress.clone(),
        )
        .await;
        let request = request.await.unwrap();
        let text = String::from_utf8_lossy(&request);
        assert!(text.contains("authorization: token"));
        assert!(
            text.contains("name=\"file\"; filename=\"my log.txt\"\r\nContent-Type: text/plain")
        );
        assert!(text.contains(std::str::from_utf8(&content).unwrap()));
        assert_eq!(progress.sent(), content.len() as u64);
        assert_eq!(progress.fraction(), 1.);
        assert_eq!(uploaded.unwrap().deletion_link, None);
    }

    #[tokio::test]
    async fn plain_text_responses_are_the_link() {
        let (url, request) = serve(
            "HTTP/1.1 200 OK\r\nContent-Length: 20\r\nConnection: close\r\n\r\nhttps://host.test/a\n",
        )
        .await;
        let uploaded = upload(
            client(),
            endpoint(url, "", ""),
            memory(vec![1, 2, 3]),
            Arc::default(),
        )
        .await
        .unwrap();
        assert_eq!(uploaded.link, "https://host.test/a");
        let request = request.await.unwrap();
        assert!(String::from_utf8_lossy(&request).contains(r#"filename="my \"cat\".png""#));
    }

    #[tokio::test]
    async fn failures_are_explained_without_leaking_the_request_url() {
        for (response, expected) in [
            (
                "HTTP/1.1 413 Payload Too Large\r\nContent-Length: 19\r\nConnection: close\r\n\r\n{\"error\":\"too big\"}",
                "the server returned 413 Payload Too Large: too big",
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 13\r\nConnection: close\r\n\r\n<html></html>",
                "the server's response didn't contain a link",
            ),
            (
                "HTTP/1.1 301 Moved\r\nLocation: https://host.test/up?key=secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                "the request URL redirects to https://host.test/up",
            ),
        ] {
            let (url, request) = serve(response).await;
            let error = upload(
                client(),
                endpoint(url, "", ""),
                memory(vec![1]),
                Arc::default(),
            )
            .await
            .unwrap_err();
            request.await.unwrap();
            assert_eq!(error.to_string(), expected);
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/?key=secret", listener.local_addr().unwrap());
        drop(listener);
        let error = upload(
            client(),
            endpoint(url, "", ""),
            memory(vec![1]),
            Arc::default(),
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "the server couldn't be reached");
    }

    #[tokio::test(start_paused = true)]
    async fn only_uploads_without_progress_stall() {
        let progress = Arc::new(Progress::default());
        let watched = progress.clone();
        let started = tokio::time::Instant::now();
        let watcher = tokio::spawn(async move { stalled(&watched).await });
        for _ in 0..5 {
            tokio::time::sleep(STALL_TIMEOUT / 2).await;
            progress.add(1);
        }
        watcher.await.unwrap();
        assert!(started.elapsed() >= STALL_TIMEOUT * 3);
    }

    #[tokio::test]
    async fn unreadable_files_fail_before_anything_is_sent() {
        let dir = tempfile::tempdir().unwrap();
        for path in [dir.path().to_path_buf(), dir.path().join("missing.png")] {
            assert!(prepare(vec![UploadFile::from_path(path)]).await.is_err());
        }
    }

    #[tokio::test]
    async fn pasted_bitmaps_become_png() {
        let mut bitmap = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut bitmap, ImageFormat::Bmp)
            .unwrap();
        let (files, total) = prepare(vec![UploadFile {
            name: "image.bmp".into(),
            mime: "image/bmp".into(),
            content: Content::Memory(bitmap.into_inner().into()),
        }])
        .await
        .unwrap();
        let Content::Memory(bytes) = &files[0].content else {
            panic!("expected an in-memory image");
        };
        assert_eq!(files[0].name, "image.png");
        assert_eq!(total, bytes.len() as u64);
        assert_eq!(image::guess_format(bytes).unwrap(), ImageFormat::Png);
    }

    #[test]
    fn links_are_read_from_response_properties() {
        let body = r#"{"data":{"files":[{"id":7,"ext":null}]},"url":"https://host.test/a"}"#;
        assert_eq!(expand("{url}", body).unwrap(), "https://host.test/a");
        assert_eq!(
            expand(
                "https://host.test/{data.files.0.id}{data.files.0.ext}",
                body
            )
            .unwrap(),
            "https://host.test/7"
        );
        assert_eq!(expand("{data.files.1.id}", body), None);
        assert_eq!(expand("{data}", body), None);
        assert_eq!(expand("{url}", "not json"), None);
    }

    #[test]
    fn links_cannot_become_commands_or_hide_where_they_go() {
        for link in [
            "/host.test/a",
            "/ban@host.test/a",
            "\\host.test/a",
            ".host.test/a",
            "@host.test/a",
            "https://twitch.tv@host.test/a",
            "twitch.tv@host.test/a",
            "https://host.test/\u{202E}gpj.cat",
            "https://host.test/a\u{200B}b",
        ] {
            assert!(!is_link(link), "{link}");
        }
    }

    #[tokio::test]
    async fn files_larger_than_the_limit_are_not_kept_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cat.png");
        std::fs::write(&path, [0; 10]).unwrap();
        let file = UploadFile::from_path(path);
        assert_eq!(file.read(10).await.unwrap().unwrap().len(), 10);
        assert!(file.read(9).await.unwrap().is_none());
        assert!(
            UploadFile::from_path(dir.path().into())
                .read(10)
                .await
                .is_err()
        );
    }

    #[test]
    fn only_links_are_accepted() {
        for link in ["https://host.test/a", "http://host.test", "host.test/a.png"] {
            assert!(is_link(link), "{link}");
        }
        for link in [
            "",
            "ok",
            "host.test",
            "javascript:alert(1)",
            "https://a.test b",
            "{\"a\":1}",
        ] {
            assert!(!is_link(link), "{link}");
        }
    }
}
