use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use peepochat_config::nicknames::{NICKNAME_MAX_LENGTH, is_valid_nickname, is_valid_twitch_login};
use peepochat_config::{AppConfig, NicknameEntry};

use super::widgets::{group, section, tab};
use super::{NicknameEdit, SettingsDialog};
use crate::chat::row::lucide;
use crate::session::NoticeLevel;
use crate::theme::ActivePalette;
use crate::ui::button::{ButtonSize, ButtonVariant, button, disabled_when, icon_button};

const USER_PAGE_SIZE: usize = 25;

fn normalize_login(value: &str) -> String {
    value.trim().trim_start_matches('@').to_lowercase()
}

fn validate_nickname(entries: &[NicknameEntry], login: &str, nickname: &str) -> Result<(), String> {
    if !is_valid_nickname(nickname) {
        return Err(format!(
            "Nickname must be 1–{NICKNAME_MAX_LENGTH} letters, numbers, or underscores."
        ));
    }
    let key = nickname.to_lowercase();
    if let Some(conflict) = entries
        .iter()
        .find(|entry| entry.login != login && entry.nickname.to_lowercase() == key)
    {
        return Err(format!(
            "\"{}\" is already the nickname of @{}.",
            conflict.nickname, conflict.login
        ));
    }
    Ok(())
}

fn apply_nickname(config: &mut AppConfig, login: &str, nickname: &str) {
    let entries = &mut config.nicknames.entries;
    if nickname.is_empty() {
        entries.retain(|entry| entry.login != login);
    } else if let Some(entry) = entries.iter_mut().find(|entry| entry.login == login) {
        entry.nickname = nickname.to_owned();
    } else {
        entries.push(NicknameEntry {
            login: login.to_owned(),
            nickname: nickname.to_owned(),
        });
    }
}

fn filter_entries(entries: &[NicknameEntry], query: &str) -> Vec<NicknameEntry> {
    let search = query.trim().trim_start_matches('@').to_lowercase();
    let mut rows: Vec<NicknameEntry> = entries
        .iter()
        .filter(|entry| {
            search.is_empty()
                || entry.login.contains(&search)
                || entry.nickname.to_lowercase().contains(&search)
        })
        .cloned()
        .collect();
    rows.sort_by(|a, b| a.login.cmp(&b.login));
    rows
}

impl SettingsDialog {
    fn set_nickname(&self, login: &str, nickname: &str, cx: &mut Context<Self>) -> bool {
        if !nickname.is_empty()
            && let Err(message) =
                validate_nickname(&self.config(cx).nicknames.entries, login, nickname)
        {
            self.notice(NoticeLevel::Error, message, cx);
            return false;
        }
        let login = login.to_owned();
        let nickname = nickname.to_owned();
        self.patch(cx, move |config| apply_nickname(config, &login, &nickname));
        true
    }

    fn can_add_user(&self, cx: &Context<Self>) -> bool {
        let login = normalize_login(&self.new_login.read(cx).value());
        is_valid_twitch_login(&login) && !self.new_nickname.read(cx).value().trim().is_empty()
    }

