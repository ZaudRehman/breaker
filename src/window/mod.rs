//! Sliding-window abstractions and clock support.
//!
//! This module defines the shared outcome types and internal window trait used
//! by the breaker core.
//!
//! Capability split:
//!
//! - Count-based windows are part of the core crate and compile in
//!   `no_std + alloc` builds.
//! - Time-based windows and clock abstractions are available only with the
//!   `std` feature.

mod count;

#[cfg(feature = "std")]
mod time;

use core::fmt;

#[cfg(feature = "std")]
use core::time::Duration;

pub(crate) use count::CountWindow;

#[cfg(feature = "std")]
pub(crate) use time::TimeWindow;

#[cfg(feature = "std")]
pub use time::SystemClock;

#[cfg(feature = "testing")]
pub use time::MockClock;

/// A source of monotonic time for time-based windows and probe-delay checks.
///
/// This trait is public so users can inject deterministic clocks in tests and,
/// if needed, provide custom clock implementations for specialized runtimes.
///
/// Available only with the `std` feature because it is based on
/// [`std::time::Instant`].
#[cfg(feature = "std")]
pub trait Clock: Send + Sync + 'static {
    /// Returns the current instant from this clock.
    fn now(&self) -> std::time::Instant;
}

/// The outcome of a completed breaker-guarded call.
///
/// This is an internal accounting type, not a public classification API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The call outcome counted as success.
    Success,
    /// The call outcome counted as failure.
    Failure,
}

impl Outcome {
    /// Returns `true` if this outcome is a failure.
    pub(crate) const fn is_failure(self) -> bool {
        matches!(self, Self::Failure)
    }
}

/// Aggregate statistics returned by a sliding window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct WindowSnapshot {
    /// Number of failing outcomes currently in the window.
    pub(crate) failure_count: u32,
    /// Total number of outcomes currently in the window.
    pub(crate) total_count: u32,
}

impl WindowSnapshot {
    /// Returns an empty window snapshot.
    pub(crate) const fn empty() -> Self {
        Self {
            failure_count: 0,
            total_count: 0,
        }
    }

    /// Returns the current failure rate in the range `0.0..=1.0`.
    pub(crate) fn failure_rate(self) -> f64 {
        if self.total_count == 0 {
            0.0
        } else {
            self.failure_count as f64 / self.total_count as f64
        }
    }
}

impl Default for WindowSnapshot {
    fn default() -> Self {
        Self::empty()
    }
}

impl fmt::Display for WindowSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "failure_count={}, total_count={}, failure_rate={:.3}",
            self.failure_count,
            self.total_count,
            self.failure_rate()
        )
    }
}

/// Internal abstraction implemented by sliding-window backends.
///
/// This trait is crate-private on purpose. External implementations are not
/// supported in v0.1.0 because the breaker core depends on precise behavioral
/// guarantees around eviction and accounting.
pub(crate) trait SlidingWindow: Send + Sync + fmt::Debug {
    /// Records a completed outcome into the window.
    fn record(&self, outcome: Outcome);

    /// Returns a snapshot of the current window contents.
    fn snapshot(&self) -> WindowSnapshot;

    /// Clears all outcomes from the window.
    fn clear(&self);
}

/// Creates a saturating retry duration for snapshot/reporting use.
///
/// This helper centralizes the saturating behavior so callers never need to
/// manually guard against negative durations.
///
/// Available only with the `std` feature because it depends on
/// [`std::time::Instant`].
#[cfg(feature = "std")]
pub(crate) fn remaining_until(deadline: std::time::Instant, now: std::time::Instant) -> Duration {
    deadline.saturating_duration_since(now)
}