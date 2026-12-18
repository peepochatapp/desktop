mod open_graph;
mod sites;
mod tooltip;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{App, Global, Subscription, Task};
use parking_lot::RwLock;
use url::Url;

pub use open_graph::LinkPreview;
pub use sites::{BUILTIN_SITES, CustomSite, LinkPreviewSettings, PreviewRequest};
pub use tooltip::tooltip;

use crate::runtime;
use crate::ui_state::UiPrefs;

const HOVER_DELAY: Duration = Duration::from_millis(150);
const PREVIEW_TTL: Duration = Duration::from_secs(60 * 60);
const FAILURE_TTL: Duration = Duration::from_secs(60);
const MAX_ENTRIES: usize = 256;

#[derive(Debug, Clone, PartialEq)]
pub enum PreviewStatus {
    Loading,
    Ready(Rc<LinkPreview>),
    Failed,
}

struct Entry {
    status: PreviewStatus,
    updated: Instant,
}

impl Entry {
    fn is_expired(&self, now: Instant) -> bool {
        let ttl = match self.status {
            PreviewStatus::Loading => return false,
            PreviewStatus::Ready(_) => PREVIEW_TTL,
            PreviewStatus::Failed => FAILURE_TTL,
        };
        now.duration_since(self.updated) >= ttl
    }
}

#[derive(Default)]
struct PreviewStore {
    entries: HashMap<Url, Entry>,
}

impl Global for PreviewStore {}

