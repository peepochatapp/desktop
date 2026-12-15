use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::base::Placement;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ListAlignment, ListState, MouseDownEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div, list, prelude::FluentBuilder, px, svg,
};
use peepochat_emotes::picker::{
    EmotePickerPlatform, default_picker_selection, emote_picker_cell_width_px,
    find_picker_category, pack_emote_picker_rows, ratio_bucket_for_emote, sort_picker_emotes,
};
use peepochat_model::{CatalogEmote, EmoteProvider};

use crate::chat::emote_tooltip::{EmoteTooltip, provider_icon};
use crate::chat::row::lucide;
use crate::images::remote_image;
use crate::session::{Room, Session};
use crate::theme::{ActivePalette, Palette};
use crate::ui::menu::{self, TriggerBounds};
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};

const PICKER_WIDTH: f32 = 376.;
const PICKER_HEIGHT: f32 = 312.;
const TABS_HEIGHT: f32 = 36.;
const SEARCH_HEIGHT: f32 = 32.;
const NAV_WIDTH: f32 = 56.;
const GRID_PADDING: f32 = 6.;
const ROW_GAP: u32 = 4;
const ROW_HEIGHT: f32 = 36.;
const IMAGE_HEIGHT: f32 = 28.;
const SEARCH_LIMIT: usize = 96;

pub enum EmotePickerEvent {
    Pick(String),
    Menu(super::emote_card::EmoteMenu),
    Dismiss,
}

pub struct EmotePicker {
    session: Entity<Session>,
    room: Entity<Room>,
    search: Entity<InputState>,
    focus: FocusHandle,
    platforms: Arc<Vec<EmotePickerPlatform>>,
    picker_revision: Option<u64>,
    platform: Option<EmoteProvider>,
    category: String,
    chosen: bool,
    query: String,
    catalog_version: Option<u64>,
    rows: Vec<Vec<Arc<CatalogEmote>>>,
    list: ListState,
    trigger: TriggerBounds,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EmotePickerEvent> for EmotePicker {}

impl Focusable for EmotePicker {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

fn search_emotes(emotes: &[Arc<CatalogEmote>], query: &str) -> Vec<Arc<CatalogEmote>> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    emotes
        .iter()
        .filter(|emote| emote.code.to_lowercase().contains(&needle))
        .filter(|emote| seen.insert(emote.code.as_str()))
        .take(SEARCH_LIMIT)
        .cloned()
        .collect()
}

fn resolve_category(platform: &EmotePickerPlatform, category: &str) -> String {
    platform
        .categories
        .iter()
        .find(|candidate| candidate.id == category)
        .or_else(|| platform.categories.first())
        .map(|category| category.id.clone())
        .unwrap_or_default()
}

fn picker_image_size(emote: &CatalogEmote, max_width: f32) -> (f32, f32) {
    let Some(size) = emote
        .image
        .size_1x
        .filter(|size| size.width > 0 && size.height > 0)
    else {
        return (IMAGE_HEIGHT, IMAGE_HEIGHT);
    };
    let ratio = size.width as f32 / size.height as f32;
    let width = IMAGE_HEIGHT * ratio;
    if width > max_width {
        (max_width, max_width / ratio)
    } else {
        (width, IMAGE_HEIGHT)
    }
}

fn icon_image(
    url: Option<&str>,
    provider: EmoteProvider,
    size: f32,
    palette: &Palette,
) -> AnyElement {
    match url.filter(|url| !url.is_empty()) {
        Some(url) => remote_image(url.to_owned())
            .size(px(size))
            .corner_radius(px(size / 2.))
            .into_any_element(),
        None => svg()
            .path(provider_icon(provider))
            .size(px(size * 0.75))
            .text_color(palette.foreground)
            .into_any_element(),
    }
}

impl EmotePicker {
    pub fn new(
        session: Entity<Session>,
        room: Entity<Room>,
        trigger: TriggerBounds,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search…"));
        search.update(cx, |input, cx| input.focus(window, cx));
        let subscriptions = vec![
            cx.subscribe_in(
                &search,
                window,
                |picker, _, event: &InputEvent, _, cx| match event {
                    InputEvent::Change => picker.rebuild(false, cx),
                    InputEvent::PressEnter { .. } => picker.pick_first(cx),
                    _ => {}
                },
            ),
            cx.observe(&room, |picker, _, cx| picker.rebuild(false, cx)),
        ];
        let mut picker = Self {
            session,
            room,
            search,
            focus: cx.focus_handle(),
            platforms: Arc::default(),
            picker_revision: None,
            platform: None,
            category: String::new(),
            chosen: false,
            query: String::new(),
            catalog_version: None,
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(200.)),
            trigger,
            _subscriptions: subscriptions,
        };
        picker.rebuild(true, cx);
        picker
    }