    pub(super) fn add_user(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let login = normalize_login(&self.new_login.read(cx).value());
        if login.is_empty() {
            return;
        }
        if !is_valid_twitch_login(&login) {
            self.notice(
                NoticeLevel::Error,
                "Username must be 3–25 letters, numbers, or underscores.",
                cx,
            );
            return;
        }
        let nickname = self.new_nickname.read(cx).value().trim().to_owned();
        if nickname.is_empty() || !self.set_nickname(&login, &nickname, cx) {
            return;
        }
        self.new_login
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.new_nickname
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn start_nickname_edit(
        &mut self,
        login: String,
        nickname: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Nickname");
            state.set_value(nickname, window, cx);
            state
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |dialog, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    dialog.commit_nickname_edit(cx);
                    window.focus(&dialog.focus, cx);
                }
                InputEvent::Blur => dialog.commit_nickname_edit(cx),
                _ => {}
            },
        );
        self.nickname_edit = Some(NicknameEdit {
            login,
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn commit_nickname_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.nickname_edit.take() else {
            return;
        };
        let next = edit.input.read(cx).value().trim().to_owned();
        let current = self
            .config(cx)
            .nicknames
            .entries
            .iter()
            .find(|entry| entry.login == edit.login)
            .map(|entry| entry.nickname.clone())
            .unwrap_or_default();
        if next != current {
            self.set_nickname(&edit.login, &next, cx);
        }
        cx.notify();
    }

    pub(super) fn render_users(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let entries = self.config(cx).nicknames.entries.clone();
        let query = self.user_search.read(cx).value().to_string();
        let rows = filter_entries(&entries, &query);
        let total = rows.len();
        let pages = total.div_ceil(USER_PAGE_SIZE).max(1);
        if self.user_page >= pages {
            self.user_page = pages - 1;
        }
        let page = self.user_page;
        let can_add = self.can_add_user(cx);

        let add = group(
            vec![
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2p5()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(128.))
                            .child(Input::new(&self.new_login).h(px(32.))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(128.))
                            .child(Input::new(&self.new_nickname).h(px(32.))),
                    )
                    .child(
                        disabled_when(
                            button(
                                "settings-add-user",
                                ButtonVariant::Outline,
                                ButtonSize::Sm,
                                cx,
                            ),
                            !can_add,
                        )
                        .when(can_add, |this| {
                            this.on_click(
                                cx.listener(|dialog, _, window, cx| dialog.add_user(window, cx)),
                            )
                        })
                        .child(lucide("plus").size(px(14.)))
                        .child("Add"),
                    )
                    .into_any_element(),
            ],
            cx,
        );

        let mut table: Vec<AnyElement> = vec![
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py_1p5()
                .bg(palette.muted.opacity(0.3))
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.muted_foreground)
                .child(div().flex_1().min_w_0().child("User"))
                .child(div().flex_1().min_w_0().px_2().child("Nickname"))
                .child(div().w(px(32.)))
                .into_any_element(),
        ];
        if rows.is_empty() {
            table.push(
                div()
                    .px_3()
                    .py_6()
                    .text_center()
                    .text_xs()
                    .text_color(palette.muted_foreground)
                    .child(if query.trim().is_empty() {
                        "Add a nickname above to get started."
                    } else {
                        "No users match your search."
                    })
                    .into_any_element(),
            );
        }
        for entry in rows
            .into_iter()
            .skip(page * USER_PAGE_SIZE)
            .take(USER_PAGE_SIZE)
        {
            let editing = self
                .nickname_edit
                .as_ref()
                .filter(|edit| edit.login == entry.login)
                .map(|edit| edit.input.clone());
            let nickname_cell: AnyElement = match editing {
                Some(input) => Input::new(&input).h(px(32.)).into_any_element(),
                None => {
                    let login = entry.login.clone();
                    let nickname = entry.nickname.clone();
                    div()
                        .id(SharedString::from(format!(
                            "settings-nickname-{}",
                            entry.login
                        )))
                        .h(px(32.))
                        .w_full()
                        .flex()
                        .items_center()
                        .px_2()
                        .rounded_md()
                        .border_1()
                        .border_color(gpui_kit::transparent_black())
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.foreground)
                        .cursor_pointer()
                        .hover(move |style| {
                            style
                                .border_color(palette.border)
                                .bg(palette.muted.opacity(0.3))
                        })
                        .on_click(cx.listener(move |dialog, _, window, cx| {
                            dialog.start_nickname_edit(login.clone(), nickname.clone(), window, cx)
                        }))
                        .child(div().truncate().child(entry.nickname.clone()))
                        .into_any_element()
                }
            };
            let remove_login = entry.login.clone();
            table.push(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_1p5()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.foreground)
                            .child(entry.login.clone()),
                    )
                    .child(div().flex_1().min_w_0().child(nickname_cell))
                    .child(
                        icon_button(
                            SharedString::from(format!("settings-remove-user-{}", entry.login)),
                            "trash",
                            ButtonVariant::GhostDanger,
                            ButtonSize::IconSm,
                            cx,
                        )
                        .on_click(cx.listener(move |dialog, _, _, cx| {
                            dialog.set_nickname(&remove_login, "", cx);
                        })),
                    )
                    .into_any_element(),
            );
        }

        let pagination = (total > USER_PAGE_SIZE).then(|| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_xs()
                .text_color(palette.muted_foreground)
                .child(format!("{total} users · page {} of {pages}", page + 1))
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(
                            disabled_when(
                                icon_button(
                                    "settings-users-prev",
                                    "chevron-left",
                                    ButtonVariant::Outline,
                                    ButtonSize::IconSm,
                                    cx,
                                ),
                                page == 0,
                            )
                            .on_click(cx.listener(
                                |dialog, _, _, cx| {
                                    dialog.user_page = dialog.user_page.saturating_sub(1);
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            disabled_when(
                                icon_button(
                                    "settings-users-next",
                                    "chevron-right",
                                    ButtonVariant::Outline,
                                    ButtonSize::IconSm,
                                    cx,
                                ),
                                page + 1 >= pages,
                            )
                            .on_click(cx.listener(
                                move |dialog, _, _, cx| {
                                    if dialog.user_page + 1 < pages {
                                        dialog.user_page += 1;
                                        cx.notify();
                                    }
                                },
                            )),
                        ),
                )
        });

        let users = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                Input::new(&self.user_search).h(px(32.)).prefix(
                    lucide("search")
                        .size(px(14.))
                        .text_color(palette.muted_foreground),
                ),
            )
            .child(group(table, cx))
            .children(pagination);

        tab(vec![
            section(
                "Add a user",
                Some("Give a chatter a nickname that replaces their name in chat."),
                add,
                cx,
            ),
            section("Users", None, users, cx),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(login: &str, nickname: &str) -> NicknameEntry {
        NicknameEntry {
            login: login.to_owned(),
            nickname: nickname.to_owned(),
        }
    }

    #[test]
    fn validates_nickname_format_and_conflicts() {
        let entries = vec![entry("alice", "Ally")];
        assert!(validate_nickname(&entries, "bob", "Bobby").is_ok());
        assert!(validate_nickname(&entries, "alice", "ally").is_ok());
        assert_eq!(
            validate_nickname(&entries, "bob", "ALLY").unwrap_err(),
            "\"Ally\" is already the nickname of @alice."
        );
        assert!(validate_nickname(&entries, "bob", "has space").is_err());
    }

    #[test]
    fn applies_and_removes_nicknames() {
        let mut config = AppConfig::default();
        apply_nickname(&mut config, "bob", "Bobby");
        apply_nickname(&mut config, "bob", "Robert");
        assert_eq!(config.nicknames.entries, vec![entry("bob", "Robert")]);
        apply_nickname(&mut config, "bob", "");
        assert!(config.nicknames.entries.is_empty());
    }

    #[test]
    fn filters_and_sorts_entries() {
        let entries = vec![
            entry("zed", "Zeta"),
            entry("amy", "Ace"),
            entry("bob", "Zorro"),
        ];
        let logins: Vec<_> = filter_entries(&entries, "z")
            .into_iter()
            .map(|e| e.login)
            .collect();
        assert_eq!(logins, vec!["bob", "zed"]);
        assert_eq!(normalize_login(" @Alice "), "alice");
    }
}
