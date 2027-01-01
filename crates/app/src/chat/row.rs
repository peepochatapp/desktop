use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::Icon;
use gpui_kit::{
    AnyElement, App, Div, FontWeight, Hsla, InteractiveElement, IntoElement, MouseDownEvent,
    ParentElement, Pixels, Rgba, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use peepochat_config::{
    ClockFormat, DeletedMessagesBehavior, GifMessageAppearance, MessageQuickActionId,
    MessageQuickActionsConfig,
};
use peepochat_emotes::catalog::EmoteCatalog;
use peepochat_emotes::hydrate::{
    HydrateOptions, hydrate_message_emotes, hydrate_system_message_details,
};
use peepochat_emotes::tokens::tokenize_body;
use peepochat_model::{
    AutomodHeldMessage, AutomodHeldStatus, BLOCKED_USER_DISPLAY_NAME, BlockedUsers, BodyToken,
    ChatGif, ChatMessage, ChatReply, Emote, ModActionKind, NoticeActor, SelfChatState,
    SuspiciousUserMessage, SuspiciousUserStatus, SystemEventKind, SystemMessage, TimelineEntry,
    TimelineItem,
};
use peepochat_twitch::badges::BadgeCatalog;
use peepochat_twitch::moderation::permissions::{
    AccountContext, ModerationTarget, can_delete_message_in_channel, can_moderate_target,
    has_moderation_scope,
};
use peepochat_twitch::rcw::ResolvedMemberBadge;

use super::emote_card::{EmoteHandler, EmoteMenu, Target};
use super::emote_tooltip::{EmoteTooltip, catalog_entry};
use super::hover_overlay::{HoverOverlay, hover_overlay};
use super::inline_flow::{Atom, FlowClickHandler, FlowItem, FlowSelectable, TextSpan, inline_flow};
use super::link_menu::{LinkHandler, LinkMenu};
use super::presentation::{ChatMetrics, format_timestamp, readable_username_color};
use super::selection::ChatSelection;
use crate::images::{ImageStore, remote_image};
use crate::link_previews;
use crate::session::{Room, Session};
use crate::theme::{Palette, parse_hex_color, radius};
use crate::ui::button::surface;
use crate::ui::menu::{TriggerBounds, capture_bounds};
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use gpui_kit::MouseButton;

pub fn lucide(name: &str) -> Icon {
    Icon::default().path(SharedString::from(format!("icons/{name}.svg")))
}

#[derive(Clone)]
pub struct UserTarget {
    pub user_id: Option<String>,
    pub login: String,
    pub display_name: String,
}

pub type UserHandler = Box<dyn Fn(UserTarget, gpui_kit::Point<Pixels>, &mut Window, &mut App)>;
pub type MessageHandler = Box<dyn Fn(Arc<ChatMessage>, &mut Window, &mut App)>;
pub type BanHandler = Box<dyn Fn(Arc<ChatMessage>, Option<u64>, &mut Window, &mut App)>;
pub type AutomodHandler = Box<dyn Fn(Arc<AutomodHeldMessage>, bool, &mut Window, &mut App)>;
pub type MessageMenuHandler = Box<
    dyn Fn(
        Arc<ChatMessage>,
        gpui_kit::Point<Pixels>,
        Option<gpui_kit::Bounds<Pixels>>,
        &mut Window,
        &mut App,
    ),
>;

const SCOPE_MANAGE_AUTOMOD: &str = "moderator:manage:automod";

pub struct RowMenus {
    pub emote: EmoteHandler,
    pub link: LinkHandler,
    pub timeout: MessageMenuHandler,
}

pub struct RowCallbacks {
    pub open_user: UserHandler,
    pub menus: RowMenus,
    pub reply: MessageHandler,
    pub delete: MessageHandler,
    pub ban: BanHandler,
    pub automod: AutomodHandler,
    pub automod_pending: Rc<std::cell::RefCell<HashMap<String, bool>>>,
}

pub(crate) type JumpHandler = Rc<dyn Fn(&str, &mut Window, &mut App)>;
type HighlightRanges = Box<dyn Fn(&str) -> Vec<Range<usize>>>;

pub(crate) struct SearchPresentation {
    pub channel_label: Option<String>,
    pub highlights: HighlightRanges,
}

pub struct RowEnv {
    pub(crate) search: Option<SearchPresentation>,
    pub(crate) jump: Option<JumpHandler>,
    pub palette: Palette,
    pub metrics: ChatMetrics,
    pub font_family: SharedString,
    pub timestamp_clock: Option<ClockFormat>,
    pub deleted_behavior: DeletedMessagesBehavior,
    pub gif_appearance: GifMessageAppearance,
    pub alternating_rows: bool,
    pub separators: bool,
    pub badges: Arc<BadgeCatalog>,
    pub member_badges: Arc<HashMap<String, ResolvedMemberBadge>>,
    pub show_twitch_badges: bool,
    pub show_member_badges: bool,
    pub quick_actions: MessageQuickActionsConfig,
    pub moderation: ModerationContext,
    pub nicknames: Arc<HashMap<String, String>>,
    pub chatter_colors: Rc<std::cell::RefCell<indexmap::IndexMap<String, String>>>,
    pub scale_factor: f32,
    pub callbacks: Rc<RowCallbacks>,
    pub name_colors: std::cell::RefCell<HashMap<String, Option<Hsla>>>,
    pub selection: ChatSelection,
    pub hidden_users: Option<Arc<BlockedUsers>>,
    pub catalog: Arc<EmoteCatalog>,
}

#[derive(Clone, Default)]
pub struct ModerationContext {
    pub account: Option<AccountContext>,
    pub broadcaster_id: Option<String>,
    pub channel_login: String,
    pub self_state: Option<SelfChatState>,
}

impl ModerationContext {
    pub fn new(session: &Session, room: &Room) -> Self {
        Self {
            account: session.account_context(),
            broadcaster_id: room.room_id.clone(),
            channel_login: room.login.clone(),
            self_state: room.self_state.clone(),
        }
    }

    pub fn can_delete(&self) -> bool {
        can_delete_message_in_channel(
            self.account.as_ref(),
            self.broadcaster_id.as_deref(),
            Some(&self.channel_login),
            self.self_state.as_ref(),
        )
    }

    pub fn can_target_user(
        &self,
        user_id: Option<&str>,
        login: &str,
        is_broadcaster: bool,
        is_moderator: bool,
    ) -> bool {
        user_id.is_some()
            && can_moderate_target(
                self.account.as_ref(),
                self.broadcaster_id.as_deref(),
                &self.channel_login,
                self.self_state.as_ref(),
                &ModerationTarget {
                    user_id: user_id.map(str::to_owned),
                    user_name: login.to_owned(),
                    is_broadcaster,
                    is_moderator,
                },
            )
    }

    pub fn can_target(&self, message: &ChatMessage) -> bool {
        self.can_target_user(
            message.user_id.as_deref(),
            &message.user_name,
            message.flags.is_broadcaster,
            message.flags.is_moderator,
        )
    }
}

pub struct RowState {
    pub is_alternate: bool,
    pub ping_range: Option<Option<Range<usize>>>,
}

pub struct ThreadLine<'a> {
    pub login: &'a str,
    pub display_name: &'a str,
    pub color: Option<&'a str>,
    pub message: Option<&'a ChatMessage>,
    pub body: Option<&'a BodyModel>,
    pub text: &'a str,
}

