use std::sync::Arc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ListAlignment, ListState, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, list,
    prelude::FluentBuilder, px, svg,
};
use peepochat_emotes::picker::{
    emote_picker_cell_width_px, pack_emote_picker_rows, ratio_bucket_for_emote, sort_picker_emotes,
};
use peepochat_model::{CatalogEmote, EmoteProvider};

use crate::chat::row::lucide;
use crate::images::remote_image;
use crate::session::Room;
use crate::theme::ActivePalette;
use crate::ui::text::{ShadcnRadius, TailwindText};

const PICKER_WIDTH: f32 = 352.;
const PICKER_HEIGHT: f32 = 400.;
const CONTENT_PADDING: f32 = 8.;
const CELL_GAP: u32 = 2;
const CELL_HEIGHT: f32 = 36.;
const PROVIDER_ORDER: [EmoteProvider; 4] = [
    EmoteProvider::Twitch,
    EmoteProvider::SevenTv,
    EmoteProvider::Bttv,
    EmoteProvider::Ffz,
];

pub enum EmotePickerEvent {
    Pick(String),
    Dismiss,
}

enum PickerRow {
    Header(EmoteProvider),
    Emotes(Vec<Arc<CatalogEmote>>),
}

pub struct EmotePicker {
    room: Entity<Room>,
    search: Entity<InputState>,
    focus: FocusHandle,
    provider: Option<EmoteProvider>,
    rows: Vec<PickerRow>,
    list: ListState,
    catalog_version: Option<u64>,
    query: String,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EmotePickerEvent> for EmotePicker {}

impl Focusable for EmotePicker {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

fn provider_icon(provider: EmoteProvider) -> &'static str {
    match provider {
        EmoteProvider::Twitch => "brand/twitch.svg",
        EmoteProvider::SevenTv => "brand/7tv.svg",
        EmoteProvider::Bttv => "brand/bttv.svg",
        EmoteProvider::Ffz => "brand/ffz.svg",
    }
}

fn grouped(
    emotes: &[Arc<CatalogEmote>],
    query: &str,
) -> Vec<(EmoteProvider, Vec<Arc<CatalogEmote>>)> {
    let needle = query.trim().to_lowercase();
    PROVIDER_ORDER
        .iter()
        .filter_map(|provider| {
            let matching: Vec<Arc<CatalogEmote>> = emotes
                .iter()
                .filter(|emote| emote.provider == *provider)
                .filter(|emote| needle.is_empty() || emote.code.to_lowercase().contains(&needle))
                .cloned()
                .collect();
            (!matching.is_empty()).then(|| {
                (
                    *provider,
                    sort_picker_emotes(&matching, ratio_bucket_for_emote),
                )
            })
        })
        .collect()
}

fn picker_image_size(emote: &CatalogEmote, max_width: f32) -> (f32, f32) {
    const TARGET_HEIGHT: f32 = 28.;
    let Some(size) = emote
        .image
        .size_1x
        .filter(|size| size.width > 0 && size.height > 0)
    else {
        return (TARGET_HEIGHT, TARGET_HEIGHT);
    };
    let ratio = size.width as f32 / size.height as f32;
    let width = TARGET_HEIGHT * ratio;
    if width > max_width {
        (max_width, max_width / ratio)
    } else {
        (width, TARGET_HEIGHT)
    }
}

impl EmotePicker {
    pub fn new(room: Entity<Room>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search emotes"));
        search.update(cx, |input, cx| input.focus(window, cx));
        let subscriptions = vec![
            cx.subscribe_in(
                &search,
                window,
                |picker, _, event: &InputEvent, _, cx| match event {
                    InputEvent::Change => picker.rebuild(cx),
                    InputEvent::PressEnter { .. } => picker.pick_first(cx),
                    _ => {}
                },
            ),
            cx.observe(&room, |picker, _, cx| picker.rebuild(cx)),
        ];
        let mut picker = Self {
            room,
            search,
            focus: cx.focus_handle(),
            provider: None,
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(200.)),
            catalog_version: None,
            query: String::new(),
            _subscriptions: subscriptions,
        };
        picker.rebuild(cx);
        picker
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().to_string();
        let catalog = self.room.read(cx).catalog.clone();
        let version = catalog.version();
        if self.catalog_version == Some(version) && query == self.query && !self.rows.is_empty() {
            return;
        }
        self.catalog_version = Some(version);
        self.query = query;
        let width = (PICKER_WIDTH - CONTENT_PADDING * 2.) as u32;
        self.rows.clear();
        for (provider, emotes) in grouped(catalog.completion_candidates(), &self.query) {
            self.rows.push(PickerRow::Header(provider));
            for row in pack_emote_picker_rows(
                &emotes,
                |emote| ratio_bucket_for_emote(emote),
                width,
                CELL_GAP,
            ) {
                self.rows.push(PickerRow::Emotes(
                    row.items.into_iter().map(|item| item.emote).collect(),
                ));
            }
        }
        self.list.reset(self.rows.len());
        cx.notify();
    }

    fn pick_first(&mut self, cx: &mut Context<Self>) {
        let first = self.rows.iter().find_map(|row| match row {
            PickerRow::Emotes(emotes) => emotes.first().cloned(),
            PickerRow::Header(_) => None,
        });
        if let Some(emote) = first {
            cx.emit(EmotePickerEvent::Pick(emote.code.clone()));
        }
    }

