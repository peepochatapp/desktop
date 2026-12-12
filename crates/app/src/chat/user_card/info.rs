use std::sync::Arc;

use chrono::{Datelike, Local, NaiveDate};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use peepochat_twitch::ivr::IvrSubage;

use super::UserCard;
use crate::chat::row::lucide;
use crate::theme::ActivePalette;
use crate::ui::text::{ShadcnRadius, TailwindText};
use crate::ui::tooltip::{Tooltip, TooltipExt};

const TILE_GAP: Pixels = px(8.);
const TILE_PADDING: Pixels = px(12.);
const MIN_TILE_WIDTH: Pixels = px(116.);

pub(super) enum ChannelInfo {
    Idle,
    Loading,
    Ready(Option<Arc<IvrSubage>>),
}

impl UserCard {
    pub(super) fn render_info(&self, cx: &Context<Self>) -> AnyElement {
        let user = self.user.as_deref();
        let profile = self.profile.as_deref();
        let bio = user
            .map(|user| user.description.trim())
            .filter(|bio| !bio.is_empty())
            .or_else(|| {
                profile
                    .map(|profile| profile.bio.trim())
                    .filter(|bio| !bio.is_empty())
            });
        let pending = if self.pending_profiles > 0 {
            "Loading…"
        } else {
            "Unavailable"
        };
        let created = user
            .and_then(|user| user.created_at)
            .or_else(|| profile.and_then(|profile| profile.created_at))
            .map(|at| at.with_timezone(&Local).format("%b %-d, %Y").to_string())
            .unwrap_or_else(|| pending.into());
        let subscription = match &self.channel_info {
            ChannelInfo::Ready(data) => subscription_label(data.as_deref()),
            _ => "Loading…".into(),
        };
        let mut fields = vec![("card-created", "Created", created, None)];
        if let Some(date) = self
            .followed_at
            .map(|at| at.with_timezone(&Local).date_naive())
        {
            let today = Local::now().date_naive();
            if date <= today {
                fields.push((
                    "card-following",
                    "Following",
                    date.format("%b %-d, %Y").to_string(),
                    Some(follow_age_label(date, today)),
                ));
            }
        }
        fields.push(("card-subscription", "Subscription", subscription, None));
        if let Some(role) = self.role() {
            fields.push(("card-account-type", "Account type", role.into(), None));
        }
        let (group_size, group_width) = if fields.len() == 4 {
            (2, MIN_TILE_WIDTH * 2. + TILE_GAP)
        } else {
            (1, MIN_TILE_WIDTH)
        };
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(TILE_GAP)
            .when_some(bio, |body, bio| {
                body.child(self.tile("card-bio", "Bio", bio, None, cx))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(TILE_GAP)
                    .children(fields.chunks(group_size).map(|group| {
                        div()
                            .flex()
                            .min_w_0()
                            .flex_basis(group_width)
                            .flex_grow_1()
                            .gap(TILE_GAP)
                            .children(group.iter().map(|(id, label, value, tooltip)| {
                                self.tile(id, label, value, tooltip.as_deref(), cx).flex_1()
                            }))
                    })),
            )
            .into_any_element()
    }

    fn tile(
        &self,
        id: &'static str,
        label: &'static str,
        value: &str,
        tooltip: Option<&str>,
        cx: &Context<Self>,
    ) -> impl IntoElement + Styled {
        let palette = *cx.palette();
        let copyable = id == "card-bio" || !matches!(value, "Loading…" | "Unavailable");
        let copied = self.copied(id);
        div()
            .id(id)
            .test_support()
            .group(id)
            .min_w_0()
            .tw_rounded_lg()
            .bg(palette.muted.opacity(0.6))
            .px(TILE_PADDING)
            .py_2p5()
            .when_some(tooltip, |tile, hint| {
                tile.app_tooltip(Tooltip::text(hint.to_owned()))
            })
            .when(copyable, |tile| {
                let value = value.to_owned();
                tile.cursor_pointer()
                    .hover(move |style| style.bg(palette.muted.opacity(0.9)))
                    .on_click(cx.listener(move |card, _, _, cx| {
                        card.copy_field(id, &value, cx);
                    }))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .tw_text_xs()
                    .text_color(palette.muted_foreground)
                    .child(label)
                    .when(copyable, |row| {
                        row.child(
                            div()
                                .flex()
                                .when(!copied, |icon| {
                                    icon.invisible().group_hover(id, |style| style.visible())
                                })
                                .child(lucide(if copied { "check" } else { "copy" }).size(px(13.))),
                        )
                    }),
            )
            .child(
                div()
                    .mt(px(2.))
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(value.to_owned()),
            )
    }
}

fn follow_age_label(start: NaiveDate, today: NaiveDate) -> String {
    let months = (today.year() - start.year()) * 12 + today.month() as i32
        - start.month() as i32
        - i32::from(today.day() < start.day());
    let duration =
        |count: i32, unit: &str| format!("{count} {unit}{}", if count == 1 { "" } else { "s" });
    match (months / 12, months % 12) {
        (0, 0) if today == start => "Today".into(),
        (0, 0) => duration((today - start).num_days() as i32, "day"),
        (0, months) => duration(months, "month"),
        (years, 0) => duration(years, "year"),
        (years, months) => format!("{}, {}", duration(years, "year"), duration(months, "month")),
    }
}

fn subscription_label(data: Option<&IvrSubage>) -> String {
    let Some(data) = data else {
        return "Unavailable".into();
    };
    if data.status_hidden {
        return "Hidden".into();
    }
    match data.cumulative.as_ref().map(|period| period.months) {
        Some(1) => "1 month".into(),
        Some(months) if months > 1 => format!("{months} months"),
        _ => "Not subscribed".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use peepochat_twitch::ivr::parse_subage_response;

    #[gpui_kit::test]
    fn info_tiles_reflow_and_copy_their_values(cx: &mut gpui_kit::TestAppContext) {
        use crate::windows::tests::{card_window, click};
        use gpui_kit::{VisualTestContext, size};

        let (_dir, handle) = card_window(cx);
        let mut card = VisualTestContext::from_window(handle, cx);
        card.update(|window, cx| {
            let view = gpui_kit::base::Root::read(window, cx)
                .view()
                .clone()
                .downcast::<UserCard>()
                .unwrap();
            view.update(cx, |card, cx| {
                let created = NaiveDate::from_ymd_opt(2022, 5, 12)
                    .unwrap()
                    .and_hms_opt(12, 0, 0)
                    .unwrap()
                    .and_local_timezone(Local)
                    .unwrap();
                card.profile = Some(Arc::new(peepochat_twitch::ivr::IvrUserProfile {
                    bio: "Hello 🐸".into(),
                    created_at: Some(created.to_utc()),
                    broadcaster_type: "Affiliate".into(),
                    ..Default::default()
                }));
                card.followed_at = Some(created.to_utc());
                card.channel_info = ChannelInfo::Ready(Some(Arc::new(
                    parse_subage_response(br#"{"cumulative":{"months":3},"followedAt":null}"#)
                        .unwrap(),
                )));
                cx.notify();
            });
        });
        card.run_until_parked();
        let fields = [
            ("card-created", "May 12, 2022"),
            ("card-following", "May 12, 2022"),
            ("card-subscription", "3 months"),
            ("card-account-type", "Affiliate"),
        ];
        for (width, columns) in [
            (352., 2),
            (456., 2),
            (519., 2),
            (520., 4),
            (720., 4),
            (376., 2),
        ] {
            cx.simulate_window_resize(handle, size(px(width), px(560.)));
            cx.run_until_parked();
            card.update(|window, _| {
                let bounds = |id: &'static str| {
                    gpui_kit::base::test_support::find(window, &[], &id.into())
                        .unwrap()
                        .bounds()
                };
                for id in ["card-copy-name", "card-copy-id"] {
                    assert_eq!(bounds(id).size, size(px(20.), px(20.)));
                }
                let bio = bounds("card-bio");
                let tiles = fields.map(|(id, _)| bounds(id));
                assert_eq!(bio.left(), tiles[0].left());
                assert_eq!(bio.right(), tiles[columns - 1].right());
                for (i, tile) in tiles.iter().enumerate() {
                    assert_eq!(tile.top() == tiles[0].top(), i < columns);
                    assert_eq!(tile.left(), tiles[i % columns].left());
                }
            });
        }
        for (id, value) in [
            ("card-copy-name", "Alice"),
            ("card-copy-id", "100"),
            ("card-bio", "Hello 🐸"),
        ]
        .into_iter()
        .chain(fields)
        {
            click(&mut card, id);
            assert_eq!(
                cx.update(|cx| cx.read_from_clipboard().unwrap().text())
                    .as_deref(),
                Some(value),
                "{id}"
            );
        }
    }

    #[gpui_kit::test]
    fn three_details_wrap_only_when_the_full_padding_would_not_fit(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{VisualTestContext, size};
        let (_dir, handle) = crate::windows::tests::card_window(cx);
        let mut card = VisualTestContext::from_window(handle, cx);
        card.update(|window, cx| {
            let view = gpui_kit::base::Root::read(window, cx)
                .view()
                .clone()
                .downcast::<UserCard>()
                .unwrap();
            view.update(cx, |card, cx| {
                card.profile = Some(Arc::new(peepochat_twitch::ivr::IvrUserProfile {
                    bio: "Am live, if not then uh not".into(),
                    broadcaster_type: "Affiliate".into(),
                    created_at: Some("2014-06-02T12:00:00Z".parse().unwrap()),
                    ..Default::default()
                }));
                card.channel_info = ChannelInfo::Ready(Some(Arc::new(
                    parse_subage_response(br#"{"cumulative":{"months":60}}"#).unwrap(),
                )));
                cx.notify();
            });
        });
        for width in [424., 400., 396., 395., 352., 720.] {
            cx.simulate_window_resize(handle, size(px(width), px(560.)));
            cx.run_until_parked();
            card.update(|window, _| {
                let bounds = |id: &'static str| {
                    gpui_kit::base::test_support::find(window, &[], &id.into())
                        .unwrap()
                        .bounds()
                };
                let bio = bounds("card-bio");
                let [created, subscription, account] =
                    ["card-created", "card-subscription", "card-account-type"].map(bounds);
                assert_eq!(created.left(), bio.left());
                assert_eq!(account.right(), bio.right());
                assert!(created.top() > bio.bottom());
                assert_eq!(created.top(), subscription.top());
                assert!((created.size.width - subscription.size.width).abs() <= px(1.));
                if width >= 396. {
                    assert_eq!(account.top(), created.top());
                    assert!((account.size.width - created.size.width).abs() <= px(1.));
                } else {
                    assert_eq!(subscription.right(), bio.right());
                    assert_eq!(account.left(), bio.left());
                    assert_eq!(account.top(), created.bottom() + TILE_GAP);
                }
            });
        }
    }

    #[gpui_kit::test]
    fn regular_accounts_and_unverified_follows_are_omitted(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::VisualTestContext;
        let (_dir, handle) = crate::windows::tests::card_window(cx);
        let mut card = VisualTestContext::from_window(handle, cx);
        card.update(|window, cx| {
            let view = gpui_kit::base::Root::read(window, cx)
                .view()
                .clone()
                .downcast::<UserCard>()
                .unwrap();
            view.update(cx, |card, cx| {
                card.profile = Some(Arc::new(peepochat_twitch::ivr::IvrUserProfile::default()));
                card.channel_info = ChannelInfo::Ready(Some(Arc::new(
                    parse_subage_response(br#"{"followedAt":"2021-01-01T00:00:00Z"}"#).unwrap(),
                )));
                cx.notify();
            });
        });
        card.run_until_parked();
        card.update(|window, _| {
            let visible = |id: &'static str| {
                gpui_kit::base::test_support::find(window, &[], &id.into()).is_some()
            };
            assert!(!visible("card-account-type"));
            assert!(!visible("card-following"));
            assert!(visible("card-created"));
            assert!(visible("card-subscription"));
        });
    }

    #[test]
    fn subscription_labels_distinguish_private_missing_and_unsubscribed() {
        assert_eq!(subscription_label(None), "Unavailable");
        for (body, label) in [
            (
                r#"{"statusHidden":true,"cumulative":{"months":3}}"#,
                "Hidden",
            ),
            (r#"{"cumulative":null}"#, "Not subscribed"),
            (r#"{"cumulative":{"months":1}}"#, "1 month"),
            (r#"{"cumulative":{"months":12}}"#, "12 months"),
        ] {
            let data = parse_subage_response(body.as_bytes()).unwrap();
            assert_eq!(subscription_label(Some(&data)), label);
        }
    }

    #[test]
    fn follow_age_handles_calendar_boundaries() {
        let start = NaiveDate::from_ymd_opt(2023, 11, 15).unwrap();
        for (year, month, day, label) in [
            (2023, 11, 15, "Today"),
            (2023, 11, 16, "1 day"),
            (2023, 12, 14, "29 days"),
            (2023, 12, 15, "1 month"),
            (2024, 11, 15, "1 year"),
            (2026, 1, 14, "2 years, 1 month"),
        ] {
            let today = NaiveDate::from_ymd_opt(year, month, day).unwrap();
            assert_eq!(follow_age_label(start, today), label);
        }
    }
}
