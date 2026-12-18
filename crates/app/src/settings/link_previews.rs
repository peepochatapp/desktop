use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext, Context, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};

use super::widgets::{SwitchRow, group, row_text, section, tab};
use super::{LinkSiteEdit, Settings};
use crate::chat::row::lucide;
use crate::link_previews::{BUILTIN_SITES, CustomSite, LinkPreviewSettings};
use crate::session::NoticeLevel;
use crate::ui::button::{ButtonSize, ButtonVariant, button, disabled_when, icon_button};
use crate::ui::tooltip::{Tooltip, TooltipExt};
use crate::ui_state::UiPrefs;

const SITE_ROW_HEIGHT: f32 = 38.;

fn update(cx: &mut App, change: impl FnOnce(&mut LinkPreviewSettings)) {
    UiPrefs::update(cx, |state| change(&mut state.link_previews));
    cx.refresh_windows();
}

fn try_update(
    cx: &mut App,
    change: impl FnOnce(&mut LinkPreviewSettings) -> Result<(), String>,
) -> Result<(), String> {
    let mut next = UiPrefs::state(cx).link_previews.clone();
    change(&mut next)?;
    update(cx, |settings| *settings = next);
    Ok(())
}

impl Settings {
    pub(super) fn add_link_site(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let domains = self.new_link_site.read(cx).value();
        if domains.trim().is_empty() {
            return;
        }
        match try_update(cx, |settings| settings.add_site(&domains)) {
            Ok(()) => self
                .new_link_site
                .update(cx, |input, cx| input.set_value("", window, cx)),
            Err(message) => self.notice(NoticeLevel::Error, message, cx),
        }
        cx.notify();
    }

