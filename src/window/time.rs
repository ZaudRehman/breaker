//! Time-based sliding window implementation.
//!
//! This window tracks all outcomes within a configured trailing duration.
//! Expired entries are pruned lazily on write and snapshot operations.

use alloc::collections::VecDeque;
use core::fmt;
use core::time::Duration;
use std::sync::Arc;
use std::time::Instant;

use crate::sync::Mutex;

use super::{Clock, Outcome, SlidingWindow, WindowSnapshot};

/// Default monotonic clock source backed by [`Instant::now`].
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// A manually controlled clock for deterministic tests.
///
/// This type is available only with the `testing` feature.
#[cfg(feature = "testing")]
#[derive(Debug, Clone)]
pub struct MockClock {
    inner: Arc<Mutex<Instant>>,
}

#[cfg(feature = "testing")]
impl MockClock {
    /// Creates a new mock clock starting at `Instant::now()`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Instant::now())),
        }
    }

    /// Advances the mock clock by `duration`.
    pub fn advance(&self, duration: Duration) {
        let mut guard = self.inner.lock();
        *guard += duration;
    }

    /// Returns the current mock instant.
    #[must_use]
    pub fn now_instant(&self) -> Instant {
        *self.inner.lock()
    }
}

#[cfg(feature = "testing")]
impl Default for MockClock {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "testing")]
impl Clock for MockClock {
    fn now(&self) -> Instant {
        self.now_instant()
    }
}

/// Time-based sliding window.
///
/// The window stores timestamped outcomes and retains only those within the
/// configured trailing duration.
pub(crate) struct TimeWindow<C> {
    clock: C,
    inner: Mutex<TimeWindowInner>,
}

impl<C> TimeWindow<C>
where
    C: Clock,
{
    /// Creates a new time-based window.
    ///
    /// # Panics
    ///
    /// Panics if `duration` is zero. The public config builder prevents this.
    pub(crate) fn new(duration: Duration, clock: C) -> Self {
        assert!(
            !duration.is_zero(),
            "time window duration must be greater than zero"
        );

        Self {
            clock,
            inner: Mutex::new(TimeWindowInner {
                duration,
                entries: VecDeque::new(),
                failure_count: 0,
            }),
        }
    }

    /// Returns the configured trailing duration.
    pub(crate) fn duration(&self) -> Duration {
        let guard = self.inner.lock();
        guard.duration
    }

    fn prune_locked(inner: &mut TimeWindowInner, now: Instant) {
        while let Some((timestamp, outcome)) = inner.entries.front().copied() {
            if now.saturating_duration_since(timestamp) < inner.duration {
                break;
            }

            inner.entries.pop_front();

            if outcome.is_failure() {
                inner.failure_count = inner.failure_count.saturating_sub(1);
            }
        }
    }
}

impl<C> fmt::Debug for TimeWindow<C>
where
    C: Clock + fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let snapshot = self.snapshot();

        f.debug_struct("TimeWindow")
            .field("duration", &self.duration())
            .field("failure_count", &snapshot.failure_count)
            .field("total_count", &snapshot.total_count)
            .finish()
    }
}

impl<C> SlidingWindow for TimeWindow<C>
where
    C: Clock + fmt::Debug,
{
    fn record(&self, outcome: Outcome) {
        let now = self.clock.now();
        let mut guard = self.inner.lock();

        Self::prune_locked(&mut guard, now);
        guard.entries.push_back((now, outcome));

        if outcome.is_failure() {
            guard.failure_count = guard.failure_count.saturating_add(1);
        }
    }

    fn snapshot(&self) -> WindowSnapshot {
        let now = self.clock.now();
        let mut guard = self.inner.lock();

        Self::prune_locked(&mut guard, now);

        WindowSnapshot {
            failure_count: guard.failure_count,
            total_count: guard.entries.len() as u32,
        }
    }

    fn clear(&self) {
        let mut guard = self.inner.lock();
        guard.entries.clear();
        guard.failure_count = 0;
    }
}

struct TimeWindowInner {
    duration: Duration,
    entries: VecDeque<(Instant, Outcome)>,
    failure_count: u32,
}