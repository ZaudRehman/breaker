//! Count-based sliding window implementation.
//!
//! This window tracks the most recent `N` outcomes using a ring buffer. It is
//! used to compute failure rate over the last `N` completed calls.

use alloc::boxed::Box;
use alloc::vec;

use crate::sync::Mutex;

use super::{Outcome, SlidingWindow, WindowSnapshot};

/// Count-based sliding window backed by a ring buffer.
///
/// The window stores the most recent `capacity` outcomes. When full, recording a
/// new outcome overwrites the oldest one and updates aggregate counts in O(1).
pub(crate) struct CountWindow {
    inner: Mutex<CountWindowInner>,
}

impl CountWindow {
    /// Creates a new count-based window with the provided capacity.
    ///
    /// # Panics
    ///
    /// Panics if `capacity == 0`. The public config builder prevents this.
    pub(crate) fn new(capacity: u32) -> Self {
        assert!(capacity > 0, "count window capacity must be greater than zero");

        let capacity = capacity as usize;
        let entries = vec![None; capacity].into_boxed_slice();

        Self {
            inner: Mutex::new(CountWindowInner {
                entries,
                next_index: 0,
                len: 0,
                failure_count: 0,
            }),
        }
    }

    /// Returns the configured capacity of the window.
    pub(crate) fn capacity(&self) -> u32 {
        let guard = self.inner.lock();
        guard.entries.len() as u32
    }
}

impl core::fmt::Debug for CountWindow {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let snapshot = self.snapshot();
        f.debug_struct("CountWindow")
            .field("capacity", &self.capacity())
            .field("failure_count", &snapshot.failure_count)
            .field("total_count", &snapshot.total_count)
            .finish()
    }
}

impl SlidingWindow for CountWindow {
    fn record(&self, outcome: Outcome) {
        let mut guard = self.inner.lock();
        let idx = guard.next_index;
        let previous = guard.entries[idx];

        if let Some(previous) = previous {
            if previous.is_failure() {
                guard.failure_count = guard.failure_count.saturating_sub(1);
            }
        } else {
            guard.len += 1;
        }

        if outcome.is_failure() {
            guard.failure_count = guard.failure_count.saturating_add(1);
        }

        guard.entries[idx] = Some(outcome);
        guard.next_index = (idx + 1) % guard.entries.len();
    }

    fn snapshot(&self) -> WindowSnapshot {
        let guard = self.inner.lock();
        WindowSnapshot {
            failure_count: guard.failure_count,
            total_count: guard.len as u32,
        }
    }

    fn clear(&self) {
        let mut guard = self.inner.lock();

        for entry in guard.entries.iter_mut() {
            *entry = None;
        }

        guard.next_index = 0;
        guard.len = 0;
        guard.failure_count = 0;
    }
}

struct CountWindowInner {
    entries: Box<[Option<Outcome>]>,
    next_index: usize,
    len: usize,
    failure_count: u32,
}