use std::ffi::CStr;

use ashpd::desktop::settings::Settings;
use peepochat_config::ClockFormat;

pub fn detect() -> Option<ClockFormat> {
    let locale = unsafe { libc::newlocale(libc::LC_TIME_MASK, c"".as_ptr(), std::ptr::null_mut()) };
    if locale.is_null() {
        return None;
    }
    let pattern = unsafe { CStr::from_ptr(libc::nl_langinfo_l(libc::T_FMT, locale)) }
        .to_string_lossy()
        .into_owned();
    unsafe { libc::freelocale(locale) };
    from_strftime(&pattern)
}

pub fn has_desktop_preference() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktops| {
        desktops
            .split(':')
            .any(|desktop| desktop.eq_ignore_ascii_case("GNOME"))
    })
}

pub async fn desktop_preference() -> ashpd::Result<Option<ClockFormat>> {
    let format = Settings::new()
        .await?
        .read::<String>("org.gnome.desktop.interface", "clock-format")
        .await?;
    Ok(match format.as_str() {
        "12h" => Some(ClockFormat::TwelveHourMeridiem),
        "24h" => Some(ClockFormat::TwentyFourHour),
        _ => None,
    })
}

fn from_strftime(pattern: &str) -> Option<ClockFormat> {
    let mut characters = pattern.chars();
    let mut twelve_hour = None;
    let mut meridiem = false;
    while let Some(character) = characters.next() {
        if character != '%' {
            continue;
        }
        let conversion = characters
            .find(|character| !matches!(character, '-' | '_' | '^' | '#' | 'E' | 'O' | '0'..='9'));
        match conversion {
            Some('r') => {
                twelve_hour = Some(true);
                meridiem = true;
            }
            Some('I' | 'l') => twelve_hour = Some(true),
            Some('H' | 'k' | 'R' | 'T') => twelve_hour = Some(false),
            Some('p' | 'P') => meridiem = true,
            _ => {}
        }
    }
    Some(match (twelve_hour?, meridiem) {
        (false, _) => ClockFormat::TwentyFourHour,
        (true, false) => ClockFormat::TwelveHour,
        (true, true) => ClockFormat::TwelveHourMeridiem,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_patterns_map_to_clock_formats() {
        for (pattern, expected) in [
            ("%r", Some(ClockFormat::TwelveHourMeridiem)),
            ("%I:%M:%S %p", Some(ClockFormat::TwelveHourMeridiem)),
            ("%-I:%M:%S %P", Some(ClockFormat::TwelveHourMeridiem)),
            ("%Ol:%OM", Some(ClockFormat::TwelveHour)),
            ("%T", Some(ClockFormat::TwentyFourHour)),
            ("%H:%M:%S", Some(ClockFormat::TwentyFourHour)),
            ("%%I", None),
            ("", None),
        ] {
            assert_eq!(from_strftime(pattern), expected, "{pattern}");
        }
    }
}