pub struct BodyModel {
    pub offset: usize,
    pub text: SharedString,
    pub tokens: Vec<BodyToken>,
}

pub(crate) fn chat_emotes(
    message: &ChatMessage,
    catalog: &EmoteCatalog,
    zero_width: bool,
) -> Vec<Emote> {
    let options = HydrateOptions {
        zero_width_enabled: zero_width,
        bits: message.bits,
        reserved_ranges: &message
            .gifs
            .iter()
            .map(|gif| gif.range.clone())
            .collect::<Vec<_>>(),
        cheermotes: None,
    };
    hydrate_message_emotes(&message.text, &message.emotes, catalog, &options)
}

pub fn build_chat_body(
    message: &ChatMessage,
    catalog: &EmoteCatalog,
    zero_width: bool,
) -> BodyModel {
    let emotes = chat_emotes(message, catalog, zero_width);
    let offset = message
        .reply
        .as_ref()
        .map_or(0, |reply| reply_strip_offset(&message.text, reply));
    let text = &message.text[offset..];
    let emotes: Vec<Emote> = emotes
        .into_iter()
        .filter_map(|emote| shift_emote(emote, offset))
        .collect();
    let gifs: Vec<ChatGif> = message
        .gifs
        .iter()
        .filter(|gif| gif.range.start >= offset)
        .map(|gif| ChatGif {
            range: gif.range.start - offset..gif.range.end - offset,
            ..gif.clone()
        })
        .collect();
    BodyModel {
        offset,
        text: SharedString::from(text.to_owned()),
        tokens: tokenize_body(text, &emotes, &gifs),
    }
}

pub fn build_system_details(
    message: &SystemMessage,
    catalog: &EmoteCatalog,
    zero_width: bool,
) -> Option<BodyModel> {
    let mut hydrated = message.clone();
    let options = HydrateOptions {
        zero_width_enabled: zero_width,
        ..HydrateOptions::default()
    };
    hydrate_system_message_details(&mut hydrated, catalog, &options);
    let details = hydrated
        .details
        .as_deref()
        .filter(|text| !text.is_empty())?;
    Some(BodyModel {
        offset: 0,
        text: SharedString::from(details.to_owned()),
        tokens: tokenize_body(details, &hydrated.details_emotes, &[]),
    })
}

fn shift_emote(emote: Emote, offset: usize) -> Option<Emote> {
    if offset == 0 {
        return Some(emote);
    }
    if emote.range.start < offset {
        return None;
    }
    let overlays = emote
        .overlays
        .iter()
        .cloned()
        .filter_map(|overlay| shift_emote(overlay, offset))
        .collect();
    Some(Emote {
        range: emote.range.start - offset..emote.range.end - offset,
        overlays,
        ..emote
    })
}

fn reply_strip_offset(text: &str, reply: &ChatReply) -> usize {
    let mut candidates: Vec<&str> = Vec::new();
    for name in [
        reply.parent_display_name.as_str(),
        reply.parent_user_name.as_str(),
    ] {
        if !name.is_empty() && !candidates.contains(&name) {
            candidates.push(name);
        }
    }
    if !text.starts_with('@') {
        return 0;
    }
    for name in candidates {
        let end = 1 + name.len();
        let Some(body) = text.get(1..end) else {
            continue;
        };
        if !body.eq_ignore_ascii_case(name) && body.to_lowercase() != name.to_lowercase() {
            continue;
        }
        if text.len() <= end || text.as_bytes()[end] != b' ' {
            continue;
        }
        return end + 1;
    }
    0
}

