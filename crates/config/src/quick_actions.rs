use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageQuickActionId {
    Copy,
    Reply,
    Delete,
    Timeout,
    Ban,
}

pub const MESSAGE_QUICK_ACTION_IDS: [MessageQuickActionId; 5] = [
    MessageQuickActionId::Copy,
    MessageQuickActionId::Reply,
    MessageQuickActionId::Delete,
    MessageQuickActionId::Timeout,
    MessageQuickActionId::Ban,
];

impl MessageQuickActionId {
    pub fn from_str_id(value: &str) -> Option<Self> {
        match value {
            "copy" => Some(Self::Copy),
            "reply" => Some(Self::Reply),
            "delete" => Some(Self::Delete),
            "timeout" => Some(Self::Timeout),
            "ban" => Some(Self::Ban),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Reply => "reply",
            Self::Delete => "delete",
            Self::Timeout => "timeout",
            Self::Ban => "ban",
        }
    }
}

pub fn is_message_quick_action_id(value: &str) -> bool {
    MessageQuickActionId::from_str_id(value).is_some()
}

pub fn create_default_message_quick_action_order() -> Vec<MessageQuickActionId> {
    MESSAGE_QUICK_ACTION_IDS.to_vec()
}

pub fn normalize_message_quick_action_order(
    input: &[MessageQuickActionId],
) -> Vec<MessageQuickActionId> {
    let mut order = Vec::with_capacity(MESSAGE_QUICK_ACTION_IDS.len());
    for &id in input {
        if !order.contains(&id) {
            order.push(id);
        }
    }
    for id in MESSAGE_QUICK_ACTION_IDS {
        if !order.contains(&id) {
            order.push(id);
        }
    }
    order
}

pub fn normalize_message_quick_action_order_value(
    input: Option<&Value>,
) -> Vec<MessageQuickActionId> {
    let mut order = Vec::with_capacity(MESSAGE_QUICK_ACTION_IDS.len());
    if let Some(items) = input.and_then(Value::as_array) {
        for item in items {
            if let Some(id) = item.as_str().and_then(MessageQuickActionId::from_str_id)
                && !order.contains(&id)
            {
                order.push(id);
            }
        }
    }
    for id in MESSAGE_QUICK_ACTION_IDS {
        if !order.contains(&id) {
            order.push(id);
        }
    }
    order
}

