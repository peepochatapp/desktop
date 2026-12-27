use objc2_foundation::{NSDateFormatter, NSLocale, NSString};
use peepochat_config::ClockFormat;

pub fn detect() -> Option<ClockFormat> {
    let pattern = NSDateFormatter::dateFormatFromTemplate_options_locale(
        &NSString::from_str("j"),
        0,
        Some(&NSLocale::autoupdatingCurrentLocale()),
    )?;
    super::from_date_pattern(&pattern.to_string())
}
