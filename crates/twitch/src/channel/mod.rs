pub mod avatars;
pub mod blocked;
pub mod broadcaster_profiles;
pub mod followed;
pub mod profile_refresh;
pub mod stream_display;

pub use avatars::*;
pub use blocked::*;
pub use broadcaster_profiles::*;
pub use followed::*;
pub use profile_refresh::*;
pub use stream_display::*;

pub fn normalize_channel_login(channel: &str) -> String {
    peepochat_model::normalize_login(channel)
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::normalize_channel_login;

    #[test]
    fn normalizes_channel_logins() {
        assert_eq!(normalize_channel_login("  #Forsen "), "forsen");
        assert_eq!(normalize_channel_login("xQc"), "xqc");
        assert_eq!(normalize_channel_login("##chan"), "#chan");
        assert_eq!(normalize_channel_login("chan#1"), "chan#1");
        assert_eq!(normalize_channel_login("   "), "");
        assert_eq!(normalize_channel_login("#"), "");
    }
}