impl PreviewStore {
    fn insert(&mut self, url: Url, status: PreviewStatus, now: Instant) {
        self.entries.insert(
            url,
            Entry {
                status,
                updated: now,
            },
        );
        if self.entries.len() <= MAX_ENTRIES {
            return;
        }
        self.entries.retain(|_, entry| !entry.is_expired(now));
        while self.entries.len() > MAX_ENTRIES {
            let oldest = self
                .entries
                .iter()
                .filter(|(_, entry)| entry.status != PreviewStatus::Loading)
                .min_by_key(|(_, entry)| entry.updated)
                .map(|(url, _)| url.clone());
            let Some(oldest) = oldest else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }
}

pub fn untrusted_domain(link: &str, cx: &App) -> Option<String> {
    UiPrefs::state(cx).link_previews.untrusted_domain(link)
}

pub fn trust(link: &str, cx: &mut App) -> Option<String> {
    let mut trusted = None;
    UiPrefs::update(cx, |state| trusted = state.link_previews.trust(link));
    cx.refresh_windows();
    trusted
}

fn status(url: &Url, cx: &App) -> PreviewStatus {
    cx.try_global::<PreviewStore>()
        .and_then(|store| store.entries.get(url))
        .map_or(PreviewStatus::Loading, |entry| entry.status.clone())
}

fn hovered(url: &Url, cx: &mut App) -> Option<Task<()>> {
    let store = cx.default_global::<PreviewStore>();
    let now = Instant::now();
    if store
        .entries
        .get(url)
        .is_some_and(|entry| entry.is_expired(now))
    {
        store.entries.remove(url);
    }
    if store.entries.contains_key(url) {
        return None;
    }
    let url = url.clone();
    Some(cx.spawn(async move |cx| {
        cx.background_executor().timer(HOVER_DELAY).await;
        cx.update(|cx| load(url, cx));
    }))
}

fn load(url: Url, cx: &mut App) {
    if !allows_request(&url, cx) {
        return;
    }
    let store = cx.default_global::<PreviewStore>();
    if store.entries.contains_key(&url) {
        return;
    }
    store.insert(url.clone(), PreviewStatus::Loading, Instant::now());
    let (settings, subscription) = live_settings(cx);
    let job = runtime::spawn(request(url.clone(), settings));
    cx.spawn(async move |cx| {
        let result = match job.await {
            Ok(result) => result,
            Err(error) => Err(error.into()),
        };
        drop(subscription);
        cx.update(|cx| match result {
            Ok(preview) => finish(url, PreviewStatus::Ready(Rc::new(preview)), cx),
            Err(error) => {
                tracing::debug!(host = url.host_str(), %error, "link preview failed");
                if allows_request(&url, cx) {
                    finish(url, PreviewStatus::Failed, cx);
                } else {
                    cx.default_global::<PreviewStore>().entries.remove(&url);
                }
            }
        });
    })
    .detach();
}

fn allows_request(url: &Url, cx: &App) -> bool {
    UiPrefs::state(cx).link_previews.allows_request(url)
}

fn live_settings(cx: &mut App) -> (Arc<RwLock<LinkPreviewSettings>>, Subscription) {
    let settings = Arc::new(RwLock::new(UiPrefs::state(cx).link_previews.clone()));
    let live = settings.clone();
    let subscription = cx.observe_global::<UiPrefs>(move |cx| {
        live.write().clone_from(&UiPrefs::state(cx).link_previews);
    });
    (settings, subscription)
}

#[cfg(not(test))]
async fn request(
    url: Url,
    settings: Arc<RwLock<LinkPreviewSettings>>,
) -> anyhow::Result<LinkPreview> {
    let http = runtime::http_without_redirects()?;
    open_graph::fetch(&http, url, |url| settings.read().allows_request(url)).await
}

#[cfg(test)]
async fn request(_: Url, _: Arc<RwLock<LinkPreviewSettings>>) -> anyhow::Result<LinkPreview> {
    std::future::pending().await
}

fn finish(url: Url, status: PreviewStatus, cx: &mut App) {
    cx.default_global::<PreviewStore>()
        .insert(url, status, Instant::now());
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::inline_flow::{TextSpan, inline_flow};
    use crate::theme::{ColorScheme, ThemeMode, apply_theme};
    use crate::ui::tooltip::{TooltipLayer, is_tooltip_shown};
    use crate::ui_state::UiStateStore;
    use gpui_kit::{
        Context, Entity, IntoElement, Modifiers, ParentElement, Render, Styled, TestAppContext,
        VisualTestContext, Window, div, point, px,
    };

    const LINK: &str = "https://example.com/videos/1";

    fn preview(title: &str) -> PreviewStatus {
        PreviewStatus::Ready(Rc::new(LinkPreview {
            title: Some(title.into()),
            ..Default::default()
        }))
    }

    fn url(index: usize) -> Url {
        Url::parse(&format!("https://example.com/{index}")).unwrap()
    }

    #[test]
    fn store_stays_bounded_and_keeps_pending_requests() {
        let mut store = PreviewStore::default();
        let start = Instant::now();
        store.insert(url(0), PreviewStatus::Loading, start);
        for index in 1..=MAX_ENTRIES {
            let at = start + Duration::from_millis(index as u64);
            store.insert(url(index), preview("a"), at);
        }
        assert_eq!(store.entries.len(), MAX_ENTRIES);
        assert!(store.entries.contains_key(&url(0)));
        assert!(!store.entries.contains_key(&url(1)));
        assert!(store.entries.contains_key(&url(MAX_ENTRIES)));
    }

    #[test]
    fn failures_expire_before_previews() {
        let now = Instant::now();
        let expired = |status, age| {
            Entry {
                status,
                updated: now,
            }
            .is_expired(now + age)
        };
        assert!(!expired(PreviewStatus::Loading, PREVIEW_TTL * 2));
        assert!(expired(PreviewStatus::Failed, FAILURE_TTL));
        assert!(!expired(preview("a"), FAILURE_TTL));
        assert!(expired(preview("a"), PREVIEW_TTL));
    }

    struct Links {
        tooltips: Entity<TooltipLayer>,
    }

    impl Render for Links {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(
                    inline_flow("links", "Outfit", px(13.), px(18.)).items([TextSpan::new(
                        LINK,
                        gpui_kit::black(),
                    )
                    .tooltip(Rc::new(|cx: &App| tooltip(LINK, cx)))
                    .into()]),
                )
                .child(self.tooltips.clone())
        }
    }

