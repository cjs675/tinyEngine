//! Monotonic 64-bit salt counter seeded once from the venue clock (in nanoseconds).

use std::sync::Mutex;

pub struct SaltCounter {
    last: Mutex<Option<u64>>,
}

impl SaltCounter {
    pub fn new(start: Option<u64>) -> Self {
        Self { last: Mutex::new(start) }
    }

    pub fn next(&self, clock_ms: u64) -> u64 {
        let mut guard = self.last.lock().expect("salt mutex poisoned");
        let current = guard.unwrap_or_else(|| clock_ms.saturating_mul(1_000_000));
        let next = current.checked_add(1).expect("salt counter overflowed u64");
        *guard = Some(next);
        next
    }

    pub fn raise(&self, mark: u64) {
        let mut guard = self.last.lock().expect("salt mutex poisoned");
        if guard.is_none_or(|v| mark > v) {
            *guard = Some(mark);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monotonic_and_raise() {
        let c = SaltCounter::new(None);
        assert_eq!(c.next(1_000), 1_000_000_001);
        assert_eq!(c.next(9_999), 1_000_000_002);
        c.raise(500);
        assert_eq!(c.next(0), 1_000_000_003);
        c.raise(2_000_000_000);
        assert_eq!(c.next(0), 2_000_000_001);
    }
}