    fn scroll_to_provider(&mut self, provider: EmoteProvider, cx: &mut Context<Self>) {
        self.provider = Some(provider);
        if let Some(index) = self
            .rows
            .iter()
            .position(|row| matches!(row, PickerRow::Header(candidate) if *candidate == provider))
        {
            self.list.scroll_to(gpui_kit::ListOffset {
                item_ix: index,
                offset_in_item: px(0.),
            });
        }
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            cx.stop_propagation();
            cx.emit(EmotePickerEvent::Dismiss);
        }
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        match &self.rows[index] {
            PickerRow::Header(provider) => div()
                .flex()
                .items_center()
                .gap_1p5()
                .px_1()
                .pt_2()
                .pb_1()
                .tw_text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.muted_foreground)
                .child(
                    svg()
                        .path(provider_icon(*provider))
                        .size(px(12.))
                        .text_color(palette.muted_foreground),
                )
                .child(provider.label())
                .into_any_element(),
            PickerRow::Emotes(emotes) => {
                let mut row = div().flex().gap(px(CELL_GAP as f32));
                for emote in emotes {
                    let width = emote_picker_cell_width_px(ratio_bucket_for_emote(emote)) as f32;
                    let (image_width, image_height) = picker_image_size(emote, width - 4.);
                    let code = emote.code.clone();
                    let url = emote.image.best_for_scale(2.0).to_owned();
                    row = row.child(
                        div()
                            .id(SharedString::from(format!(
                                "picker-{}-{}",
                                emote.provider.label(),
                                emote.id
                            )))
                            .w(px(width))
                            .h(px(CELL_HEIGHT))
                            .flex()
                            .items_center()
                            .justify_center()
                            .tw_rounded_md()
                            .cursor_pointer()
                            .hover(move |style| style.bg(palette.accent))
                            .tooltip({
                                let code = code.clone();
                                move |window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(code.clone())
                                        .build(window, cx)
                                }
                            })
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(EmotePickerEvent::Pick(code.clone()))
                            }))
                            .child(remote_image(url).w(px(image_width)).h(px(image_height))),
                    );
                }
                row.into_any_element()
            }
        }
    }
}

impl Render for EmotePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.palette();
        let providers: Vec<EmoteProvider> = self
            .rows
            .iter()
            .filter_map(|row| match row {
                PickerRow::Header(provider) => Some(*provider),
                PickerRow::Emotes(_) => None,
            })
            .collect();
        let active = self
            .provider
            .filter(|provider| providers.contains(provider))
            .or(providers.first().copied());
        let mut tabs = div().flex().gap_1().px_2().pb_2();
        for provider in providers.iter().copied() {
            let selected = active == Some(provider);
            tabs =
                tabs.child(
                    div()
                        .id(SharedString::from(format!(
                            "picker-tab-{}",
                            provider.label()
                        )))
                        .size(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .tw_rounded_md()
                        .cursor_pointer()
                        .map(|this| {
                            if selected {
                                this.bg(palette.accent)
                            } else {
                                this.hover(move |style| style.bg(palette.accent.opacity(0.6)))
                            }
                        })
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(provider.label())
                                .build(window, cx)
                        })
                        .on_click(cx.listener(move |picker, _, _, cx| {
                            picker.scroll_to_provider(provider, cx)
                        }))
                        .child(
                            svg()
                                .path(provider_icon(provider))
                                .size(px(16.))
                                .text_color(palette.foreground),
                        ),
                );
        }
        let body: AnyElement = if self.rows.is_empty() {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .tw_text_sm()
                .text_color(palette.muted_foreground)
                .child(lucide("face-slightly-smiling").size(px(20.)))
                .child(if self.query.trim().is_empty() {
                    "Emotes are still loading."
                } else {
                    "No emotes match your search."
                })
                .into_any_element()
        } else {
            list(
                self.list.clone(),
                cx.processor(|picker, index, _, cx| picker.render_row(index, cx)),
            )
            .flex_1()
            .min_h_0()
            .px(px(CONTENT_PADDING))
            .pb_2()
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
            .tw_rounded_lg()
            .border_1()
            .border_color(palette.foreground.opacity(0.1))
            .bg(palette.popover)
            .text_color(palette.popover_foreground)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(EmotePickerEvent::Dismiss)))
            .child(
                div().p_2().child(
                    Input::new(&self.search).h(px(32.)).prefix(
                        lucide("search")
                            .size(px(14.))
                            .text_color(palette.muted_foreground),
                    ),
                ),
            )
            .when(!providers.is_empty(), |this| this.child(tabs))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use peepochat_model::EmoteImage;

    fn emote(id: &str, code: &str, provider: EmoteProvider) -> Arc<CatalogEmote> {
        Arc::new(CatalogEmote {
            id: id.to_owned(),
            code: code.to_owned(),
            provider,
            image: EmoteImage {
                url_1x: String::new(),
                url_2x: None,
                url_4x: None,
                size_1x: None,
            },
            zero_width: false,
            listed: true,
            animated: None,
            owner: None,
            aliases: Vec::new(),
        })
    }

    #[test]
    fn groups_by_provider_and_filters_case_insensitively() {
        let emotes = vec![
            emote("1", "Kappa", EmoteProvider::Twitch),
            emote("2", "catJAM", EmoteProvider::SevenTv),
            emote("3", "OMEGALUL", EmoteProvider::Ffz),
            emote("4", "catKISS", EmoteProvider::Bttv),
        ];
        let all: Vec<EmoteProvider> = grouped(&emotes, "")
            .into_iter()
            .map(|(provider, _)| provider)
            .collect();
        assert_eq!(
            all,
            vec![
                EmoteProvider::Twitch,
                EmoteProvider::SevenTv,
                EmoteProvider::Bttv,
                EmoteProvider::Ffz
            ]
        );
        let cats = grouped(&emotes, "CAT");
        assert_eq!(cats.len(), 2);
        assert_eq!(cats[0].1[0].code, "catJAM");
        assert_eq!(cats[1].1[0].code, "catKISS");
    }
}