    fn hover(x: f32, y: f32, cx: &mut VisualTestContext) -> bool {
        cx.simulate_mouse_move(point(px(x), px(y)), None, Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| is_tooltip_shown(window, cx))
    }

    fn pending(cx: &mut VisualTestContext) -> usize {
        cx.update(|_, cx| cx.default_global::<PreviewStore>().entries.len())
    }

    #[gpui_kit::test]
    fn hovering_requests_a_preview_only_when_enabled(cx: &mut TestAppContext) {
        runtime::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            UiPrefs::init(UiStateStore::new(dir.path().into()), cx);
            apply_theme(
                ThemeMode::Dark,
                ColorScheme::Gray,
                cx.window_appearance(),
                None,
                cx,
            );
        });
        let window = cx.add_window(|window, cx| Links {
            tooltips: TooltipLayer::new(window, cx),
        });
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        assert!(!hover(5., 5., cx));
        hover(5., 300., cx);
        cx.update(|window, cx| {
            UiPrefs::update(cx, |state| {
                state.link_previews.enabled = true;
                state
                    .link_previews
                    .custom_sites
                    .push(CustomSite::new("example.com").unwrap());
            });
            window.refresh();
        });
        cx.run_until_parked();

        assert!(hover(5., 5., cx));
        assert!(!hover(5., 300., cx));
        cx.executor().advance_clock(HOVER_DELAY * 2);
        cx.run_until_parked();
        assert_eq!(pending(cx), 0);

        assert!(hover(5., 5., cx));
        assert_eq!(pending(cx), 0);
        let request = cx.update(|_, cx| {
            UiPrefs::state(cx)
                .link_previews
                .request_for(LINK)
                .unwrap()
                .url
        });
        cx.update(|_, cx| assert_eq!(status(&request, cx), PreviewStatus::Loading));
        cx.update(|_, cx| finish(request.clone(), preview("Video"), cx));
        cx.executor().advance_clock(HOVER_DELAY * 2);
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(is_tooltip_shown(window, cx));
            assert_eq!(status(&request, cx), preview("Video"));
            assert!(hovered(&request, cx).is_none());
        });
    }

    #[gpui_kit::test]
    fn settings_changes_apply_to_pending_requests(cx: &mut TestAppContext) {
        runtime::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let link = Url::parse(LINK).unwrap();
        let set = |change: fn(&mut LinkPreviewSettings), cx: &mut TestAppContext| {
            cx.update(|cx| UiPrefs::update(cx, |state| change(&mut state.link_previews)));
        };
        let entries = |cx: &mut TestAppContext| {
            cx.update(|cx| cx.default_global::<PreviewStore>().entries.len())
        };
        cx.update(|cx| UiPrefs::init(UiStateStore::new(dir.path().into()), cx));
        set(
            |settings| {
                settings.enabled = true;
                settings.add_site("example.com").unwrap();
            },
            cx,
        );

        for disable in [
            (|settings| settings.enabled = false) as fn(&mut LinkPreviewSettings),
            |settings| {
                settings.thumbnail = false;
                settings.title = false;
                settings.creator = false;
                settings.description = false;
            },
            |settings| settings.custom_sites.clear(),
        ] {
            let before = cx.update(|cx| UiPrefs::state(cx).link_previews.clone());
            let (live, _subscription) = cx.update(live_settings);
            cx.run_until_parked();
            assert!(live.read().allows_request(&link));
            let pending = cx.update(|cx| hovered(&link, cx)).unwrap();
            set(disable, cx);
            cx.executor().advance_clock(HOVER_DELAY * 2);
            cx.run_until_parked();
            assert_eq!(entries(cx), 0);
            assert!(!live.read().allows_request(&link));
            drop(pending);
            cx.update(|cx| UiPrefs::update(cx, |state| state.link_previews = before));
        }

        let _pending = cx.update(|cx| hovered(&link, cx)).unwrap();
        cx.executor().advance_clock(HOVER_DELAY * 2);
        cx.run_until_parked();
        assert_eq!(entries(cx), 1);
    }
}
