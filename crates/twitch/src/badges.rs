use std::collections::HashMap;
use std::sync::Arc;

use peepochat_model::{Badge, ResolvedBadge, badge_key};

use crate::helix::{ChatBadgeSet, HelixClient, HelixError};

pub type BadgeCatalog = HashMap<String, Arc<ResolvedBadge>>;

pub fn create_empty_badge_catalog() -> BadgeCatalog {
    HashMap::new()
}

pub fn build_badge_catalog(sets: &[ChatBadgeSet]) -> BadgeCatalog {
    let total: usize = sets.iter().map(|set| set.versions.len()).sum();
    let mut catalog = HashMap::with_capacity(total);
    for set in sets {
        for version in &set.versions {
            catalog.insert(
                badge_key(&set.set_id, &version.id),
                Arc::new(version.to_resolved_badge(&set.set_id)),
            );
        }
    }
    catalog.shrink_to_fit();
    catalog
}

pub fn merge_badge_catalogs(global: &BadgeCatalog, channel: &BadgeCatalog) -> BadgeCatalog {
    let mut merged = HashMap::with_capacity(global.len() + channel.len());
    for (key, value) in global {
        merged.insert(key.clone(), Arc::clone(value));
    }
    for (key, value) in channel {
        merged.insert(key.clone(), Arc::clone(value));
    }
    merged.shrink_to_fit();
    merged
}

pub fn resolve_message_badges<'a>(
    badges: &[Badge],
    catalog: &'a BadgeCatalog,
) -> Vec<&'a ResolvedBadge> {
    badges
        .iter()
        .filter_map(|badge| catalog.get(&badge.key()).map(Arc::as_ref))
        .collect()
}

pub async fn fetch_global_badge_catalog(client: &HelixClient) -> Result<BadgeCatalog, HelixError> {
    let sets = client.get_global_chat_badges().await?;
    Ok(build_badge_catalog(&sets))
}

pub async fn fetch_channel_badge_catalog(
    client: &HelixClient,
    broadcaster_id: &str,
) -> Result<BadgeCatalog, HelixError> {
    let sets = client.get_channel_chat_badges(broadcaster_id).await?;
    Ok(build_badge_catalog(&sets))
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::helix::ChatBadgeVersion;

    fn badge_set(set_id: &str, versions: &[&str], title_prefix: &str) -> ChatBadgeSet {
        ChatBadgeSet {
            set_id: set_id.to_string(),
            versions: versions
                .iter()
                .map(|id| ChatBadgeVersion {
                    id: (*id).to_string(),
                    title: format!("{title_prefix} {id}"),
                    description: String::new(),
                    image_url_1x: format!("https://example.test/{set_id}/{id}/1"),
                    image_url_2x: format!("https://example.test/{set_id}/{id}/2"),
                    image_url_4x: format!("https://example.test/{set_id}/{id}/4"),
                    click_url: None,
                })
                .collect(),
        }
    }

    #[test]
    fn indexes_every_version_of_every_set() {
        let catalog = build_badge_catalog(&[
            badge_set("subscriber", &["0", "3"], "subscriber"),
            badge_set("moderator", &["1"], "moderator"),
        ]);
        assert_eq!(catalog.len(), 3);
        let sub3 = catalog.get(&badge_key("subscriber", "3")).unwrap();
        assert_eq!(sub3.set, "subscriber");
        assert_eq!(sub3.version, "3");
        assert_eq!(
            sub3.image.url_2x.as_deref(),
            Some("https://example.test/subscriber/3/2")
        );
    }

    #[test]
    fn channel_badges_override_global_badges_with_the_same_key() {
        let global = build_badge_catalog(&[
            badge_set("subscriber", &["0"], "Global"),
            badge_set("vip", &["1"], "vip"),
        ]);
        let channel = build_badge_catalog(&[badge_set("subscriber", &["0"], "Channel")]);
        let merged = merge_badge_catalogs(&global, &channel);

        assert_eq!(
            merged
                .get(&badge_key("subscriber", "0"))
                .map(|b| b.title.as_str()),
            Some("Channel 0")
        );
        assert_eq!(
            merged.get(&badge_key("vip", "1")).map(|b| b.title.as_str()),
            Some("vip 1")
        );
        assert!(Arc::ptr_eq(
            merged.get(&badge_key("vip", "1")).unwrap(),
            global.get(&badge_key("vip", "1")).unwrap(),
        ));
        assert!(Arc::ptr_eq(
            merged.get(&badge_key("subscriber", "0")).unwrap(),
            channel.get(&badge_key("subscriber", "0")).unwrap(),
        ));
    }

    #[test]
    fn resolves_message_badges_in_order_and_skips_unknown() {
        let catalog = build_badge_catalog(&[
            badge_set("moderator", &["1"], "moderator"),
            badge_set("subscriber", &["12"], "subscriber"),
        ]);
        let resolved = resolve_message_badges(
            &[
                Badge::new("subscriber", "12"),
                Badge::new("subscriber", "99"),
                Badge::new("moderator", "1"),
            ],
            &catalog,
        );
        let keys: Vec<String> = resolved
            .into_iter()
            .map(|b| badge_key(&b.set, &b.version))
            .collect();
        assert_eq!(keys, vec!["subscriber/12", "moderator/1"]);
    }
}