pub fn move_message_quick_action<F>(
    order: &[MessageQuickActionId],
    active_id: MessageQuickActionId,
    over_id: MessageQuickActionId,
    is_visible: F,
) -> Vec<MessageQuickActionId>
where
    F: Fn(MessageQuickActionId) -> bool,
{
    let normalized = normalize_message_quick_action_order(order);
    let visible: Vec<MessageQuickActionId> = normalized
        .iter()
        .copied()
        .filter(|&id| is_visible(id))
        .collect();
    let from_index = visible.iter().position(|&id| id == active_id);
    let to_index = visible.iter().position(|&id| id == over_id);
    let (Some(from_index), Some(to_index)) = (from_index, to_index) else {
        return normalized;
    };
    if from_index == to_index {
        return normalized;
    }

    let mut reordered = visible;
    reordered.remove(from_index);
    reordered.insert(to_index, active_id);

    let mut next_visible_index = 0;
    normalized
        .into_iter()
        .map(|id| {
            if is_visible(id) {
                let next = reordered[next_visible_index];
                next_visible_index += 1;
                next
            } else {
                id
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use serde_json::json;

    use super::{
        MESSAGE_QUICK_ACTION_IDS, MessageQuickActionId, move_message_quick_action,
        normalize_message_quick_action_order, normalize_message_quick_action_order_value,
    };

    #[test]
    fn normalize_returns_default_for_missing_or_invalid_input() {
        assert_eq!(
            normalize_message_quick_action_order_value(None),
            MESSAGE_QUICK_ACTION_IDS.to_vec()
        );
        assert_eq!(
            normalize_message_quick_action_order_value(Some(&json!("copy"))),
            MESSAGE_QUICK_ACTION_IDS.to_vec()
        );
    }

    #[test]
    fn normalize_keeps_valid_custom_order() {
        let order = vec![
            MessageQuickActionId::Ban,
            MessageQuickActionId::Timeout,
            MessageQuickActionId::Delete,
            MessageQuickActionId::Reply,
            MessageQuickActionId::Copy,
        ];
        assert_eq!(normalize_message_quick_action_order(&order), order);
    }

    #[test]
    fn normalize_drops_unknown_and_duplicates_and_appends_missing() {
        let value = json!(["ban", "nope", 4, "ban", "reply"]);
        assert_eq!(
            normalize_message_quick_action_order_value(Some(&value)),
            vec![
                MessageQuickActionId::Ban,
                MessageQuickActionId::Reply,
                MessageQuickActionId::Copy,
                MessageQuickActionId::Delete,
                MessageQuickActionId::Timeout,
            ]
        );
    }

    #[test]
    fn move_action_down() {
        assert_eq!(
            move_message_quick_action(
                &MESSAGE_QUICK_ACTION_IDS,
                MessageQuickActionId::Copy,
                MessageQuickActionId::Delete,
                |_| true,
            ),
            vec![
                MessageQuickActionId::Reply,
                MessageQuickActionId::Delete,
                MessageQuickActionId::Copy,
                MessageQuickActionId::Timeout,
                MessageQuickActionId::Ban,
            ]
        );
    }

    #[test]
    fn move_action_up() {
        assert_eq!(
            move_message_quick_action(
                &MESSAGE_QUICK_ACTION_IDS,
                MessageQuickActionId::Ban,
                MessageQuickActionId::Reply,
                |_| true,
            ),
            vec![
                MessageQuickActionId::Copy,
                MessageQuickActionId::Ban,
                MessageQuickActionId::Reply,
                MessageQuickActionId::Delete,
                MessageQuickActionId::Timeout,
            ]
        );
    }

    #[test]
    fn move_onto_itself_keeps_order() {
        assert_eq!(
            move_message_quick_action(
                &MESSAGE_QUICK_ACTION_IDS,
                MessageQuickActionId::Reply,
                MessageQuickActionId::Reply,
                |_| true,
            ),
            MESSAGE_QUICK_ACTION_IDS.to_vec()
        );
    }

    #[test]
    fn move_keeps_hidden_actions_in_their_slots() {
        let is_visible =
            |id| matches!(id, MessageQuickActionId::Copy | MessageQuickActionId::Reply);

        assert_eq!(
            move_message_quick_action(
                &[
                    MessageQuickActionId::Copy,
                    MessageQuickActionId::Ban,
                    MessageQuickActionId::Reply,
                    MessageQuickActionId::Delete,
                    MessageQuickActionId::Timeout,
                ],
                MessageQuickActionId::Copy,
                MessageQuickActionId::Reply,
                is_visible,
            ),
            vec![
                MessageQuickActionId::Reply,
                MessageQuickActionId::Ban,
                MessageQuickActionId::Copy,
                MessageQuickActionId::Delete,
                MessageQuickActionId::Timeout,
            ]
        );

        assert_eq!(
            move_message_quick_action(
                &[
                    MessageQuickActionId::Delete,
                    MessageQuickActionId::Reply,
                    MessageQuickActionId::Timeout,
                    MessageQuickActionId::Ban,
                    MessageQuickActionId::Copy,
                ],
                MessageQuickActionId::Copy,
                MessageQuickActionId::Reply,
                is_visible,
            ),
            vec![
                MessageQuickActionId::Delete,
                MessageQuickActionId::Copy,
                MessageQuickActionId::Timeout,
                MessageQuickActionId::Ban,
                MessageQuickActionId::Reply,
            ]
        );
    }

    #[test]
    fn move_ignores_moves_involving_hidden_actions() {
        let order = vec![
            MessageQuickActionId::Copy,
            MessageQuickActionId::Ban,
            MessageQuickActionId::Reply,
            MessageQuickActionId::Delete,
            MessageQuickActionId::Timeout,
        ];
        assert_eq!(
            move_message_quick_action(
                &order,
                MessageQuickActionId::Ban,
                MessageQuickActionId::Copy,
                |id| id != MessageQuickActionId::Ban,
            ),
            order
        );
    }

    #[test]
    fn move_does_not_mutate_input() {
        let order = MESSAGE_QUICK_ACTION_IDS.to_vec();
        let _ = move_message_quick_action(
            &order,
            MessageQuickActionId::Copy,
            MessageQuickActionId::Ban,
            |_| true,
        );
        assert_eq!(order, MESSAGE_QUICK_ACTION_IDS.to_vec());
    }
}