impl RowEnv {
    fn name_color(&self, login: &str, color: Option<&str>) -> Option<Hsla> {
        let resolved = color
            .filter(|color| !color.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                self.chatter_colors
                    .borrow()
                    .get(&login.to_lowercase())
                    .cloned()
            })?;
        if let Some(cached) = self.name_colors.borrow().get(&resolved) {
            return *cached;
        }
        let background = Rgba::from(self.palette.background);
        let value = readable_username_color(&resolved, background).map(Hsla::from);
        self.name_colors.borrow_mut().insert(resolved, value);
        value
    }

    fn is_hidden_user(&self, login: &str) -> bool {
        self.hidden_users
            .as_ref()
            .is_some_and(|hidden| hidden.contains_login(login))
    }

    fn visible_identity(
        &self,
        login: &str,
        display_name: &str,
        color: Option<&str>,
    ) -> (String, Option<Hsla>) {
        if self.is_hidden_user(login) {
            return (BLOCKED_USER_DISPLAY_NAME.to_owned(), None);
        }
        (
            self.display_name(login, display_name).to_owned(),
            self.name_color(login, color),
        )
    }

    fn display_name<'a>(&'a self, login: &str, display_name: &'a str) -> &'a str {
        self.nicknames
            .get(&login.to_lowercase())
            .map_or(display_name, String::as_str)
    }

    fn timestamp_items(&self, at: chrono::DateTime<chrono::Utc>, items: &mut Vec<FlowItem>) {
        if let Some(label) = self
            .search
            .as_ref()
            .and_then(|search| search.channel_label.as_ref())
        {
            items.push(
                TextSpan::new(format!("#{label}"), self.palette.muted_foreground)
                    .font_size(self.metrics.timestamp_size)
                    .line_height(self.metrics.timestamp_line_height)
                    .nowrap()
                    .into(),
            );
            items.push(Atom::new(px(6.), px(0.), div()).copy_text(" ").into());
        }
        if let Some(clock) = self.timestamp_clock {
            items.push(
                TextSpan::new(format_timestamp(at, clock), self.palette.chat_timestamp)
                    .font_size(self.metrics.timestamp_size)
                    .line_height(self.metrics.timestamp_line_height)
                    .tabular_numbers()
                    .nowrap()
                    .into(),
            );
            items.push(Atom::new(px(6.), px(0.), div()).copy_text(" ").into());
        }
    }

    fn badge_atom(&self, url: &str, title: &str) -> Atom {
        let size = self.metrics.badge_size;
        let title = SharedString::from(title.to_owned());
        let image = SharedString::from(url.to_owned());
        Atom::new(
            size,
            size,
            div()
                .id(SharedString::from(format!("badge-{url}")))
                .size(size)
                .app_tooltip(Tooltip::text(title).chat_hover())
                .child(remote_image(image.clone()).size(size)),
        )
        .margin_x(px(0.), px(2.))
        .preload(vec![image])
    }

    fn badge_items(&self, message: &ChatMessage, items: &mut Vec<FlowItem>) {
        let mut atoms = Vec::new();
        if self.show_twitch_badges {
            for badge in &message.badges {
                if let Some(resolved) = self.badges.get(&badge.key()) {
                    let url = resolved.image.best_for_scale(
                        self.scale_factor * f32::from(self.metrics.badge_size) / 18.0,
                    );
                    atoms.push(self.badge_atom(url, &resolved.title));
                }
            }
        }
        if self.show_member_badges
            && let Some(member) = message
                .user_id
                .as_ref()
                .and_then(|id| self.member_badges.get(id))
        {
            atoms.push(self.badge_atom(&member.image_url, &member.title));
        }
        let count = atoms.len();
        for (index, mut atom) in atoms.into_iter().enumerate() {
            if index + 1 == count {
                atom.margin_right = px(4.);
            }
            items.push(atom.into());
        }
    }

    fn user_click(&self, target: UserTarget) -> FlowClickHandler {
        let callbacks = self.callbacks.clone();
        Rc::new(
            move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                (callbacks.open_user)(target.clone(), event.position, window, cx);
            },
        )
    }

    fn link_span(&self, label: String, url: String) -> TextSpan {
        let target = url.clone();
        let menu_target = url.clone();
        let callbacks = self.callbacks.clone();
        TextSpan::new(label, self.palette.chat_link)
            .hover_color(self.palette.chat_link_hover)
            .underline(true)
            .tooltip(Rc::new(move |cx: &App| link_previews::tooltip(&url, cx)))
            .on_click(Rc::new(
                move |_: &MouseDownEvent, _: &mut Window, cx: &mut App| cx.open_url(&target),
            ))
            .on_right_click(Rc::new(move |event: &MouseDownEvent, window, cx| {
                let menu = LinkMenu {
                    url: menu_target.clone(),
                    position: event.position,
                };
                (callbacks.menus.link)(menu, window, cx);
            }))
    }

    fn emote_atom(&self, emote: &Emote) -> Atom {
        let height = self.metrics.emote_size;
        let scale = self.scale_factor * f32::from(height) / 28.0;
        let width = emote_width(
            &emote.image,
            height,
            scale,
            emote.image.best_for_scale(scale),
        );
        let image = SharedString::from(emote.image.best_for_scale(scale).to_owned());
        let mut images = vec![image.clone()];
        let mut container = div()
            .id(SharedString::from(format!(
                "emote-{}-{}",
                emote.id, emote.range.start
            )))
            .test_support()
            .relative()
            .w(width)
            .h(height)
            .flex()
            .items_center()
            .justify_center()
            .child(remote_image(image).w(width).h(height));
        for overlay in &emote.overlays {
            let overlay_width = emote_width(
                &overlay.image,
                height,
                scale,
                overlay.image.best_for_scale(scale),
            );
            let overlay_image = SharedString::from(overlay.image.best_for_scale(scale).to_owned());
            images.push(overlay_image.clone());
            container = container.child(
                div()
                    .absolute()
                    .top_0()
                    .left((width - overlay_width) / 2.0)
                    .w(overlay_width)
                    .h(height)
                    .child(remote_image(overlay_image).w(overlay_width).h(height)),
            );
        }
        let target = Rc::new(Target::new(emote, catalog_entry(&self.catalog, emote)));
        let menu_target = target.clone();
        let click = self.callbacks.clone();
        let menu = click.clone();
        let container = container
            .cursor_pointer()
            .on_click(move |event, window, cx| {
                (click.menus.emote)(
                    EmoteMenu {
                        target: target.clone(),
                        position: event.position(),
                    },
                    MouseButton::Left,
                    window,
                    cx,
                );
            })
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                cx.stop_propagation();
                (menu.menus.emote)(
                    EmoteMenu {
                        target: menu_target.clone(),
                        position: event.position,
                    },
                    MouseButton::Right,
                    window,
                    cx,
                );
            })
            .app_tooltip(EmoteTooltip::from_emote(emote, &self.catalog).into_tooltip());
        let mut copy = emote.code.clone();
        for overlay in &emote.overlays {
            copy.push(' ');
            copy.push_str(&overlay.code);
        }
        Atom::new(
            width.max(height),
            height,
            div()
                .w(width.max(height))
                .h(height)
                .flex()
                .justify_center()
                .child(container),
        )
        .margin_y(self.metrics.emote_margin)
        .copy_text(copy)
        .preload(images)
    }

    fn gif_atom(&self, gif: &ChatGif) -> Atom {
        let max_height = self.metrics.gif_max_height;
        let url = SharedString::from(gif.url.clone());
        let (width, height) = match ImageStore::peek_size(&url) {
            Some((w, h)) if w > 0 && h > 0 => {
                let height = max_height.min(px(h as f32));
                (height * (w as f32 / h as f32), height)
            }
            _ => (max_height, max_height),
        };
        Atom::new(
            width,
            height,
            div()
                .w(width)
                .h(height)
                .rounded(radius(4.))
                .overflow_hidden()
                .child(
                    remote_image(url.clone())
                        .w(width)
                        .h(height)
                        .corner_radius(radius(4.)),
                ),
        )
        .copy_text(gif.url.clone())
        .preload(vec![url])
    }

    fn push_span(
        &self,
        items: &mut Vec<FlowItem>,
        span: TextSpan,
        start: usize,
        highlights: &[Range<usize>],
    ) {
        let mut cursor = 0;
        let mut push = |range: Range<usize>, marked: bool| {
            if let Some(text) = span.text.get(range).filter(|text| !text.is_empty()) {
                let mut part = span.clone();
                part.text = text.to_owned().into();
                if marked {
                    part.background = Some(self.palette.primary.opacity(0.25));
                    part.color = self.palette.foreground;
                    part.weight = FontWeight::MEDIUM;
                    part.italic = false;
                }
                items.push(part.into());
            }
        };
        for hit in highlights {
            let left = hit.start.saturating_sub(start).min(span.text.len());
            let right = hit.end.saturating_sub(start).min(span.text.len());
            if left < right && span.text.is_char_boundary(left) && span.text.is_char_boundary(right)
            {
                push(cursor..left, false);
                push(left..right, true);
                cursor = right;
            }
        }
        if cursor == 0 {
            items.push(span.into());
        } else {
            push(cursor..span.text.len(), false);
        }
    }

    fn body_items(
        &self,
        body: &BodyModel,
        color: Hsla,
        italic: bool,
        strikethrough: bool,
        ping_range: Option<&Range<usize>>,
        items: &mut Vec<FlowItem>,
    ) {
        let text = body.text.as_ref();
        let hits = self
            .search
            .as_ref()
            .map(|search| (search.highlights)(text))
            .unwrap_or_default();
        let highlight = self.palette.primary.opacity(0.35);
        let push_text = |items: &mut Vec<FlowItem>, range: Range<usize>| {
            let mut cursor = range.start;
            let mut segments: Vec<(Range<usize>, bool)> = Vec::new();
            if let Some(ping) = ping_range {
                let start = ping.start.clamp(range.start, range.end);
                let end = ping.end.clamp(range.start, range.end);
                if start < end && text.is_char_boundary(start) && text.is_char_boundary(end) {
                    if cursor < start {
                        segments.push((cursor..start, false));
                    }
                    segments.push((start..end, true));
                    cursor = end;
                }
            }
            if cursor < range.end {
                segments.push((cursor..range.end, false));
            }
            for (segment, marked) in segments {
                let Some(slice) = text.get(segment.clone()) else {
                    continue;
                };
                let span = TextSpan::new(
                    if hits.is_empty() {
                        collapse_whitespace(slice)
                    } else {
                        slice.to_owned()
                    },
                    color,
                )
                .italic(italic)
                .strikethrough(strikethrough)
                .background(marked.then_some(highlight));
                self.push_span(items, span, segment.start, &hits);
            }
        };
        for token in &body.tokens {
            match token {
                BodyToken::Text(range) => push_text(items, range.clone()),
                BodyToken::Mention(range) => {
                    let Some(mention) = text.get(range.clone()) else {
                        continue;
                    };
                    let login = mention.trim_start_matches('@').to_lowercase();
                    let mention_color = self.name_color(&login, None).unwrap_or(color);
                    let label = match self.nicknames.get(&login) {
                        Some(nickname) => format!("@{nickname}"),
                        None => mention.to_owned(),
                    };
                    self.push_span(
                        items,
                        TextSpan::new(label, mention_color)
                            .weight(FontWeight::SEMIBOLD)
                            .italic(italic)
                            .strikethrough(strikethrough)
                            .hover_underline()
                            .on_click(self.user_click(UserTarget {
                                user_id: None,
                                login: login.clone(),
                                display_name: mention.trim_start_matches('@').to_owned(),
                            })),
                        range.start,
                        &hits,
                    );
                }
                BodyToken::Url { range, url } => {
                    let Some(label) = text.get(range.clone()) else {
                        continue;
                    };
                    self.push_span(
                        items,
                        self.link_span(label.to_owned(), url.clone())
                            .strikethrough(strikethrough),
                        range.start,
                        &hits,
                    );
                }
                BodyToken::Emote(emote) => {
                    items.push(self.emote_atom(emote).into());
                    if let Some(cheer) = &emote.cheermote {
                        let cheer_color = parse_hex_color(&cheer.color).map_or(color, Hsla::from);
                        items.push(
                            TextSpan::new(cheer.amount.to_string(), cheer_color)
                                .weight(FontWeight::SEMIBOLD)
                                .into(),
                        );
                    }
                }
                BodyToken::Gif(gif) => match self.gif_appearance {
                    GifMessageAppearance::Display => items.push(self.gif_atom(gif).into()),
                    GifMessageAppearance::Links => self.push_span(
                        items,
                        self.link_span(gif.url.clone(), gif.url.clone()),
                        gif.range.start,
                        &hits,
                    ),
                    GifMessageAppearance::Disabled => {}
                },
            }
        }
    }

    fn flow(
        &self,
        id: impl Into<gpui_kit::ElementId>,
        row: &str,
        flow: u32,
        items: Vec<FlowItem>,
    ) -> AnyElement {
        inline_flow(
            id,
            self.font_family.clone(),
            self.metrics.font_size,
            self.metrics.line_height,
        )
        .items(items)
        .selectable(FlowSelectable {
            selection: self.selection.clone(),
            row: if self.search.is_some() {
                SharedString::from(format!("{}:{row}", self.moderation.channel_login))
            } else {
                SharedString::from(row.to_owned())
            },
            flow,
            color: self.palette.primary.opacity(0.35),
        })
        .into_any_element()
    }

    pub fn thread_line(&self, id: SharedString, line: ThreadLine<'_>) -> AnyElement {
        let palette = &self.palette;
        let (name, name_color) = self.visible_identity(line.login, line.display_name, line.color);
        let name_color = name_color.unwrap_or(palette.chat_message_foreground);
        let action = line.message.is_some_and(|message| message.flags.is_action);
        let mut items = Vec::new();
        if let Some(message) = line.message {
            self.badge_items(message, &mut items);
        }
        items.push(
            TextSpan::new(name, name_color)
                .weight(FontWeight::SEMIBOLD)
                .into(),
        );
        if action {
            items.push(TextSpan::new(" ", palette.chat_colon).into());
        } else {
            items.push(TextSpan::new(": ", palette.muted_foreground).into());
        }
        let body_color = if action {
            name_color
        } else {
            palette.chat_message_foreground
        };
        match line.body {
            Some(body) => self.body_items(body, body_color, action, false, None, &mut items),
            None => items.push(TextSpan::new(collapse_whitespace(line.text), body_color).into()),
        }
        inline_flow(
            id,
            self.font_family.clone(),
            self.metrics.font_size,
            self.metrics.line_height,
        )
        .items(items)
        .into_any_element()
    }

    pub fn username(&self, login: &str, display_name: &str, color: Option<&str>) -> (String, Hsla) {
        let (name, color) = self.visible_identity(login, display_name, color);
        (name, color.unwrap_or(self.palette.chat_message_foreground))
    }

    fn row_shell(
        &self,
        id: SharedString,
        state: &RowState,
        historical: bool,
        pinged: bool,
    ) -> gpui_kit::Stateful<Div> {
        let palette = &self.palette;
        let alternate = self.alternating_rows && state.is_alternate;
        let (base, hover) = match (pinged, alternate) {
            (true, false) => (Some(palette.ping_highlight), palette.ping_highlight_hover),
            (true, true) => (
                Some(palette.ping_highlight_alt),
                palette.ping_highlight_alt_hover,
            ),
            (false, true) => (Some(palette.chat_row_alt), palette.chat_row_alt_hover),
            (false, false) => (None, palette.chat_row_hover),
        };
        div()
            .id(id)
            .group("chat-row")
            .relative()
            .w_full()
            .px_3()
            .py(self.metrics.row_padding_y)
            .when_some(base, |this, base| this.bg(base))
            .hover(move |style| {
                let style = style.bg(hover);
                if historical {
                    style.opacity(0.6)
                } else {
                    style
                }
            })
            .when(self.separators, |this| {
                this.border_b_1().border_color(palette.chat_row_separator)
            })
            .when(historical, |this| this.opacity(0.4))
            .when(pinged, |this| {
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(3.))
                        .bg(palette.primary),
                )
            })
    }

    pub fn render_item(
        self: &Rc<Self>,
        item: &TimelineItem,
        body: Option<&BodyModel>,
        state: &RowState,
    ) -> AnyElement {
        let historical = item.is_historical && self.search.is_none();
        match &item.entry {
            TimelineEntry::Chat(message) => self.render_chat(message, historical, body, state),
            TimelineEntry::System(message) => self.render_system(message, historical, body, state),
            TimelineEntry::Automod(held) => self.render_automod(held, historical, body, state),
            TimelineEntry::Suspicious(suspicious) => {
                self.render_suspicious(suspicious, historical, body, state)
            }
        }
    }

    fn render_chat(
        self: &Rc<Self>,
        message: &Arc<ChatMessage>,
        historical: bool,
        body: Option<&BodyModel>,
        state: &RowState,
    ) -> AnyElement {
        let palette = &self.palette;
        let deleted = message.deleted_at.is_some();
        let dimmed =
            historical || (deleted && self.deleted_behavior != DeletedMessagesBehavior::Remove);
        let pinged = state.ping_range.is_some();
        let body_offset = body.map_or(0, |body| body.offset);
        let ping_range = state
            .ping_range
            .clone()
            .flatten()
            .filter(|range| range.end > body_offset)
            .map(|range| range.start.saturating_sub(body_offset)..range.end - body_offset);

        let id = SharedString::from(format!("msg-{}", message.id));
        let mut content = div().w_full().flex().flex_col();
        if let Some(reply) = &message.reply {
            content = content.child(self.reply_preview(message, reply));
        }
        content = content.children(self.message_flows(message, &id, body, ping_range.as_ref()));

        let content: AnyElement = if message.flags.is_first {
            div()
                .mx_neg_3()
                .border_l_4()
                .border_color(palette.chat_first_message_border)
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .px_3()
                        .py_1()
                        .bg(palette.chat_notice_background)
                        .tw_text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.chat_message_foreground)
                        .child(
                            lucide("message-circle-plus")
                                .size(px(14.))
                                .mr_2()
                                .text_color(palette.chat_first_message_border),
                        )
                        .child("First Message"),
                )
                .child(
                    div()
                        .px_3()
                        .py_1p5()
                        .bg(palette.chat_announcement_background)
                        .child(content),
                )
                .into_any_element()
        } else {
            content.into_any_element()
        };

        self.row_shell(id, state, dimmed, pinged)
            .child(content)
            .child(self.quick_actions(message))
            .into_any_element()
    }

    fn reply_preview(&self, message: &Arc<ChatMessage>, reply: &ChatReply) -> AnyElement {
        let palette = &self.palette;
        let (name, color) = self.visible_identity(
            &reply.parent_user_name,
            &reply.parent_display_name,
            reply.parent_color.as_deref(),
        );
        let reply_message = message.clone();
        let callbacks = self.callbacks.clone();
        let can_reply = self.quick_actions.reply_enabled && message.deleted_at.is_none();
        div()
            .id(SharedString::from(format!("reply-{}", message.id)))
            .test_support()
            .mb_0p5()
            .flex()
            .items_start()
            .gap_1p5()
            .pl_0p5()
            .tw_rounded_sm()
            .tw_text_xs()
            .line_height(px(15.))
            .when(can_reply, |this| {
                this.cursor_pointer()
                    .hover(|style| style.bg(palette.muted.opacity(0.4)))
                    .on_click(move |_, window, cx| {
                        (callbacks.reply)(reply_message.clone(), window, cx)
                    })
            })
            .child(
                div().mt_0p5().child(
                    lucide("corner-down-left")
                        .size(px(14.))
                        .text_color(palette.muted_foreground),
                ),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(
                        gpui_kit::StyledText::new(format!("{name}: {}", reply.parent_body))
                            .with_highlights([
                                (
                                    0..name.len(),
                                    gpui_kit::HighlightStyle {
                                        color: Some(
                                            color.unwrap_or(palette.chat_message_foreground),
                                        ),
                                        font_weight: Some(FontWeight::SEMIBOLD),
                                        ..Default::default()
                                    },
                                ),
                                (
                                    name.len()..name.len() + 2 + reply.parent_body.len(),
                                    gpui_kit::HighlightStyle {
                                        color: Some(palette.muted_foreground),
                                        ..Default::default()
                                    },
                                ),
                            ]),
                    ),
            )
            .into_any_element()
    }

    fn quick_actions(self: &Rc<Self>, message: &Arc<ChatMessage>) -> HoverOverlay {
        let env = self.clone();
        let message = message.clone();
        hover_overlay("quick-actions", move || env.quick_action_strip(&message))
    }

    fn quick_action_strip(&self, message: &Arc<ChatMessage>) -> AnyElement {
        let palette = &self.palette;
        let config = &self.quick_actions;
        let deleted = message.deleted_at.is_some();
        let can_ban = self.moderation.can_target(message);
        let can_delete = self.moderation.can_delete();
        let mut buttons: Vec<AnyElement> = self.jump_button(&message.id).into_iter().collect();
        for id in &config.order {
            let button = |icon: &str, label: &str, destructive: bool| {
                let hover = if destructive {
                    palette.destructive
                } else {
                    palette.foreground
                };
                div()
                    .id(SharedString::from(format!("qa-{label}-{}", message.id)))
                    .test_support()
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(radius(6.))
                    .cursor_pointer()
                    .text_color(palette.muted_foreground)
                    .hover(move |style| style.text_color(hover).bg(palette.accent))
                    .child(lucide(icon).size(px(14.)))
            };
            let message = message.clone();
            let callbacks = self.callbacks.clone();
            match id {
                MessageQuickActionId::Copy if config.copy_enabled => {
                    let text = message.text.clone();
                    buttons.push(
                        button("copy", "copy", false)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                    text.clone(),
                                ))
                            })
                            .into_any_element(),
                    );
                }
                MessageQuickActionId::Reply if config.reply_enabled && !deleted => buttons.push(
                    button("corner-up-left", "reply", false)
                        .on_click(move |_, window, cx| {
                            (callbacks.reply)(message.clone(), window, cx)
                        })
                        .into_any_element(),
                ),
                MessageQuickActionId::Delete if config.delete_enabled && !deleted && can_delete => {
                    buttons.push(
                        button("trash", "delete", true)
                            .on_click(move |_, window, cx| {
                                (callbacks.delete)(message.clone(), window, cx)
                            })
                            .into_any_element(),
                    )
                }
                MessageQuickActionId::Timeout if config.timeout_enabled && can_ban => {
                    let trigger = TriggerBounds::default();
                    buttons.push(
                        button("clock", "timeout", false)
                            .relative()
                            .child(capture_bounds(trigger.clone()))
                            .on_mouse_down(gpui_kit::MouseButton::Left, move |event, window, cx| {
                                cx.stop_propagation();
                                (callbacks.menus.timeout)(
                                    message.clone(),
                                    event.position,
                                    trigger.get(),
                                    window,
                                    cx,
                                )
                            })
                            .into_any_element(),
                    )
                }
                MessageQuickActionId::Ban if config.ban_enabled && can_ban => buttons.push(
                    button("ban", "ban", true)
                        .on_click(move |_, window, cx| {
                            (callbacks.ban)(message.clone(), None, window, cx)
                        })
                        .into_any_element(),
                ),
                _ => {}
            }
        }
        self.action_strip(buttons)
    }

    fn jump_button(&self, id: &str) -> Option<AnyElement> {
        let jump = self.jump.clone()?;
        let id = id.to_owned();
        let palette = self.palette;
        Some(
            div()
                .id(SharedString::from(format!("jump-{id}")))
                .test_support()
                .h(px(24.))
                .px_2()
                .flex()
                .items_center()
                .tw_text_xs()
                .tw_rounded_sm()
                .cursor_pointer()
                .text_color(palette.muted_foreground)
                .hover(move |s| s.bg(palette.accent).text_color(palette.foreground))
                .child("Jump")
                .on_click(move |_, window, cx| jump(&id, window, cx))
                .into_any_element(),
        )
    }

    fn action_strip(&self, buttons: Vec<AnyElement>) -> AnyElement {
        if buttons.is_empty() {
            return div().into_any_element();
        }
        let palette = &self.palette;
        div()
            .absolute()
            .top(px(-14.))
            .right_2()
            .invisible()
            .group_hover("chat-row", |style| style.visible())
            .flex()
            .items_center()
            .gap_1()
            .p_0p5()
            .rounded(radius(6.))
            .bg(palette.background.opacity(0.9))
            .border_1()
            .border_color(palette.border.opacity(0.4))
            .shadow_sm()
            .children(buttons)
            .into_any_element()
    }

    fn actor_items(&self, actor: &NoticeActor, weight: FontWeight, items: &mut Vec<FlowItem>) {
        let color = self.name_color(&actor.user_name, actor.color.as_deref());
        let name = self
            .display_name(&actor.user_name, &actor.display_name)
            .to_owned();
        items.push(
            TextSpan::new(name, color.unwrap_or(self.palette.chat_message_foreground))
                .weight(if weight.0 > FontWeight::SEMIBOLD.0 {
                    weight
                } else {
                    FontWeight::SEMIBOLD
                })
                .hover_underline()
                .on_click(self.user_click(UserTarget {
                    user_id: actor.user_id.clone(),
                    login: actor.user_name.clone(),
                    display_name: actor.display_name.clone(),
                }))
                .into(),
        );
    }

    fn text_with_actor(
        &self,
        text: &str,
        actor: Option<&NoticeActor>,
        color: Hsla,
        weight: FontWeight,
        items: &mut Vec<FlowItem>,
    ) {
        if let Some(actor) = actor
            && let Some((start, len)) = find_actor_name(text, actor)
        {
            if start > 0 {
                items.push(
                    TextSpan::new(text[..start].to_owned(), color)
                        .weight(weight)
                        .into(),
                );
            }
            self.actor_items(actor, weight, items);
            let rest = &text[start + len..];
            if !rest.is_empty() {
                items.push(TextSpan::new(rest.to_owned(), color).weight(weight).into());
            }
            return;
        }
        items.push(
            TextSpan::new(collapse_whitespace(text), color)
                .weight(weight)
                .into(),
        );
    }

    fn icon_atom(&self, name: &str, color: Hsla) -> Atom {
        Atom::new(
            px(16.),
            px(16.),
            lucide(name).size(px(16.)).text_color(color),
        )
        .margin_x(px(0.), px(6.))
    }

    fn render_system(
        &self,
        message: &Arc<SystemMessage>,
        historical: bool,
        details: Option<&BodyModel>,
        state: &RowState,
    ) -> AnyElement {
        let palette = &self.palette;
        let id = SharedString::from(format!("sys-{}", message.id));
        let shell = self
            .row_shell(id.clone(), state, historical, false)
            .when_some(self.jump_button(&message.id), |shell, jump| {
                shell.child(self.action_strip(vec![jump]))
            });
        match message.event {
            SystemEventKind::Subscription | SystemEventKind::Raid => {
                let is_raid = message.event == SystemEventKind::Raid;
                let border = message
                    .actor
                    .as_ref()
                    .and_then(|actor| actor.color.as_deref())
                    .and_then(parse_hex_color)
                    .map(Hsla::from)
                    .unwrap_or(if is_raid {
                        palette.chat_notice_raid_border
                    } else {
                        palette.chat_notice_sub_border
                    });
                let gift = message.msg_id.as_deref().is_some_and(|id| {
                    id.to_lowercase().contains("gift") || id.to_lowercase().contains("anon")
                });
                let icon = if is_raid {
                    "users"
                } else if gift {
                    "gift"
                } else {
                    "star"
                };
                let mut items = Vec::new();
                self.timestamp_items(message.received_at, &mut items);
                items.push(self.icon_atom(icon, palette.muted_foreground).into());
                let weight = if is_raid {
                    FontWeight::BOLD
                } else {
                    FontWeight::SEMIBOLD
                };
                if is_raid
                    && let (Some(count), Some(actor)) =
                        (message.viewer_count, message.actor.as_ref())
                {
                    self.actor_items(actor, weight, &mut items);
                    let label = if count == 1 { "viewer" } else { "viewers" };
                    items.push(
                        TextSpan::new(
                            format!(" is raiding with {count} {label}!"),
                            palette.chat_message_foreground,
                        )
                        .weight(weight)
                        .into(),
                    );
                } else {
                    let headline = if message.headline.is_empty() {
                        &message.text
                    } else {
                        &message.headline
                    };
                    self.text_with_actor(
                        headline,
                        message.actor.as_ref(),
                        palette.chat_message_foreground,
                        weight,
                        &mut items,
                    );
                }
                let mut block = div()
                    .mx_neg_3()
                    .border_l_4()
                    .border_color(border)
                    .bg(palette.chat_notice_background)
                    .px_3()
                    .py_1()
                    .child(self.flow(
                        SharedString::from(format!("{id}-head")),
                        &message.id,
                        0,
                        items,
                    ));
                if let Some(details) = details {
                    let mut detail_items = Vec::new();
                    self.body_items(
                        details,
                        palette.chat_message_foreground,
                        false,
                        false,
                        None,
                        &mut detail_items,
                    );
                    block = block.child(div().mt_1().when(is_raid, |this| this.pl_6()).child(
                        self.flow(
                            SharedString::from(format!("{id}-details")),
                            &message.id,
                            1,
                            detail_items,
                        ),
                    ));
                }
                shell.child(block).into_any_element()
            }
            SystemEventKind::Announcement => {
                let (start, _) = announcement_gradient(
                    message.announcement_theme.as_deref(),
                    message.accent_color.as_deref(),
                );
                let mut items = Vec::new();
                self.timestamp_items(message.received_at, &mut items);
                if let Some(actor) = &message.actor {
                    if self.show_twitch_badges {
                        for badge in &message.badges {
                            if let Some(resolved) = self.badges.get(&badge.key()) {
                                let url = resolved.image.best_for_scale(self.scale_factor);
                                items.push(self.badge_atom(url, &resolved.title).into());
                            }
                        }
                    }
                    self.actor_items(actor, FontWeight::SEMIBOLD, &mut items);
                    items.push(TextSpan::new(": ", palette.muted_foreground).into());
                }
                match details {
                    Some(details) => self.body_items(
                        details,
                        palette.chat_message_foreground,
                        false,
                        false,
                        None,
                        &mut items,
                    ),
                    None => items.push(
                        TextSpan::new(message.headline.clone(), palette.chat_message_foreground)
                            .into(),
                    ),
                }
                shell
                    .child(
                        div()
                            .mx_neg_3()
                            .border_x_4()
                            .border_color(start)
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .px_3()
                                    .py_1()
                                    .bg(palette.chat_notice_background)
                                    .tw_text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.chat_message_foreground)
                                    .child(lucide("megaphone").size(px(14.)).mr_2())
                                    .child("Announcement"),
                            )
                            .child(
                                div()
                                    .px_3()
                                    .py_1p5()
                                    .bg(palette.chat_announcement_background)
                                    .child(self.flow(
                                        SharedString::from(format!("{id}-body")),
                                        &message.id,
                                        0,
                                        items,
                                    )),
                            ),
                    )
                    .into_any_element()
            }
            SystemEventKind::ModAction => {
                let mut items = Vec::new();
                self.timestamp_items(message.received_at, &mut items);
                items.push(self.icon_atom("shield", palette.muted_foreground).into());
                self.mod_action_items(message, &mut items);
                shell
                    .child(self.flow(
                        SharedString::from(format!("{id}-body")),
                        &message.id,
                        0,
                        items,
                    ))
                    .into_any_element()
            }
            _ => {
                let mut items = Vec::new();
                self.timestamp_items(message.received_at, &mut items);
                self.text_with_actor(
                    &message.text,
                    message.actor.as_ref(),
                    palette.chat_colon,
                    FontWeight::NORMAL,
                    &mut items,
                );
                shell
                    .child(self.flow(
                        SharedString::from(format!("{id}-body")),
                        &message.id,
                        0,
                        items,
                    ))
                    .into_any_element()
            }
        }
    }

    fn message_flows(
        &self,
        message: &ChatMessage,
        id: &SharedString,
        body: Option<&BodyModel>,
        ping_range: Option<&Range<usize>>,
    ) -> Vec<AnyElement> {
        let palette = &self.palette;
        let deleted = message.deleted_at.is_some();
        let name_color = self.name_color(&message.user_name, message.color.as_deref());
        let name = self
            .display_name(&message.user_name, &message.display_name)
            .to_owned();
        let action = message.flags.is_action;
        let body_color = if action {
            name_color.unwrap_or(palette.chat_message_foreground)
        } else {
            palette.chat_message_foreground
        };
        let strikethrough =
            deleted && self.deleted_behavior == DeletedMessagesBehavior::Strikethrough;

        let prefix = |items: &mut Vec<FlowItem>| {
            self.timestamp_items(message.received_at, items);
            self.badge_items(message, items);
            let hits = self
                .search
                .as_ref()
                .map(|search| (search.highlights)(&name))
                .unwrap_or_default();
            self.push_span(
                items,
                TextSpan::new(
                    name.clone(),
                    name_color.unwrap_or(palette.chat_message_foreground),
                )
                .weight(FontWeight::SEMIBOLD)
                .hover_underline()
                .on_click(self.user_click(UserTarget {
                    user_id: message.user_id.clone(),
                    login: message.user_name.clone(),
                    display_name: message.display_name.clone(),
                })),
                0,
                &hits,
            );
            if action {
                items.push(TextSpan::new(" ", palette.chat_colon).into());
            } else {
                items.push(TextSpan::new(": ", palette.chat_colon).into());
            }
        };

        let show_on_hover =
            deleted && self.deleted_behavior == DeletedMessagesBehavior::ShowOnHover;
        let mut items = Vec::new();
        prefix(&mut items);
        if !show_on_hover {
            if let Some(body) = body {
                self.body_items(
                    body,
                    body_color,
                    action,
                    strikethrough,
                    ping_range,
                    &mut items,
                );
            }
            return vec![self.flow(
                SharedString::from(format!("{id}-body")),
                &message.id,
                0,
                items,
            )];
        }
        let mut hidden_items = Vec::new();
        prefix(&mut hidden_items);
        hidden_items.push(
            TextSpan::new("Message was deleted.", palette.muted_foreground)
                .italic(true)
                .into(),
        );
        if let Some(body) = body {
            self.body_items(body, body_color, action, false, ping_range, &mut items);
        }
        vec![
            div()
                .group_hover("chat-row", |style| style.hidden())
                .child(self.flow(
                    SharedString::from(format!("{id}-deleted")),
                    &message.id,
                    0,
                    hidden_items,
                ))
                .into_any_element(),
            div()
                .hidden()
                .group_hover("chat-row", |style| style.block())
                .child(self.flow(
                    SharedString::from(format!("{id}-body")),
                    &message.id,
                    0,
                    items,
                ))
                .into_any_element(),
        ]
    }

    fn moderation_banner(
        &self,
        title: &'static str,
        trailing: Option<AnyElement>,
        content: impl IntoElement,
    ) -> Div {
        let palette = &self.palette;
        div()
            .mx_neg_3()
            .border_l_4()
            .border_color(palette.chat_automod_border)
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .bg(palette.chat_notice_background)
                    .tw_text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.chat_message_foreground)
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .child(
                                lucide("shield-alert")
                                    .size(px(14.))
                                    .flex_shrink_0()
                                    .mr_2()
                                    .text_color(palette.chat_automod_border),
                            )
                            .child(title),
                    )
                    .children(trailing),
            )
            .child(
                div()
                    .px_3()
                    .py_1p5()
                    .bg(palette.chat_announcement_background)
                    .child(content),
            )
    }

    fn automod_trailing(
        &self,
        held: &Arc<AutomodHeldMessage>,
        historical: bool,
    ) -> Option<AnyElement> {
        let palette = &self.palette;
        let can_act = held.status == AutomodHeldStatus::Pending
            && !historical
            && has_moderation_scope(self.moderation.account.as_ref(), SCOPE_MANAGE_AUTOMOD);
        if !can_act {
            let label = match held.status {
                AutomodHeldStatus::Approved => "Approved",
                AutomodHeldStatus::Denied => "Denied",
                AutomodHeldStatus::Expired => "Expired",
                AutomodHeldStatus::Pending => return None,
            };
            return Some(
                div()
                    .ml_auto()
                    .flex_shrink_0()
                    .text_size(px(10.))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(palette.muted_foreground)
                    .child(label)
                    .into_any_element(),
            );
        }
        let pending = self
            .callbacks
            .automod_pending
            .borrow()
            .get(&held.id)
            .copied();
        let action_button = |allow: bool| {
            let (label, background, hover, foreground) = if allow {
                (
                    "Approve",
                    palette.secondary,
                    palette.secondary.opacity(0.8),
                    palette.secondary_foreground,
                )
            } else {
                let (rest, over) = if palette.is_dark {
                    (0.2, 0.3)
                } else {
                    (0.1, 0.2)
                };
                (
                    "Deny",
                    palette.destructive.opacity(rest),
                    palette.destructive.opacity(over),
                    palette.destructive,
                )
            };
            let callbacks = self.callbacks.clone();
            let held = held.clone();
            surface(SharedString::from(format!("automod-{label}-{}", held.id)))
                .colors(background, hover)
                .foreground(foreground, foreground)
                .disabled(pending.is_some())
                .h(px(20.))
                .px_1p5()
                .flex()
                .items_center()
                .rounded(radius(6.))
                .text_size(px(10.))
                .font_weight(FontWeight::MEDIUM)
                .when(pending.is_none(), |this| {
                    this.cursor_pointer().on_click(move |_, window, cx| {
                        (callbacks.automod)(held.clone(), allow, window, cx)
                    })
                })
                .child(if pending == Some(allow) { "…" } else { label })
        };
        Some(
            div()
                .ml_auto()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_1()
                .child(action_button(true))
                .child(action_button(false))
                .into_any_element(),
        )
    }

    fn render_automod(
        &self,
        held: &Arc<AutomodHeldMessage>,
        historical: bool,
        body: Option<&BodyModel>,
        state: &RowState,
    ) -> AnyElement {
        let id = SharedString::from(format!("automod-{}", held.id));
        let flows = self.message_flows(&held.message, &id, body, None);
        let banner = self.moderation_banner(
            "AutoMod",
            self.automod_trailing(held, historical),
            div().flex().flex_col().children(flows),
        );
        self.row_shell(id, state, historical, false)
            .child(banner)
            .when_some(self.jump_button(&held.id), |shell, jump| {
                shell.child(self.action_strip(vec![jump]))
            })
            .into_any_element()
    }

    fn render_suspicious(
        self: &Rc<Self>,
        suspicious: &Arc<SuspiciousUserMessage>,
        historical: bool,
        body: Option<&BodyModel>,
        state: &RowState,
    ) -> AnyElement {
        let message = &suspicious.message;
        let deleted = message.deleted_at.is_some();
        let dimmed =
            historical || (deleted && self.deleted_behavior != DeletedMessagesBehavior::Remove);
        let title = match suspicious.status {
            SuspiciousUserStatus::Monitored => "Monitored User",
            SuspiciousUserStatus::Restricted => "Restricted User",
        };
        let pinged = state.ping_range.is_some();
        let body_offset = body.map_or(0, |body| body.offset);
        let ping_range = state
            .ping_range
            .clone()
            .flatten()
            .filter(|range| range.end > body_offset)
            .map(|range| range.start.saturating_sub(body_offset)..range.end - body_offset);
        let id = SharedString::from(format!("suspicious-{}", message.id));
        let flows = self.message_flows(message, &id, body, ping_range.as_ref());
        let banner = self.moderation_banner(title, None, div().flex().flex_col().children(flows));
        self.row_shell(id, state, dimmed, pinged)
            .child(banner)
            .when(self.jump.is_some(), |shell| {
                shell.child(self.quick_actions(&Arc::new(message.clone())))
            })
            .into_any_element()
    }

    fn mod_action_items(&self, message: &SystemMessage, items: &mut Vec<FlowItem>) {
        let color = self.palette.chat_colon;
        let text = |items: &mut Vec<FlowItem>, value: String| {
            items.push(TextSpan::new(value, color).into())
        };
        let duration = message.ban_duration_seconds;
        match (
            message.mod_action_kind,
            message.actor.as_ref(),
            message.target.as_ref(),
        ) {
            (Some(ModActionKind::Timeout), Some(actor), Some(target)) => {
                self.actor_items(actor, FontWeight::NORMAL, items);
                text(items, " timed out ".into());
                self.actor_items(target, FontWeight::NORMAL, items);
                text(
                    items,
                    duration.map_or(".".into(), |seconds| format!(" for {seconds}s.")),
                );
            }
            (Some(ModActionKind::Ban), Some(actor), Some(target)) => {
                self.actor_items(actor, FontWeight::NORMAL, items);
                text(items, " banned ".into());
                self.actor_items(target, FontWeight::NORMAL, items);
                text(items, ".".into());
            }
            (Some(ModActionKind::Untimeout), Some(actor), Some(target)) => {
                self.actor_items(actor, FontWeight::NORMAL, items);
                text(items, " removed ".into());
                self.actor_items(target, FontWeight::NORMAL, items);
                text(items, "'s timeout.".into());
            }
            (Some(ModActionKind::Unban), Some(actor), Some(target)) => {
                self.actor_items(actor, FontWeight::NORMAL, items);
                text(items, " unbanned ".into());
                self.actor_items(target, FontWeight::NORMAL, items);
                text(items, ".".into());
            }
            (
                Some(
                    kind @ (ModActionKind::SuspiciousMonitored
                    | ModActionKind::SuspiciousRestricted
                    | ModActionKind::SuspiciousRemoved),
                ),
                Some(actor),
                Some(target),
            ) => {
                let (verb, suffix) = match kind {
                    ModActionKind::SuspiciousMonitored => {
                        (" added ", " as a monitored suspicious chatter.")
                    }
                    ModActionKind::SuspiciousRestricted => {
                        (" added ", " as a restricted suspicious chatter.")
                    }
                    _ => (" removed ", " from the suspicious user list."),
                };
                self.actor_items(actor, FontWeight::NORMAL, items);
                text(items, verb.into());
                self.actor_items(target, FontWeight::NORMAL, items);
                text(items, suffix.into());
            }
            (Some(ModActionKind::AnonymousTimeout), _, Some(target)) => {
                self.actor_items(target, FontWeight::NORMAL, items);
                text(
                    items,
                    duration.map_or(" was timed out.".into(), |seconds| {
                        format!(" was timed out for {seconds}s.")
                    }),
                );
            }
            (Some(ModActionKind::AnonymousBan), _, Some(target)) => {
                self.actor_items(target, FontWeight::NORMAL, items);
                text(items, " was banned.".into());
            }
            (_, actor, target) => {
                self.text_with_actor(
                    &message.text,
                    target.or(actor),
                    color,
                    FontWeight::NORMAL,
                    items,
                );
            }
        }
    }
}

