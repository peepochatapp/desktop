use std::future::Future;
use std::path::PathBuf;
use std::sync::OnceLock;

use tokio::runtime::{Handle, Runtime};
use tokio::task::JoinHandle;

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
static HTTP: OnceLock<reqwest::Client> = OnceLock::new();
static HTTP_WITHOUT_REDIRECTS: OnceLock<reqwest::Client> = OnceLock::new();

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const USER_AGENT: &str = concat!("Peepochat-Desktop/", env!("CARGO_PKG_VERSION"));

pub fn init() -> anyhow::Result<()> {
    if RUNTIME.get().is_some() {
        return Ok(());
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .thread_name("peepochat-net")
        .enable_all()
        .build()?;
    let _ = RUNTIME.set(runtime);
    Ok(())
}

pub fn handle() -> Handle {
    match RUNTIME.get() {
        Some(runtime) => runtime.handle().clone(),
        None => panic!("runtime::init must be called before using the network runtime"),
    }
}

pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    handle().spawn(future)
}

struct AbortOnDrop<T>(JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub async fn run<F>(future: F) -> Result<F::Output, tokio::task::JoinError>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let mut job = AbortOnDrop(spawn(future));
    (&mut job.0).await
}

fn http_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(30))
        .pool_idle_timeout(std::time::Duration::from_secs(60))
}

pub fn http() -> reqwest::Client {
    HTTP.get_or_init(|| {
        http_builder()
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
    .clone()
}

pub fn http_without_redirects() -> anyhow::Result<reqwest::Client> {
    if let Some(client) = HTTP_WITHOUT_REDIRECTS.get() {
        return Ok(client.clone());
    }
    let client = http_builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    Ok(HTTP_WITHOUT_REDIRECTS.get_or_init(|| client).clone())
}

const BUILD_TWITCH_CLIENT_ID: &str = env!("PEEPOCHAT_BUILD_TWITCH_CLIENT_ID");

pub fn twitch_client_id() -> String {
    std::env::var("PEEPOCHAT_TWITCH_CLIENT_ID")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| BUILD_TWITCH_CLIENT_ID.to_string())
}

fn dir_from_env(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

pub fn config_dir() -> PathBuf {
    dir_from_env("PEEPOCHAT_CONFIG_DIR").unwrap_or_else(|| {
        dirs::config_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("peepochat")
    })
}

pub fn cache_dir() -> PathBuf {
    dir_from_env("PEEPOCHAT_CACHE_DIR").unwrap_or_else(|| {
        dirs::cache_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("peepochat")
    })
}
