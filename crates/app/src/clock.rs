use gpui_kit::{App, Global};
use peepochat_config::ClockFormat;

#[cfg(target_os = "linux")]
#[path = "clock/linux.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "clock/macos.rs"]
mod native;
#[cfg(target_os = "windows")]
#[path = "clock/windows.rs"]
mod native;

struct SystemClock(ClockFormat);

impl Global for SystemClock {}

pub fn init(cx: &mut App) {
    set(native::detect().unwrap_or_default(), cx);
    #[cfg(target_os = "linux")]
    refresh(cx);
}

pub fn system(cx: &App) -> ClockFormat {
    cx.try_global::<SystemClock>()
        .map(|clock| clock.0)
        .unwrap_or_default()
}

pub fn refresh(cx: &mut App) {
    #[cfg(target_os = "linux")]
    if native::has_desktop_preference() {
        cx.spawn(async move |cx| match native::desktop_preference().await {
            Ok(Some(clock)) => cx.update(|cx| set(clock, cx)),
            Ok(None) => {}
            Err(error) => tracing::debug!(%error, "failed to read the desktop clock format"),
        })
        .detach();
    }
    #[cfg(not(target_os = "linux"))]
    if let Some(clock) = native::detect() {
        set(clock, cx);
    }
}

fn set(clock: ClockFormat, cx: &mut App) {
    if cx
        .try_global::<SystemClock>()
        .is_some_and(|current| current.0 == clock)
    {
        return;
    }
    cx.set_global(SystemClock(clock));
    cx.refresh_windows();
}

#[cfg(any(test, not(target_os = "linux")))]
fn from_date_pattern(pattern: &str) -> Option<ClockFormat> {
    let mut quoted = false;
    let mut hour = None;
    let mut meridiem = false;
    for character in pattern.chars() {
        match character {
            '\'' => quoted = !quoted,
            _ if quoted => {}
            'h' | 'K' => hour = Some(true),
            'H' | 'k' => hour = Some(false),
            'a' | 'b' | 'B' | 't' => meridiem = true,
            _ => {}
        }
    }
    Some(match (hour?, meridiem) {
        (false, _) => ClockFormat::TwentyFourHour,
        (true, false) => ClockFormat::TwelveHour,
        (true, true) => ClockFormat::TwelveHourMeridiem,
    })
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;

    #[test]
    fn date_patterns_ignore_quoted_literals() {
        for (pattern, expected) in [
            ("HH:mm", Some(ClockFormat::TwentyFourHour)),
            ("HH 'h' mm", Some(ClockFormat::TwentyFourHour)),
            ("h:mm tt", Some(ClockFormat::TwelveHourMeridiem)),
            ("tt h:mm", Some(ClockFormat::TwelveHourMeridiem)),
            ("h\u{202f}a", Some(ClockFormat::TwelveHourMeridiem)),
            ("aK時", Some(ClockFormat::TwelveHourMeridiem)),
            ("h:mm", Some(ClockFormat::TwelveHour)),
            ("'h'", None),
            ("", None),
        ] {
            assert_eq!(from_date_pattern(pattern), expected, "{pattern}");
        }
    }

    #[gpui_kit::test]
    fn the_system_clock_can_change_while_running(cx: &mut TestAppContext) {
        cx.update(|cx| {
            assert_eq!(system(cx), ClockFormat::TwentyFourHour);
            set(ClockFormat::TwelveHourMeridiem, cx);
            assert_eq!(system(cx), ClockFormat::TwelveHourMeridiem);
        });
    }
}