    fn rebuild(&mut self, force: bool, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_string();
        let (login, picker_revision, catalog) = {
            let room = self.room.read(cx);
            (
                room.login.clone(),
                room.picker_revision,
                room.catalog.clone(),
            )
        };
        let platforms_changed = self.picker_revision != Some(picker_revision);
        let catalog_changed = self.catalog_version != Some(catalog.version());
        let query_changed = query != self.query;
        if !force && !platforms_changed && !(catalog_changed && !query.is_empty()) && !query_changed
        {
            return;
        }
        if platforms_changed {
            self.platforms = Arc::new(self.session.read(cx).picker_platforms(&login, cx));
            self.picker_revision = Some(picker_revision);
        }
        self.catalog_version = Some(catalog.version());
        self.query = query;

        let selected = self
            .platform
            .filter(|_| self.chosen)
            .and_then(|id| self.platforms.iter().find(|platform| platform.id == id));
        match selected {
            Some(platform) => self.category = resolve_category(platform, &self.category),
            None => match default_picker_selection(&self.platforms) {
                Some(selection) => {
                    self.platform = Some(selection.platform_id);
                    self.category = selection.category_id;
                }
                None => {
                    self.platform = None;
                    self.category.clear();
                }
            },
        }

        let (emotes, width) = if self.query.is_empty() {
            let emotes = self
                .platform
                .and_then(|platform| {
                    find_picker_category(&self.platforms, platform, &self.category)
                })
                .map(|category| category.emotes.clone())
                .unwrap_or_default();
            (emotes, PICKER_WIDTH - NAV_WIDTH - 1. - GRID_PADDING * 2.)
        } else {
            let results = search_emotes(catalog.completion_candidates(), &self.query);
            (
                sort_picker_emotes(&results, ratio_bucket_for_emote),
                PICKER_WIDTH - GRID_PADDING * 2.,
            )
        };
        self.rows = pack_emote_picker_rows(
            &emotes,
            |emote| ratio_bucket_for_emote(emote),
            width as u32,
            ROW_GAP,
        )
        .into_iter()
        .map(|row| row.items.into_iter().map(|item| item.emote).collect())
        .collect();
        self.list.reset(self.rows.len());
        cx.notify();
    }

    fn select_platform(&mut self, provider: EmoteProvider, cx: &mut Context<Self>) {
        if self.platform == Some(provider) {
            return;
        }
        self.platform = Some(provider);
        self.category.clear();
        self.chosen = true;
        self.rebuild(true, cx);
    }

    fn select_category(&mut self, category: String, cx: &mut Context<Self>) {
        if self.category == category {
            return;
        }
        self.category = category;
        self.chosen = true;
        self.rebuild(true, cx);
    }

    fn pick_first(&mut self, cx: &mut Context<Self>) {
        if let Some(emote) = self.rows.first().and_then(|row| row.first()) {
            cx.emit(EmotePickerEvent::Pick(emote.code.clone()));
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            cx.stop_propagation();
            cx.emit(EmotePickerEvent::Dismiss);
        }
    }

