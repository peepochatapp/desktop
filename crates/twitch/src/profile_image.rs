use url::Url;

const SIZES: [u32; 6] = [28, 50, 70, 150, 300, 600];

pub fn sized_profile_image_url(url: &str, min_extent: u32) -> Option<String> {
    let mut parsed = Url::parse(url).ok()?;
    if parsed.scheme() != "https"
        || !parsed
            .host_str()
            .is_some_and(|host| host.ends_with(".jtvnw.net"))
    {
        return None;
    }
    let segment = parsed.path_segments()?.next_back()?.to_owned();
    let (stem, extension) = segment.rsplit_once('.')?;
    let (prefix, dimensions) = stem.rsplit_once('-')?;
    if !prefix.contains("profile_image") {
        return None;
    }
    let (width, height) = dimensions.split_once('x')?;
    let current: u32 = width.parse().ok()?;
    if height.parse::<u32>().ok()? != current || !SIZES.contains(&current) {
        return None;
    }
    let target = SIZES
        .into_iter()
        .find(|size| *size >= min_extent)
        .unwrap_or(SIZES[SIZES.len() - 1]);
    if target == current {
        return None;
    }
    let directory = parsed.path().strip_suffix(segment.as_str())?.to_owned();
    parsed.set_path(&format!(
        "{directory}{prefix}-{target}x{target}.{extension}"
    ));
    Some(parsed.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CUSTOM: &str = "https://static-cdn.jtvnw.net/jtv_user_pictures/xqc-profile_image-9298dca608632101-600x600.jpeg";
    const DEFAULT: &str = "https://static-cdn.jtvnw.net/user-default-pictures-uv/cdd517fe-def4-11e9-948e-784f43822e80-profile_image-300x300.png";

    #[test]
    fn picks_smallest_variant_covering_extent() {
        assert_eq!(
            sized_profile_image_url(CUSTOM, 44).as_deref(),
            Some(
                "https://static-cdn.jtvnw.net/jtv_user_pictures/xqc-profile_image-9298dca608632101-50x50.jpeg"
            )
        );
        assert_eq!(
            sized_profile_image_url(DEFAULT, 88).as_deref(),
            Some(
                "https://static-cdn.jtvnw.net/user-default-pictures-uv/cdd517fe-def4-11e9-948e-784f43822e80-profile_image-150x150.png"
            )
        );
        assert_eq!(
            sized_profile_image_url(DEFAULT, 1).as_deref(),
            Some(
                "https://static-cdn.jtvnw.net/user-default-pictures-uv/cdd517fe-def4-11e9-948e-784f43822e80-profile_image-28x28.png"
            )
        );
    }

    #[test]
    fn caps_at_largest_variant() {
        assert_eq!(
            sized_profile_image_url(DEFAULT, 2000).as_deref(),
            Some(
                "https://static-cdn.jtvnw.net/user-default-pictures-uv/cdd517fe-def4-11e9-948e-784f43822e80-profile_image-600x600.png"
            )
        );
        assert_eq!(sized_profile_image_url(CUSTOM, 2000), None);
    }

    #[test]
    fn keeps_url_when_already_matching() {
        assert_eq!(sized_profile_image_url(DEFAULT, 300), None);
        assert_eq!(sized_profile_image_url(DEFAULT, 151), None);
    }

    #[test]
    fn ignores_unrecognised_urls() {
        for url in [
            "",
            "not a url",
            "http://static-cdn.jtvnw.net/jtv_user_pictures/a-profile_image-300x300.png",
            "https://example.com/jtv_user_pictures/a-profile_image-300x300.png",
            "https://static-cdn.jtvnw.net@example.com/a-profile_image-300x300.png",
            "https://static-cdn.jtvnw.net/jtv_user_pictures/a-profile_banner-480.png",
            "https://static-cdn.jtvnw.net/jtv_user_pictures/a-profile_image-300x150.png",
            "https://static-cdn.jtvnw.net/jtv_user_pictures/a-profile_image-64x64.png",
            "https://static-cdn.jtvnw.net/jtv_user_pictures/a-profile_image.png",
            "https://static-cdn.jtvnw.net/emoticons/v2/25/default/dark/1.0",
        ] {
            assert_eq!(sized_profile_image_url(url, 44), None, "{url}");
        }
    }
}
