use std::collections::{HashSet, VecDeque};
use std::time::Duration;

use tokio::time::Instant;

pub const DEFAULT_JOIN_BUCKET_CAPACITY: usize = 15;
pub const DEFAULT_JOIN_BUCKET_WINDOW_MS: u64 = 10_000;
pub const DEFAULT_JOIN_BUCKET_WINDOW: Duration =
    Duration::from_millis(DEFAULT_JOIN_BUCKET_WINDOW_MS);

#[derive(Debug)]
pub struct IrcJoinQueue {
    capacity: usize,
    window: Duration,
    queue: VecDeque<String>,
    queued_set: HashSet<String>,
    sent_timestamps: VecDeque<Instant>,
}

impl Default for IrcJoinQueue {
    fn default() -> Self {
        Self::new(DEFAULT_JOIN_BUCKET_CAPACITY, DEFAULT_JOIN_BUCKET_WINDOW)
    }
}

impl IrcJoinQueue {
    pub fn new(capacity: usize, window: Duration) -> Self {
        Self {
            capacity: capacity.max(1),
            window: window.max(Duration::from_millis(1)),
            queue: VecDeque::new(),
            queued_set: HashSet::new(),
            sent_timestamps: VecDeque::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn contains(&self, channel: &str) -> bool {
        self.queued_set.contains(channel)
    }

    pub fn queued_channels(&self) -> Vec<String> {
        self.queue.iter().cloned().collect()
    }

    pub fn enqueue(&mut self, channel: String) -> bool {
        if !self.queued_set.insert(channel.clone()) {
            return false;
        }
        self.queue.push_back(channel);
        true
    }

    pub fn remove(&mut self, channel: &str) -> bool {
        if !self.queued_set.remove(channel) {
            return false;
        }
        if let Some(pos) = self.queue.iter().position(|item| item == channel) {
            self.queue.remove(pos);
        }
        true
    }

    pub fn clear(&mut self, reset_tokens: bool) {
        self.queue.clear();
        self.queued_set.clear();
        if reset_tokens {
            self.sent_timestamps.clear();
        }
    }

    pub fn pop_ready(&mut self, now: Instant) -> Vec<String> {
        self.prune_expired_timestamps(now);
        let mut dispatched = Vec::new();

        while self.sent_timestamps.len() < self.capacity {
            let Some(channel) = self.queue.pop_front() else {
                break;
            };
            self.queued_set.remove(&channel);
            self.sent_timestamps.push_back(now);
            dispatched.push(channel);
            self.prune_expired_timestamps(now);
        }

        dispatched
    }

    pub fn next_drain_at(&mut self, now: Instant) -> Option<Instant> {
        self.prune_expired_timestamps(now);
        if self.queue.is_empty() {
            return None;
        }
        if self.sent_timestamps.len() < self.capacity {
            return Some(now);
        }
        let oldest = *self.sent_timestamps.front()?;
        let expires_at = oldest + self.window;
        let min_next = now + Duration::from_millis(1);
        Some(expires_at.max(min_next))
    }

    fn prune_expired_timestamps(&mut self, now: Instant) {
        while let Some(&oldest) = self.sent_timestamps.front() {
            if now.saturating_duration_since(oldest) >= self.window {
                self.sent_timestamps.pop_front();
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use pretty_assertions::assert_eq;
    use tokio::time::{Instant, advance};

    use super::IrcJoinQueue;

    #[tokio::test(start_paused = true)]
    async fn dispatches_up_to_capacity_immediately_and_paces_overflow_until_window_expires() {
        let mut queue = IrcJoinQueue::new(3, Duration::from_millis(40));
        for channel in ["c1", "c2", "c3", "c4", "c5"] {
            queue.enqueue(channel.to_owned());
        }

        let mut dispatched = queue.pop_ready(Instant::now());
        assert_eq!(dispatched, vec!["c1", "c2", "c3"]);
        assert_eq!(queue.len(), 2);
        assert!(queue.contains("c4"));

        let next = queue.next_drain_at(Instant::now()).unwrap();
        assert_eq!(
            next.duration_since(Instant::now()),
            Duration::from_millis(40)
        );

        advance(Duration::from_millis(39)).await;
        assert!(queue.pop_ready(Instant::now()).is_empty());

        advance(Duration::from_millis(1)).await;
        dispatched.extend(queue.pop_ready(Instant::now()));
        assert_eq!(dispatched, vec!["c1", "c2", "c3", "c4", "c5"]);
        assert!(queue.is_empty());
        assert_eq!(queue.next_drain_at(Instant::now()), None);
    }

    #[tokio::test(start_paused = true)]
    async fn deduplicates_queued_channels_and_removes_cancelled_ones_before_dispatch() {
        let mut queue = IrcJoinQueue::new(2, Duration::from_millis(40));

        queue.enqueue("a".to_owned());
        queue.enqueue("b".to_owned());
        queue.enqueue("c".to_owned());
        queue.enqueue("c".to_owned());
        queue.enqueue("d".to_owned());

        let mut dispatched = queue.pop_ready(Instant::now());
        assert_eq!(dispatched, vec!["a", "b"]);
        assert_eq!(queue.len(), 2);

        assert!(queue.remove("c"));
        assert!(!queue.contains("c"));
        assert!(!queue.remove("c"));

        advance(Duration::from_millis(40)).await;
        dispatched.extend(queue.pop_ready(Instant::now()));
        assert_eq!(dispatched, vec!["a", "b", "d"]);

        queue.clear(true);
        assert!(queue.is_empty());
    }
}
