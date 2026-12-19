use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, Focusable, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};

use super::Settings;
use super::widgets::{SwitchRow, field_row, group, section, tab};
use crate::chat::row::lucide;
use crate::session::NoticeLevel;
use crate::theme::ActivePalette;
use crate::ui::button::{ButtonSize, ButtonVariant, button, disabled_when};
use crate::ui::text::TailwindText;
use crate::ui_state::UiPrefs;
use crate::uploads::UploaderSettings;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    RequestUrl,
    FormName,
    Headers,
    Link,
    DeletionLink,
}

impl Field {
    const ALL: [Field; 5] = [
        Field::RequestUrl,
        Field::FormName,
        Field::Headers,
        Field::Link,
        Field::DeletionLink,
    ];

    fn label(self) -> &'static str {
        match self {
            Field::RequestUrl => "Request URL",
            Field::FormName => "Form field",
            Field::Headers => "Extra headers",
            Field::Link => "File link",
            Field::DeletionLink => "Deletion link",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Field::RequestUrl => "Files are sent to this address in a POST request.",
            Field::FormName => "The name of the form field the server reads the file from.",
            Field::Headers => {
                "Use Name: value, separated by semicolons. Saved unencrypted on this device."
            }
            Field::Link => {
                "Where to find the link in a JSON response, such as {data.link}. Leave empty if the server replies with only the link."
            }
            Field::DeletionLink => {
                "Where to find the link that deletes the file. It's shown in chat after an upload, and only you can see it."
            }
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Field::RequestUrl => "https://example.com/upload",
            Field::FormName => "file",
            Field::Headers => "Authorization: Bearer token",
            Field::Link => "{data.link}",
            Field::DeletionLink => "https://example.com/delete/{data.id}",
        }
    }

    fn value(self, settings: &UploaderSettings) -> &String {
        match self {
            Field::RequestUrl => &settings.request_url,
            Field::FormName => &settings.form_field,
            Field::Headers => &settings.headers,
            Field::Link => &settings.link,
            Field::DeletionLink => &settings.deletion_link,
        }
    }

    fn value_mut(self, settings: &mut UploaderSettings) -> &mut String {
        match self {
            Field::RequestUrl => &mut settings.request_url,
            Field::FormName => &mut settings.form_field,
            Field::Headers => &mut settings.headers,
            Field::Link => &mut settings.link,
            Field::DeletionLink => &mut settings.deletion_link,
        }
    }

    fn error(self, settings: &UploaderSettings) -> Option<String> {
        match self {
            Field::RequestUrl => settings.request_url_error(),
            Field::FormName => settings.form_field_error(),
            Field::Headers => settings.headers_error(),
            _ => None,
        }
    }
}

pub(super) struct UploaderForm {
    inputs: Vec<(Field, Entity<InputState>)>,
    pub(super) confirming_import: bool,
    _subscriptions: Vec<Subscription>,
}

impl UploaderForm {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let settings = UiPrefs::state(cx).file_uploader.clone();
        let mut subscriptions = Vec::new();
        let inputs = Field::ALL
            .into_iter()
            .map(|field| {
                let input = cx.new(|cx| {
                    let mut state = InputState::new(window, cx)
                        .placeholder(field.placeholder())
                        .masked(field == Field::Headers);
                    state.set_value(field.value(&settings).clone(), window, cx);
                    state
                });
                subscriptions.push(cx.subscribe_in(
                    &input,
                    window,
                    move |_, input, event: &InputEvent, _, cx| {
                        if matches!(event, InputEvent::Change) {
                            let value = input.read(cx).value().to_string();
                            update(cx, |settings| *field.value_mut(settings) = value);
                        }
                    },
                ));
                (field, input)
            })
            .collect();
        Self {
            inputs,
            confirming_import: false,
            _subscriptions: subscriptions,
        }
    }
}

fn update(cx: &mut App, change: impl FnOnce(&mut UploaderSettings)) {
    UiPrefs::update(cx, |state| change(&mut state.file_uploader));
}

impl Settings {
    pub(super) fn sync_uploader(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = UiPrefs::state(cx).file_uploader.clone();
        for (field, input) in &self.uploader.inputs {
            let value = field.value(&settings);
            let focused = input.read(cx).focus_handle(cx).is_focused(window);
            if !focused && input.read(cx).value().as_ref() != value {
                input.update(cx, |input, cx| input.set_value(value.clone(), window, cx));
            }
        }
        cx.notify();
    }

    fn import_uploader(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let payload = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        let imported = match UploaderSettings::import(&payload) {
            Ok(imported) => imported,
            Err(message) => {
                self.uploader.confirming_import = false;
                self.notice(NoticeLevel::Error, message, cx);
                cx.notify();
                return;
            }
        };
        if !self.uploader.confirming_import && !UiPrefs::state(cx).file_uploader.is_blank() {
            self.uploader.confirming_import = true;
            cx.notify();
            return;
        }
        self.uploader.confirming_import = false;
        window.focus(&self.focus, cx);
        update(cx, |settings| *settings = imported);
        self.notice(NoticeLevel::Success, "Uploader settings imported.", cx);
        self.sync_uploader(window, cx);
    }