    fn start_link_site_edit(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(domains) = UiPrefs::state(cx)
            .link_previews
            .custom_sites
            .iter()
            .find(|site| site.id == id)
            .map(|site| site.domains.join(", "))
        else {
            return;
        };
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("example.com");
            state.set_value(domains, window, cx);
            state
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |dialog, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    if dialog.commit_link_site_edit(cx) {
                        window.focus(&dialog.focus, cx);
                    }
                }
                InputEvent::Blur => {
                    dialog.commit_link_site_edit(cx);
                }
                _ => {}
            },
        );
        self.link_site_edit = Some(LinkSiteEdit {
            id,
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn commit_link_site_edit(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(edit) = &self.link_site_edit else {
            return true;
        };
        let id = edit.id.clone();
        let domains = edit.input.read(cx).value();
        let result = try_update(cx, |settings| settings.edit_site(&id, &domains));
        let saved = result.is_ok();
        match result {
            Ok(()) => self.link_site_edit = None,
            Err(message) => self.notice(NoticeLevel::Error, message, cx),
        }
        cx.notify();
        saved
    }

    fn remove_link_site(&mut self, id: &str, cx: &mut Context<Self>) {
        self.link_site_edit.take_if(|edit| edit.id == id);
        update(cx, |settings| {
            settings.custom_sites.retain(|site| site.id != id)
        });
        cx.notify();
    }

    fn render_link_site(
        &self,
        site: &CustomSite,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editing = self
            .link_site_edit
            .as_ref()
            .filter(|edit| edit.id == site.id)
            .map(|edit| edit.input.clone());
        let is_editing = editing.is_some();
        let others = site.domains.get(1..).unwrap_or_default().join(", ");
        let content = match editing {
            Some(input) => Input::new(&input).h(px(32.)).into_any_element(),
            None => row_text(
                site.domains.first().map_or("", String::as_str),
                (!others.is_empty()).then_some(others.as_str()),
                cx,
            )
            .into_any_element(),
        };
        let edit_id = site.id.clone();
        let remove_id = site.id.clone();
        let discard_id = site.id.clone();
        div()
            .flex()
            .items_center()
            .gap_1()
            .px_3()
            .py_2p5()
            .when(!enabled, |this| this.opacity(0.6))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(SITE_ROW_HEIGHT))
                    .mr_2()
                    .flex()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(content)),
            )
            .when(!is_editing, |this| {
                this.child(
                    icon_button(
                        SharedString::from(format!("settings-edit-link-site-{}", site.id)),
                        "pencil",
                        ButtonVariant::GhostMuted,
                        ButtonSize::IconSm,
                        cx,
                    )
                    .app_tooltip(Tooltip::text("Edit site"))
                    .on_click(cx.listener(move |dialog, _, window, cx| {
                        dialog.start_link_site_edit(edit_id.clone(), window, cx)
                    })),
                )
            })
            .child(
                icon_button(
                    SharedString::from(format!("settings-remove-link-site-{}", site.id)),
                    "trash",
                    ButtonVariant::GhostDanger,
                    ButtonSize::IconSm,
                    cx,
                )
                .app_tooltip(Tooltip::text("Remove site"))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |dialog, _, _, cx| {
                        if dialog
                            .link_site_edit
                            .take_if(|edit| edit.id == discard_id)
                            .is_some()
                        {
                            cx.notify();
                        }
                    }),
                )
                .on_click(
                    cx.listener(move |dialog, _, _, cx| dialog.remove_link_site(&remove_id, cx)),
                ),
            )
            .into_any_element()
    }

    pub(super) fn render_link_previews(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let settings = UiPrefs::state(cx).link_previews.clone();
        let enabled = settings.enabled;

        let feature = group(
            vec![
                SwitchRow::new("settings-link-previews", "Show link previews", enabled)
                    .description(
                        "Hovering a link to an allowed site loads that page to read its details. The site can see your IP address. Links to any other site are never loaded.",
                    )
                    .render(
                        |checked, _, cx| {
                            update(cx, |settings| settings.enabled = checked)
                        },
                        cx,
                    ),
            ],
            cx,
        );

        let part = |id: &'static str,
                    title: &str,
                    icon: &str,
                    checked: bool,
                    set: fn(&mut LinkPreviewSettings, bool)| {
            SwitchRow::new(id, title, checked)
                .icon(icon)
                .disabled(!enabled)
                .render(
                    move |checked, _, cx| update(cx, |settings| set(settings, checked)),
                    cx,
                )
        };
        let contents = group(
            vec![
                part(
                    "settings-link-thumbnail",
                    "Thumbnail",
                    "image",
                    settings.thumbnail,
                    |settings, checked| settings.thumbnail = checked,
                ),
                part(
                    "settings-link-title",
                    "Title",
                    "type",
                    settings.title,
                    |settings, checked| settings.title = checked,
                ),
                part(
                    "settings-link-creator",
                    "Creator",
                    "at-sign",
                    settings.creator,
                    |settings, checked| settings.creator = checked,
                ),
                part(
                    "settings-link-description",
                    "Description or post text",
                    "scroll-text",
                    settings.description,
                    |settings, checked| settings.description = checked,
                ),
                part(
                    "settings-link-site-name",
                    "Site name",
                    "hash",
                    settings.site_name,
                    |settings, checked| settings.site_name = checked,
                ),
            ],
            cx,
        );

        let builtin: Vec<AnyElement> = BUILTIN_SITES
            .iter()
            .map(|site| {
                SwitchRow::new(
                    SharedString::from(format!("settings-link-site-{}", site.id)),
                    site.name,
                    !settings.disabled_sites.contains(site.id),
                )
                .disabled(!enabled)
                .render(
                    |checked, _, cx| {
                        update(cx, |settings| {
                            if checked {
                                settings.disabled_sites.remove(site.id);
                            } else {
                                settings.disabled_sites.insert(site.id.to_owned());
                            }
                        })
                    },
                    cx,
                )
            })
            .collect();

        let mut custom: Vec<AnyElement> = settings
            .custom_sites
            .iter()
            .map(|site| self.render_link_site(site, enabled, cx))
            .collect();

        let can_add = !self.new_link_site.read(cx).value().trim().is_empty();
        custom.push(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2p5()
                .child(
                    div()
                        .flex_1()
                        .child(Input::new(&self.new_link_site).h(px(32.))),
                )
                .child(
                    disabled_when(
                        button(
                            "settings-add-link-site",
                            ButtonVariant::Outline,
                            ButtonSize::Sm,
                            cx,
                        ),
                        !can_add,
                    )
                    .when(can_add, |this| {
                        this.on_click(
                            cx.listener(|dialog, _, window, cx| dialog.add_link_site(window, cx)),
                        )
                    })
                    .child(lucide("plus").size(px(14.)))
                    .child("Add"),
                )
                .into_any_element(),
        );

        tab(vec![
            feature.into_any_element(),
            section(
                "Tooltip",
                Some("What to show when the site provides it."),
                contents,
                cx,
            ),
            section(
                "Your sites",
                Some(
                    "Enter a domain, or several separated by commas. Use *.example.com to include subdomains. Only add sites you trust.",
                ),
                group(custom, cx),
                cx,
            ),
            section(
                "Built-in sites",
                Some("Turn off any site you don't want loaded."),
                group(builtin, cx),
                cx,
            ),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::SettingsPage;
    use crate::windows::tests::{click, workspace};
    use gpui_kit::{TestAppContext, VisualTestContext};

    #[gpui_kit::test]
    fn custom_sites_can_be_added_and_invalid_domains_are_kept_for_editing(cx: &mut TestAppContext) {
        let (_dir, main, workspace, _) = workspace(cx);
        main.update(cx, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.open_settings_page(SettingsPage::LinkPreviews, window, cx)
            });
        })
        .unwrap();
        cx.run_until_parked();
        let settings = cx
            .windows()
            .into_iter()
            .find(|handle| *handle != main)
            .unwrap();
        let mut submit = |domains: &str| {
            settings
                .update(cx, |_, window, cx| {
                    let view = gpui_kit::base::Root::read(window, cx)
                        .view()
                        .clone()
                        .downcast::<Settings>()
                        .unwrap();
                    view.update(cx, |view, cx| {
                        view.new_link_site.update(cx, |input, cx| {
                            input.set_value(domains.to_owned(), window, cx)
                        });
                        view.add_link_site(window, cx);
                        (
                            UiPrefs::state(cx).link_previews.custom_sites.len(),
                            view.new_link_site.read(cx).value().to_string(),
                        )
                    })
                })
                .unwrap()
        };
        assert_eq!(submit("localhost"), (0, "localhost".into()));
        assert_eq!(submit("example.com"), (1, String::new()));
        assert_eq!(
            submit("https://example.com/a"),
            (1, "https://example.com/a".into())
        );
    }

    #[gpui_kit::test]
    fn added_sites_can_be_edited_in_place(cx: &mut TestAppContext) {
        let (_dir, main, workspace, _) = workspace(cx);
        cx.update(|cx| {
            UiPrefs::update(cx, |state| {
                let mut site = CustomSite::new("a.test").unwrap();
                site.id = "a".into();
                state.link_previews.custom_sites.push(site);
            })
        });
        main.update(cx, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.open_settings_page(SettingsPage::LinkPreviews, window, cx)
            });
        })
        .unwrap();
        cx.run_until_parked();
        let handle = cx
            .windows()
            .into_iter()
            .find(|handle| *handle != main)
            .unwrap();
        let mut view = VisualTestContext::from_window(handle, cx);
        view.update(|window, _| window.activate_window());
        view.simulate_resize(gpui_kit::size(px(900.), px(1400.)));
        view.run_until_parked();
        let domains = |view: &mut VisualTestContext| {
            view.update(|_, cx| {
                UiPrefs::state(cx).link_previews.custom_sites[0]
                    .domains
                    .clone()
            })
        };
        let editing = |view: &mut VisualTestContext| {
            view.update(|window, cx| {
                let settings = gpui_kit::base::Root::read(window, cx)
                    .view()
                    .clone()
                    .downcast::<Settings>()
                    .unwrap();
                settings.read(cx).link_site_edit.is_some()
            })
        };

        click(&mut view, "settings-edit-link-site-a");
        view.run_until_parked();
        view.simulate_input(", b.test");
        view.simulate_keystrokes("enter");
        view.run_until_parked();
        assert_eq!(domains(&mut view), ["a.test", "b.test"]);
        assert!(!editing(&mut view));

        click(&mut view, "settings-edit-link-site-a");
        view.run_until_parked();
        view.simulate_input(", nope");
        view.simulate_keystrokes("enter");
        view.run_until_parked();
        assert_eq!(domains(&mut view), ["a.test", "b.test"]);
        assert!(editing(&mut view));
        view.simulate_keystrokes("escape");
        view.run_until_parked();
        assert!(!editing(&mut view));
        assert_eq!(domains(&mut view), ["a.test", "b.test"]);

        click(&mut view, "settings-edit-link-site-a");
        view.run_until_parked();
        view.simulate_input(", nope");
        let toasts = std::rc::Rc::new(std::cell::Cell::new(0));
        let _observer = view.update(|window, cx| {
            let settings = gpui_kit::base::Root::read(window, cx)
                .view()
                .clone()
                .downcast::<Settings>()
                .unwrap();
            let layer = settings.read(cx).toasts.clone();
            let toasts = toasts.clone();
            cx.observe(&layer, move |_, _| toasts.set(toasts.get() + 1))
        });
        click(&mut view, "settings-remove-link-site-a");
        view.run_until_parked();
        view.update(|_, cx| {
            assert!(UiPrefs::state(cx).link_previews.custom_sites.is_empty());
        });
        assert!(!editing(&mut view));
        assert_eq!(toasts.get(), 0);
    }

    #[gpui_kit::test]
    fn editing_a_site_does_not_move_other_rows(cx: &mut TestAppContext) {
        let (_dir, main, workspace, _) = workspace(cx);
        cx.update(|cx| {
            UiPrefs::update(cx, |state| {
                for (id, domains) in [("a", "a.test, b.test"), ("b", "c.test")] {
                    let mut site = CustomSite::new(domains).unwrap();
                    site.id = id.into();
                    state.link_previews.custom_sites.push(site);
                }
            })
        });
        main.update(cx, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.open_settings_page(SettingsPage::LinkPreviews, window, cx)
            });
        })
        .unwrap();
        cx.run_until_parked();
        let handle = cx
            .windows()
            .into_iter()
            .find(|handle| *handle != main)
            .unwrap();
        let mut view = VisualTestContext::from_window(handle, cx);
        view.update(|window, _| window.activate_window());
        view.simulate_resize(gpui_kit::size(px(900.), px(1400.)));
        view.run_until_parked();
        let next_row = |view: &mut VisualTestContext| {
            view.update(|window, _| {
                gpui_kit::base::test_support::find(window, &[], &"settings-edit-link-site-b".into())
                    .unwrap()
                    .bounds()
            })
        };
        let before = next_row(&mut view);
        click(&mut view, "settings-edit-link-site-a");
        view.run_until_parked();
        assert_eq!(next_row(&mut view), before);

        view.simulate_input(", d.test");
        click(&mut view, "settings-edit-link-site-b");
        view.run_until_parked();
        view.update(|window, cx| {
            let settings = gpui_kit::base::Root::read(window, cx)
                .view()
                .clone()
                .downcast::<Settings>()
                .unwrap();
            assert_eq!(settings.read(cx).link_site_edit.as_ref().unwrap().id, "b");
            let sites = &UiPrefs::state(cx).link_previews.custom_sites;
            assert_eq!(sites[0].domains, ["a.test", "b.test", "d.test"]);
        });
    }
}