    fn render_row(&self, index: usize, scale_factor: f32, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let mut row = div()
            .w_full()
            .h(px(ROW_HEIGHT + ROW_GAP as f32))
            .pb(px(ROW_GAP as f32))
            .when(index == 0, |this| {
                this.pt(px(GRID_PADDING))
                    .h(px(ROW_HEIGHT + ROW_GAP as f32 + GRID_PADDING))
            })
            .px(px(GRID_PADDING))
            .flex()
            .justify_center()
            .gap(px(ROW_GAP as f32));
        for emote in &self.rows[index] {
            let width = emote_picker_cell_width_px(ratio_bucket_for_emote(emote)) as f32;
            let (image_width, image_height) = picker_image_size(emote, width - 4.);
            let code = emote.code.clone();
            let selected = emote.clone();
            let url = emote.image.best_for_scale(scale_factor).to_owned();
            row =
                row.child(
                    div()
                        .id(SharedString::from(format!(
                            "picker-{}-{}",
                            emote.provider.label(),
                            emote.id
                        )))
                        .w(px(width))
                        .h(px(ROW_HEIGHT))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .overflow_hidden()
                        .tw_rounded_md()
                        .bg(palette.muted.opacity(0.15))
                        .when(emote.zero_width, |this| {
                            this.border_1().border_color(gpui_kit::rgb(0xdcaa32))
                        })
                        .cursor_pointer()
                        .hover(move |style| style.bg(palette.muted.opacity(0.5)))
                        .on_mouse_down(
                            gpui_kit::MouseButton::Right,
                            cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let target = super::emote_card::Target::new(
                                    &selected.to_emote(0..0),
                                    Some(&selected),
                                );
                                cx.emit(EmotePickerEvent::Menu(super::emote_card::EmoteMenu {
                                    target: std::rc::Rc::new(target),
                                    position: event.position,
                                }));
                            }),
                        )
                        .app_tooltip(EmoteTooltip::from_catalog(emote).into_tooltip())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(EmotePickerEvent::Pick(code.clone()))
                        }))
                        .child(remote_image(url).w(px(image_width)).h(px(image_height))),
                );
        }
        row.into_any_element()
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let mut tabs = div()
            .h(px(TABS_HEIGHT))
            .flex_shrink_0()
            .flex()
            .border_b_1()
            .border_color(palette.border.opacity(0.8));
        for platform in self.platforms.iter() {
            let provider = platform.id;
            let active = self.platform == Some(provider);
            tabs = tabs.child(
                div()
                    .id(SharedString::from(format!(
                        "picker-tab-{}",
                        provider.label()
                    )))
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_1p5()
                    .px_2()
                    .cursor_pointer()
                    .text_color(if active {
                        palette.foreground
                    } else {
                        palette.muted_foreground
                    })
                    .hover(move |style| style.text_color(palette.foreground))
                    .on_click(
                        cx.listener(move |picker, _, _, cx| picker.select_platform(provider, cx)),
                    )
                    .child(
                        svg()
                            .path(provider_icon(provider))
                            .size(px(16.))
                            .flex_shrink_0()
                            .text_color(if active {
                                palette.foreground
                            } else {
                                palette.muted_foreground
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .tw_text_xs()
                            .line_height(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(platform.label),
                    )
                    .when(active, |this| {
                        this.child(
                            div()
                                .absolute()
                                .left(px(8.))
                                .right(px(8.))
                                .bottom_0()
                                .h(px(2.))
                                .rounded_full()
                                .bg(palette.primary),
                        )
                    }),
            );
        }
        tabs.into_any_element()
    }

    fn render_nav(&self, platform: &EmotePickerPlatform, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let mut nav = div()
            .id("picker-categories")
            .w(px(NAV_WIDTH))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .py_1p5()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(palette.border.opacity(0.8));
        for category in &platform.categories {
            let active = category.id == self.category;
            let id = category.id.clone();
            let label = SharedString::from(category.label.clone());
            nav = nav.child(
                div()
                    .id(SharedString::from(format!(
                        "picker-category-{}",
                        category.id
                    )))
                    .size(px(32.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_2()
                    .cursor_pointer()
                    .map(|this| {
                        if active {
                            this.border_color(palette.primary)
                        } else {
                            this.border_color(gpui_kit::transparent_black())
                                .opacity(0.75)
                                .hover(move |style| style.border_color(palette.border).opacity(1.))
                        }
                    })
                    .app_tooltip(
                        Tooltip::text(label)
                            .placement(Placement::Right)
                            .offset(px(8.)),
                    )
                    .on_click(
                        cx.listener(move |picker, _, _, cx| picker.select_category(id.clone(), cx)),
                    )
                    .child(icon_image(
                        category.icon_url.as_deref(),
                        category.provider,
                        24.,
                        &palette,
                    )),
            );
        }
        nav.into_any_element()
    }

    fn render_grid(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        if self.rows.is_empty() {
            return div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .tw_text_xs()
                .text_color(palette.muted_foreground)
                .child("None available.")
                .into_any_element();
        }
        list(
            self.list.clone(),
            cx.processor(|picker, index, window, cx| {
                picker.render_row(index, window.scale_factor(), cx)
            }),
        )
        .flex_1()
        .min_w_0()
        .h_full()
        .into_any_element()
    }

    fn render_message(&self, message: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .tw_text_sm()
            .text_color(palette.muted_foreground)
            .child(message)
            .into_any_element()
    }
}

impl Render for EmotePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        let body = if !self.query.is_empty() {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(self.render_grid(cx))
                .into_any_element()
        } else if self.platforms.is_empty() {
            self.render_message("Emotes load after the channel connects.", cx)
        } else {
            let platforms = self.platforms.clone();
            let active = self
                .platform
                .and_then(|id| platforms.iter().find(|platform| platform.id == id));
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.render_tabs(cx))
                .children(active.map(|platform| {
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(self.render_nav(platform, cx))
                        .child(self.render_grid(cx))
                }))
                .into_any_element()
        };
        div()
            .id("emote-picker")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .occlude()
            .w(px(PICKER_WIDTH))
            .max_w_full()
            .h(px(PICKER_HEIGHT))
            .flex()
            .flex_col()
            .overflow_hidden()
            .tw_rounded_md()
            .border_1()
            .border_color(palette.border)
            .bg(palette.popover)
            .text_color(palette.popover_foreground)
            .shadow_md()
            .on_mouse_down_out(cx.listener(|picker, event: &MouseDownEvent, _, cx| {
                if !menu::contains(&picker.trigger, event.position) {
                    cx.emit(EmotePickerEvent::Dismiss)
                }
            }))
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(body)
            .child(
                div()
                    .h(px(SEARCH_HEIGHT))
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(palette.border.opacity(0.8))
                    .child(
                        Input::new(&self.search)
                            .appearance(false)
                            .h(px(SEARCH_HEIGHT))
                            .tw_text_sm()
                            .prefix(
                                lucide("search")
                                    .size(px(14.))
                                    .text_color(palette.muted_foreground),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use peepochat_model::{EmoteCategory, EmoteImage};

    fn emote(id: &str, code: &str, provider: EmoteProvider) -> Arc<CatalogEmote> {
        Arc::new(CatalogEmote {
            id: id.to_owned(),
            code: code.to_owned(),
            provider,
            image: EmoteImage::single(String::new()),
            zero_width: false,
            listed: true,
            animated: None,
            owner: None,
            aliases: Vec::new(),
        })
    }

    #[test]
    fn search_filters_case_insensitively_and_dedupes_codes() {
        let emotes = vec![
            emote("1", "catJAM", EmoteProvider::SevenTv),
            emote("2", "Kappa", EmoteProvider::Twitch),
            emote("3", "catJAM", EmoteProvider::Bttv),
            emote("4", "CatKiss", EmoteProvider::Ffz),
        ];
        let codes: Vec<_> = search_emotes(&emotes, " CAT ")
            .into_iter()
            .map(|emote| (emote.code.clone(), emote.provider))
            .collect();
        assert_eq!(
            codes,
            vec![
                ("catJAM".to_owned(), EmoteProvider::SevenTv),
                ("CatKiss".to_owned(), EmoteProvider::Ffz)
            ]
        );
        assert!(search_emotes(&emotes, "   ").is_empty());
    }

    #[test]
    fn invalid_category_falls_back_to_the_first() {
        let category = |id: &str| EmoteCategory {
            id: id.to_owned(),
            label: id.to_owned(),
            provider: EmoteProvider::Bttv,
            icon_url: None,
            emotes: Vec::new(),
        };
        let platform = EmotePickerPlatform {
            id: EmoteProvider::Bttv,
            label: "BTTV",
            categories: vec![category("a"), category("b")],
        };
        assert_eq!(resolve_category(&platform, "b"), "b");
        assert_eq!(resolve_category(&platform, "missing"), "a");
    }
}