fn announcement_gradient(theme: Option<&str>, accent: Option<&str>) -> (Hsla, Hsla) {
    let pair = match theme.map(str::to_lowercase).as_deref().unwrap_or("primary") {
        "primary" => ("#9146ff", "#9146ff"),
        "blue" => ("#00d6d6", "#9146ff"),
        "green" => ("#00db84", "#57bee6"),
        "orange" => ("#ffb31a", "#e0e000"),
        "purple" => ("#9146ff", "#ff75e6"),
        _ => {
            let fallback = accent.unwrap_or("#9146ff");
            (fallback, fallback)
        }
    };
    let parse =
        |value: &str| parse_hex_color(value).map_or(gpui_kit::rgb(0x9146ff).into(), Hsla::from);
    (parse(pair.0), parse(pair.1))
}

fn emote_width(
    image: &peepochat_model::EmoteImage,
    height: Pixels,
    _scale: f32,
    url: &str,
) -> Pixels {
    if let Some(size) = image.size_1x
        && size.width > 0
        && size.height > 0
    {
        return height * (size.width as f32 / size.height as f32);
    }
    match ImageStore::peek_size(&SharedString::from(url.to_owned())) {
        Some((w, h)) if w > 0 && h > 0 => height * (w as f32 / h as f32),
        _ => height,
    }
}

