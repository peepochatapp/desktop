pub(crate) fn encode_uri_component(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &byte in input.as_bytes() {
        let unescaped = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            );
        if unescaped {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    out
}

pub(crate) fn normalize_login_list(logins: &[&str]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut result = Vec::new();
    for login in logins {
        let normalized = peepochat_model::normalize_login(login);
        if !normalized.is_empty() && seen.insert(normalized.clone()) {
            result.push(normalized);
        }
    }
    result
}

pub(crate) fn normalize_id_list(ids: &[&str]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut result = Vec::new();
    for id in ids {
        let trimmed = id.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            result.push(trimmed.to_string());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_uri_components_matching_js() {
        assert_eq!(encode_uri_component("viewer_1"), "viewer_1");
        assert_eq!(encode_uri_component("a/b"), "a%2Fb");
        assert_eq!(
            encode_uri_component("日本 語"),
            "%E6%97%A5%E6%9C%AC%20%E8%AA%9E"
        );
        assert_eq!(encode_uri_component("room&x=1"), "room%26x%3D1");
        assert_eq!(encode_uri_component("user#2"), "user%232");
    }
}