    fn export_uploader(&mut self, cx: &mut Context<Self>) {
        let payload = UiPrefs::state(cx).file_uploader.export();
        cx.write_to_clipboard(ClipboardItem::new_string(payload));
        self.notice(
            NoticeLevel::Success,
            "Uploader settings copied. They include your extra headers.",
            cx,
        );
    }

    pub(super) fn render_file_uploader(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.palette();
        let settings = UiPrefs::state(cx).file_uploader.clone();
        let feature = group(
            vec![
                SwitchRow::new("settings-file-uploader", "Enable file uploader", settings.enabled)
                    .description(
                        "Drop a file on a chat, paste it, or use the paperclip button. Files are uploaded when you send the message, and the link takes their place.",
                    )
                    .render(
                        |checked, _, cx| update(cx, |settings| settings.enabled = checked),
                        cx,
                    ),
            ],
            cx,
        );

        let fields = self
            .uploader
            .inputs
            .iter()
            .map(|(field, input)| {
                let error = field.error(&settings);
                let input = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        Input::new(input)
                            .h(px(32.))
                            .when(*field == Field::Headers, |this| this.mask_toggle()),
                    )
                    .when_some(error, |this, error| {
                        this.child(
                            div()
                                .tw_text_xs()
                                .text_color(palette.destructive)
                                .child(error),
                        )
                    })
                    .into_any_element();
                field_row(field.label(), Some(field.description()), input, cx)
            })
            .collect();

        let confirming = self.uploader.confirming_import;
        let blank = settings.is_blank();
        let share = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                button(
                    "settings-import-uploader",
                    if confirming {
                        ButtonVariant::Destructive
                    } else {
                        ButtonVariant::Outline
                    },
                    ButtonSize::Sm,
                    cx,
                )
                .on_click(cx.listener(|dialog, _, window, cx| dialog.import_uploader(window, cx)))
                .child(lucide("download").size(px(14.)))
                .child(if confirming {
                    "Replace current settings"
                } else {
                    "Import from clipboard"
                }),
            )
            .when(confirming, |this| {
                this.child(
                    button(
                        "settings-import-uploader-cancel",
                        ButtonVariant::Outline,
                        ButtonSize::Sm,
                        cx,
                    )
                    .on_click(cx.listener(|dialog, _, _, cx| {
                        dialog.uploader.confirming_import = false;
                        cx.notify();
                    }))
                    .child("Cancel"),
                )
            })
            .when(!confirming, |this| {
                this.child(
                    disabled_when(
                        button(
                            "settings-export-uploader",
                            ButtonVariant::Outline,
                            ButtonSize::Sm,
                            cx,
                        ),
                        blank,
                    )
                    .when(!blank, |this| {
                        this.on_click(cx.listener(|dialog, _, _, cx| dialog.export_uploader(cx)))
                    })
                    .child(lucide("copy").size(px(14.)))
                    .child("Copy settings"),
                )
            });

        tab(vec![
            feature.into_any_element(),
            section(
                "Upload server",
                Some(
                    "Only use a server you trust. It receives the file, its name, and your IP address.",
                ),
                group(fields, cx),
                cx,
            ),
            section(
                "Share settings",
                Some(
                    "Works with settings copied from Chatterino and ShareX custom uploader files.",
                ),
                share,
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
    fn settings_can_be_edited_and_imported(cx: &mut TestAppContext) {
        let (_dir, main, workspace, _) = workspace(cx);
        main.update(cx, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.open_settings_page(SettingsPage::FileUploader, window, cx)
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
        let dialog = view.update(|window, cx| {
            gpui_kit::base::Root::read(window, cx)
                .view()
                .clone()
                .downcast::<Settings>()
                .unwrap()
        });
        let saved = |view: &mut VisualTestContext| {
            view.update(|_, cx| UiPrefs::state(cx).file_uploader.clone())
        };

        view.update(|window, cx| {
            let input = dialog.read(cx).uploader.inputs[0].1.clone();
            input.update(cx, |input, cx| input.focus(window, cx));
        });
        view.simulate_input("https://old.test/up");
        view.run_until_parked();
        assert_eq!(saved(&mut view).request_url, "https://old.test/up");

        view.write_to_clipboard(ClipboardItem::new_string("nope".into()));
        click(&mut view, "settings-import-uploader");
        view.run_until_parked();
        assert_eq!(saved(&mut view).request_url, "https://old.test/up");

        view.write_to_clipboard(ClipboardItem::new_string(
            r#"{"RequestURL":"https://new.test/up","FileFormName":"file","URL":"{link}"}"#.into(),
        ));
        click(&mut view, "settings-import-uploader");
        view.run_until_parked();
        assert_eq!(saved(&mut view).request_url, "https://old.test/up");
        click(&mut view, "settings-import-uploader");
        view.run_until_parked();
        let imported = saved(&mut view);
        assert!(imported.enabled);
        assert_eq!(imported.request_url, "https://new.test/up");
        assert_eq!(imported.link, "{link}");
        view.update(|_, cx| {
            for (field, input) in &dialog.read(cx).uploader.inputs {
                assert_eq!(input.read(cx).value().as_ref(), field.value(&imported));
            }
        });
    }
}