fn find_actor_name(text: &str, actor: &NoticeActor) -> Option<(usize, usize)> {
    [actor.display_name.as_str(), actor.user_name.as_str()]
        .into_iter()
        .filter(|name| !name.is_empty())
        .find_map(|name| {
            let lower_text = text.to_ascii_lowercase();
            lower_text
                .find(&name.to_ascii_lowercase())
                .filter(|start| {
                    text.is_char_boundary(*start) && text.is_char_boundary(start + name.len())
                })
                .map(|start| (start, name.len()))
        })
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(display: &str, login: &str) -> ChatReply {
        ChatReply {
            parent_message_id: "p".into(),
            thread_root_message_id: "p".into(),
            parent_display_name: display.into(),
            parent_user_name: login.into(),
            parent_body: "hello".into(),
            parent_color: None,
        }
    }

    #[test]
    fn strips_leading_reply_mention() {
        assert_eq!(
            reply_strip_offset("@Forsen hi", &reply("Forsen", "forsen")),
            8
        );
        assert_eq!(
            reply_strip_offset("@forsen hi", &reply("Forsen", "forsen")),
            8
        );
        assert_eq!(reply_strip_offset("@forsen", &reply("Forsen", "forsen")), 0);
        assert_eq!(
            reply_strip_offset("hi @forsen", &reply("Forsen", "forsen")),
            0
        );
    }

    #[test]
    fn collapses_runs_of_whitespace() {
        assert_eq!(collapse_whitespace("a  b\t\tc"), "a b c");
    }
}
