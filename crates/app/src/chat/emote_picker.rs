use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::{Placement, TestSupportExt};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ListAlignment, ListState, MouseDownEvent,
    ParentElement, Pixels, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, canvas, div, list, prelude::FluentBuilder, px, svg,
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
use crate::ui::motion;
use crate::ui::scroll::vertical_scrollbar;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};

pub(super) const PICKER_WIDTH: f32 = 376.;
const PICKER_HEIGHT: f32 = 312.;
const TABS_HEIGHT: f32 = 36.;
const SEARCH_HEIGHT: f32 = 32.;
const NAV_WIDTH: f32 = 56.;
const GRID_PADDING: f32 = 6.;
const ROW_GAP: u32 = 4;
const ROW_HEIGHT: f32 = 36.;
const IMAGE_HEIGHT: f32 = 28.;
const SEARCH_LIMIT: usize = 96;
const SWITCH_DURATION: Duration = Duration::from_millis(180);
const SWITCH_SLIDE: f32 = 12.;
const TAB_INDICATOR_INSET: f32 = 8.;

#[derive(Clone, Copy, PartialEq)]
enum Switch {
    Platform(f32),
    Category,
}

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
    switch: Option<Switch>,
    switch_generation: usize,
    nav_scroll: ScrollHandle,
    width: f32,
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
            switch: None,
            switch_generation: 0,
            nav_scroll: ScrollHandle::new(),
            width: PICKER_WIDTH,
            _subscriptions: subscriptions,
        };
        picker.rebuild(true, cx);
        picker
    }

    fn set_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.width != width {
            self.width = width;
            self.rebuild(true, cx);
        }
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
            (emotes, self.width - NAV_WIDTH - 1. - GRID_PADDING * 2.)
        } else {
            let results = search_emotes(catalog.completion_candidates(), &self.query);
            (
                sort_picker_emotes(&results, ratio_bucket_for_emote),
                self.width - GRID_PADDING * 2.,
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
        let index = |id: Option<EmoteProvider>| {
            self.platforms
                .iter()
                .position(|platform| Some(platform.id) == id)
        };
        let direction = match (index(self.platform), index(Some(provider))) {
            (Some(from), Some(to)) if to < from => -1.,
            _ => 1.,
        };
        self.begin_switch(Switch::Platform(direction));
        self.platform = Some(provider);
        self.category.clear();
        self.chosen = true;
        self.rebuild(true, cx);
    }

    fn select_category(&mut self, category: String, cx: &mut Context<Self>) {
        if self.category == category {
            return;
        }
        self.begin_switch(Switch::Category);
        self.category = category;
        self.chosen = true;
        self.rebuild(true, cx);
    }

    fn begin_switch(&mut self, switch: Switch) {
        self.switch = Some(switch);
        self.switch_generation += 1;
    }

    fn switch_offset(
        &self,
        moves: impl Fn(Switch) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (f32, Pixels, Pixels) {
        let Some(switch) = self.switch.filter(|switch| moves(*switch)) else {
            return (1., Pixels::ZERO, Pixels::ZERO);
        };
        let progress = motion::presence_progress(motion::presence(
            gpui_kit::ElementId::from(("emote-picker-switch", self.switch_generation)),
            true,
            motion::tailwind(SWITCH_DURATION),
            window,
            cx,
        ));
        let remaining = px(SWITCH_SLIDE) * (1. - progress);
        match switch {
            Switch::Platform(direction) => (progress, remaining * direction, Pixels::ZERO),
            Switch::Category => (progress, Pixels::ZERO, remaining * 0.5),
        }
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
                        .test_support()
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
                            this.border_1().border_color(palette.emote_zero_width)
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

    fn render_tabs(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let count = self.platforms.len().max(1) as f32;
        let active_index = self
            .platforms
            .iter()
            .position(|platform| Some(platform.id) == self.platform);
        let mut tabs = div()
            .relative()
            .h(px(TABS_HEIGHT))
            .flex_shrink_0()
            .flex()
            .border_b_1()
            .border_color(palette.border.opacity(0.8));
        for platform in self.platforms.iter() {
            let provider = platform.id;
            let active = self.platform == Some(provider);
            let id = SharedString::from(format!("picker-tab-{}", provider.label()));
            let color = motion::color(
                gpui_kit::ElementId::NamedChild(
                    std::sync::Arc::new(id.clone().into()),
                    "color".into(),
                ),
                if active {
                    palette.foreground
                } else {
                    palette.muted_foreground
                },
                motion::colors(),
                window,
                cx,
            );
            tabs = tabs.child(
                div()
                    .id(id)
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
                    .text_color(color)
                    .hover(move |style| style.text_color(palette.foreground))
                    .on_click(
                        cx.listener(move |picker, _, _, cx| picker.select_platform(provider, cx)),
                    )
                    .child(
                        svg()
                            .path(provider_icon(provider))
                            .size(px(16.))
                            .flex_shrink_0()
                            .text_color(color),
                    )
                    .child(
                        div()
                            .truncate()
                            .tw_text_xs()
                            .line_height(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(platform.label),
                    ),
            );
        }
        if let Some(index) = active_index {
            let position = motion::value(
                "picker-tab-indicator",
                index as f32,
                motion::tailwind(SWITCH_DURATION),
                window,
                cx,
            );
            tabs = tabs.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left(gpui_kit::relative(position / count))
                    .w(gpui_kit::relative(1. / count))
                    .px(px(TAB_INDICATOR_INSET))
                    .child(div().w_full().h(px(2.)).rounded_full().bg(palette.primary)),
            );
        }
        tabs.into_any_element()
    }

    fn render_nav(
        &self,
        platform: &EmotePickerPlatform,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.palette();
        let (opacity, _, _) =
            self.switch_offset(|switch| matches!(switch, Switch::Platform(_)), window, cx);
        let mut items = div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .opacity(opacity);
        for category in &platform.categories {
            let active = category.id == self.category;
            let id = category.id.clone();
            let label = SharedString::from(category.label.clone());
            let element_id = SharedString::from(format!("picker-category-{}", category.id));
            let ring = motion::color(
                gpui_kit::ElementId::NamedChild(
                    std::sync::Arc::new(element_id.clone().into()),
                    "ring".into(),
                ),
                if active {
                    palette.primary
                } else {
                    gpui_kit::transparent_black()
                },
                motion::colors(),
                window,
                cx,
            );
            items = items.child(
                div()
                    .id(element_id)
                    .size(px(32.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_2()
                    .border_color(ring)
                    .cursor_pointer()
                    .when(!active, |this| {
                        this.opacity(0.75)
                            .hover(move |style| style.border_color(palette.border).opacity(1.))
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
        div()
            .id("picker-categories")
            .w(px(NAV_WIDTH))
            .h_full()
            .flex_shrink_0()
            .py_1p5()
            .overflow_y_scroll()
            .track_scroll(&self.nav_scroll)
            .border_r_1()
            .border_color(palette.border.opacity(0.8))
            .child(items)
            .child(vertical_scrollbar(
                "picker-categories-scrollbar",
                &self.nav_scroll,
            ))
            .into_any_element()
    }

    fn render_grid(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let (opacity, x, y) = self.switch_offset(|_| true, window, cx);
        let content = if self.rows.is_empty() {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .tw_text_xs()
                .text_color(palette.muted_foreground)
                .child("None available.")
        } else {
            div()
                .size_full()
                .child(
                    list(
                        self.list.clone(),
                        cx.processor(|picker, index, window, cx| {
                            picker.render_row(index, window.scale_factor(), cx)
                        }),
                    )
                    .size_full(),
                )
                .child(vertical_scrollbar("picker-grid-scrollbar", &self.list))
        };
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .left(x)
            .top(y)
            .opacity(opacity)
            .child(content)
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        let current_width = self.width;
        let picker = cx.weak_entity();
        let measure = canvas(
            move |bounds, window, cx| {
                let width = f32::from(bounds.size.width);
                if width != current_width {
                    window.defer(cx, move |_, cx| {
                        let _ = picker.update(cx, |picker, cx| picker.set_width(width, cx));
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset(px(-1.));
        let body = if !self.query.is_empty() {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(self.render_grid(window, cx))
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
                .child(self.render_tabs(window, cx))
                .children(active.map(|platform| {
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(self.render_nav(platform, window, cx))
                        .child(self.render_grid(window, cx))
                }))
                .into_any_element()
        };
        div()
            .id("emote-picker")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .occlude()
            .test_support()
            .relative()
            .w_full()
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
            .child(measure)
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
