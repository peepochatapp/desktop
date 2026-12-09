pub fn migrate_chat_font_family_input(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed == "default" {
        return String::new();
    }
    if trimmed == "mono" {
        return "mono".to_string();
    }
    value.to_string()
}

#[cfg(test)]
mod tests {
    use super::migrate_chat_font_family_input;

    #[test]
    fn migrates_legacy_presets_and_preserves_custom_fonts() {
        assert_eq!(migrate_chat_font_family_input("default"), "");
        assert_eq!(migrate_chat_font_family_input("  default  "), "");
        assert_eq!(migrate_chat_font_family_input("mono"), "mono");
        assert_eq!(migrate_chat_font_family_input("  mono  "), "mono");
        assert_eq!(migrate_chat_font_family_input("Comic Neue"), "Comic Neue");
        assert_eq!(migrate_chat_font_family_input(""), "");
    }
}
