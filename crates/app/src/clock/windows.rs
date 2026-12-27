use peepochat_config::ClockFormat;
use windows_sys::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SSHORTTIME};

pub fn detect() -> Option<ClockFormat> {
    let mut buffer = [0u16; 80];
    let length = unsafe {
        GetLocaleInfoEx(
            std::ptr::null(),
            LOCALE_SSHORTTIME,
            buffer.as_mut_ptr(),
            buffer.len() as i32,
        )
    };
    let length = usize::try_from(length).ok()?.checked_sub(1)?;
    super::from_date_pattern(&String::from_utf16_lossy(&buffer[..length]))
}
