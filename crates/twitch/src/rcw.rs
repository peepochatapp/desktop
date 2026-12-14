use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use peepochat_model::{EmoteImage, ResolvedBadge};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::helix::DEFAULT_REQUEST_TIMEOUT;

pub const RCW_MEMBERS_BASE_URL: &str = "https://api.rcw.lol/members";
pub const BADGE_DEFINITIONS_TTL: Duration = Duration::from_secs(24 * 60 * 60);
pub const MEMBER_ASSIGNMENTS_TTL: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Error)]
pub enum RcwError {
    #[error("{message} ({status})")]
    Status { status: u16, message: String },
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("decode error: {0}")]
    Decode(String),
}

impl RcwError {
    pub fn status_code(&self) -> Option<u16> {
        match self {
            RcwError::Status { status, .. } => Some(*status),
            RcwError::Network(_) | RcwError::Decode(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RcwMemberBadgeDefinition {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub image: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RcwMemberAssignment {
    #[serde(rename = "userId")]
    pub user_id: String,
    pub badge: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedMemberBadge {
    pub id: Arc<str>,
    pub title: Arc<str>,
    pub description: Arc<str>,
    pub image_url: Arc<str>,
}

impl ResolvedMemberBadge {
    pub fn to_resolved_badge(&self) -> ResolvedBadge {
        let description = if self.description.trim().is_empty() {
            None
        } else {
            Some(self.description.to_string())
        };
        ResolvedBadge {
            set: "rcw-member".to_string(),
            version: self.id.to_string(),
            title: self.title.to_string(),
            description,
            image: EmoteImage::single(Arc::clone(&self.image_url)),
            click_url: None,
        }
    }
}

pub fn parse_member_badge_definitions(
    body: &[u8],
) -> Result<Vec<RcwMemberBadgeDefinition>, RcwError> {
    serde_json::from_slice(body).map_err(|err| RcwError::Decode(err.to_string()))
}

pub fn parse_member_assignments(body: &[u8]) -> Result<Vec<RcwMemberAssignment>, RcwError> {
    serde_json::from_slice(body).map_err(|err| RcwError::Decode(err.to_string()))
}

pub fn build_member_badge_catalog(
    definitions: &[RcwMemberBadgeDefinition],
) -> HashMap<i64, ResolvedMemberBadge> {
    let mut catalog = HashMap::with_capacity(definitions.len());
    for def in definitions {
        catalog.insert(
            def.id,
            ResolvedMemberBadge {
                id: Arc::from(def.id.to_string()),
                title: Arc::from(def.name.as_str()),
                description: Arc::from(def.description.as_str()),
                image_url: Arc::from(def.image.as_str()),
            },
        );
    }
    catalog
}

pub fn build_member_badge_index(
    assignments: &[RcwMemberAssignment],
    catalog: &HashMap<i64, ResolvedMemberBadge>,
) -> HashMap<String, ResolvedMemberBadge> {
    let mut index = HashMap::with_capacity(assignments.len());
    for assignment in assignments {
        let Some(raw_badge) = assignment.badge.as_deref() else {
            continue;
        };
        let Ok(badge_id) = raw_badge.trim().parse::<i64>() else {
            continue;
        };
        if let Some(badge) = catalog.get(&badge_id) {
            index.insert(assignment.user_id.clone(), badge.clone());
        }
    }
    index.shrink_to_fit();
    index
}

pub fn resolve_member_badge<'a>(
    user_id: Option<&str>,
    index: &'a HashMap<String, ResolvedMemberBadge>,
) -> Option<&'a ResolvedMemberBadge> {
    let id = user_id.filter(|s| !s.is_empty())?;
    index.get(id)
}

pub async fn fetch_member_badge_definitions(
    http: &reqwest::Client,
) -> Result<Vec<RcwMemberBadgeDefinition>, RcwError> {
    let response = http
        .get(format!("{RCW_MEMBERS_BASE_URL}/badges"))
        .timeout(DEFAULT_REQUEST_TIMEOUT)
        .send()
        .await?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(RcwError::Status {
            status,
            message: "Could not load member badges.".to_string(),
        });
    }
    let body = response.bytes().await?;
    parse_member_badge_definitions(&body)
}

pub async fn fetch_member_assignments(
    http: &reqwest::Client,
) -> Result<Vec<RcwMemberAssignment>, RcwError> {
    let response = http
        .get(format!("{RCW_MEMBERS_BASE_URL}/list"))
        .timeout(DEFAULT_REQUEST_TIMEOUT)
        .send()
        .await?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(RcwError::Status {
            status,
            message: "Could not load member list.".to_string(),
        });
    }
    let body = response.bytes().await?;
    parse_member_assignments(&body)
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn parses_definitions_and_assignments() {
        let defs = parse_member_badge_definitions(
            br#"[{"id":1,"name":"OG","description":"Early","image":"https://x/1.png"}]"#,
        )
        .unwrap();
        assert_eq!(
            defs,
            vec![RcwMemberBadgeDefinition {
                id: 1,
                name: "OG".to_string(),
                description: "Early".to_string(),
                image: "https://x/1.png".to_string(),
            }]
        );

        let assignments = parse_member_assignments(
            br#"[{"userId":"42","badge":"1"},{"userId":"99","badge":null}]"#,
        )
        .unwrap();
        assert_eq!(assignments.len(), 2);
        assert_eq!(assignments[0].user_id, "42");
        assert_eq!(assignments[0].badge.as_deref(), Some("1"));
        assert_eq!(assignments[1].badge, None);
    }

    #[test]
    fn builds_catalog_and_index_and_resolves_badges() {
        let catalog = build_member_badge_catalog(&[
            RcwMemberBadgeDefinition {
                id: 1,
                name: "OG".to_string(),
                description: "Early supporter".to_string(),
                image: "https://x/1.png".to_string(),
            },
            RcwMemberBadgeDefinition {
                id: 2,
                name: "Dev".to_string(),
                description: "Developer".to_string(),
                image: "https://x/2.png".to_string(),
            },
        ]);
        assert_eq!(catalog.len(), 2);
        assert_eq!(
            catalog.get(&1),
            Some(&ResolvedMemberBadge {
                id: Arc::from("1"),
                title: Arc::from("OG"),
                description: Arc::from("Early supporter"),
                image_url: Arc::from("https://x/1.png"),
            })
        );

        let index = build_member_badge_index(
            &[
                RcwMemberAssignment {
                    user_id: "a".to_string(),
                    badge: Some("1".to_string()),
                },
                RcwMemberAssignment {
                    user_id: "a2".to_string(),
                    badge: Some("1".to_string()),
                },
                RcwMemberAssignment {
                    user_id: "b".to_string(),
                    badge: Some("2".to_string()),
                },
                RcwMemberAssignment {
                    user_id: "c".to_string(),
                    badge: None,
                },
                RcwMemberAssignment {
                    user_id: "d".to_string(),
                    badge: Some("abc".to_string()),
                },
                RcwMemberAssignment {
                    user_id: "e".to_string(),
                    badge: Some("99".to_string()),
                },
            ],
            &catalog,
        );

        assert_eq!(index.len(), 3);
        let a_badge = resolve_member_badge(Some("a"), &index).unwrap();
        let a2_badge = resolve_member_badge(Some("a2"), &index).unwrap();
        assert!(Arc::ptr_eq(&a_badge.title, &a2_badge.title));
        assert!(Arc::ptr_eq(&a_badge.image_url, &a2_badge.image_url));
        assert_eq!(
            resolve_member_badge(Some("b"), &index).map(|b| &*b.title),
            Some("Dev")
        );
        assert_eq!(resolve_member_badge(Some("c"), &index), None);
        assert_eq!(resolve_member_badge(None, &index), None);
    }
}
