use std::collections::HashSet;
use std::sync::{Arc, LazyLock, RwLock};

struct StringPool {
    cap: usize,
    entries: RwLock<HashSet<Arc<str>>>,
}

impl StringPool {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            entries: RwLock::new(HashSet::new()),
        }
    }

    fn intern(&self, value: &str) -> Arc<str> {
        {
            let guard = self.entries.read().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = guard.get(value) {
                return Arc::clone(existing);
            }
            if guard.len() >= self.cap {
                return Arc::from(value);
            }
        }

        let mut guard = self.entries.write().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.get(value) {
            return Arc::clone(existing);
        }
        let arc: Arc<str> = Arc::from(value);
        if guard.len() < self.cap {
            guard.insert(Arc::clone(&arc));
        }
        arc
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.read().unwrap_or_else(|e| e.into_inner()).len()
    }
}

static CHANNEL_POOL: LazyLock<StringPool> = LazyLock::new(|| StringPool::new(512));
static ROOM_ID_POOL: LazyLock<StringPool> = LazyLock::new(|| StringPool::new(512));
static COLOR_POOL: LazyLock<StringPool> = LazyLock::new(|| StringPool::new(1024));
static BADGE_POOL: LazyLock<StringPool> = LazyLock::new(|| StringPool::new(2048));

pub fn intern_channel(value: &str) -> Arc<str> {
    CHANNEL_POOL.intern(value)
}

pub fn intern_room_id(value: &str) -> Arc<str> {
    ROOM_ID_POOL.intern(value)
}

pub fn intern_color(value: &str) -> Arc<str> {
    COLOR_POOL.intern(value)
}

pub fn intern_badge(value: &str) -> Arc<str> {
    BADGE_POOL.intern(value)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{StringPool, intern_badge, intern_channel, intern_color, intern_room_id};

    #[test]
    fn shares_allocations_for_equal_strings_and_enforces_cap() {
        let pool = StringPool::new(2);
        let a1 = pool.intern("alpha");
        let a2 = pool.intern("alpha");
        let b1 = pool.intern("beta");
        let c1 = pool.intern("gamma");
        let c2 = pool.intern("gamma");

        assert!(Arc::ptr_eq(&a1, &a2));
        assert_eq!(pool.len(), 2);
        assert_eq!(&*b1, "beta");
        assert_eq!(&*c1, "gamma");
        assert!(!Arc::ptr_eq(&c1, &c2));
    }

    #[test]
    fn domain_pools_share_identical_values() {
        assert!(Arc::ptr_eq(
            &intern_channel("forsen"),
            &intern_channel("forsen")
        ));
        assert!(Arc::ptr_eq(
            &intern_room_id("22484632"),
            &intern_room_id("22484632")
        ));
        assert!(Arc::ptr_eq(
            &intern_color("#FF0000"),
            &intern_color("#FF0000")
        ));
        assert!(Arc::ptr_eq(
            &intern_badge("subscriber"),
            &intern_badge("subscriber")
        ));
    }
}
