pub fn normalize_login(input: &str) -> String {
    let trimmed = input.trim();
    let stripped = trimmed.strip_prefix('#').unwrap_or(trimmed);
    stripped.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::normalize_login;

    #[test]
    fn strips_hash_whitespace_and_case() {
        assert_eq!(normalize_login("  #ForSen "), "forsen");
        assert_eq!(normalize_login("xqc"), "xqc");
        assert_eq!(normalize_login("##a"), "#a");
        assert_eq!(normalize_login(""), "");
    }
}
