//! Configuration types for the `breaker` crate.
//!
//! This module owns the immutable runtime configuration for a
//! [`CircuitBreaker`](crate::CircuitBreaker), along with the builder used to
//! construct and validate that configuration.

use core::fmt;
use core::time::Duration;

use thiserror::Error;

/// Immutable configuration for a [`CircuitBreaker`](crate::CircuitBreaker).
///
/// Construct instances via [`BreakerConfig::builder`]. Validation is performed
/// at build time, and invalid parameter combinations return [`ConfigError`].
///
/// # Defaults
///
/// - `failure_threshold`: `0.5`
/// - `minimum_call_count`: `5`
/// - `success_threshold`: `2`
/// - `probe_delay`: `30s`
/// - `window`: `Window::count(10)`
#[derive(Debug, Clone, PartialEq)]
pub struct BreakerConfig {
    pub(crate) failure_threshold: f64,
    pub(crate) minimum_call_count: u32,
    pub(crate) success_threshold: u32,
    pub(crate) probe_delay: Duration,
    pub(crate) window: Window,
}

impl BreakerConfig {
    /// Returns a new builder initialized with documented defaults.
    #[must_use]
    pub fn builder() -> BreakerConfigBuilder {
        BreakerConfigBuilder::default()
    }

    /// Returns the configured failure-rate threshold.
    #[must_use]
    pub fn failure_threshold(&self) -> f64 {
        self.failure_threshold
    }

    /// Returns the minimum number of calls required before evaluating failure rate.
    #[must_use]
    pub fn minimum_call_count(&self) -> u32 {
        self.minimum_call_count
    }

    /// Returns the number of consecutive successful probes required to close.
    #[must_use]
    pub fn success_threshold(&self) -> u32 {
        self.success_threshold
    }

    /// Returns how long the breaker remains open before allowing a recovery probe.
    ///
    /// In `no_std` builds, this value remains part of configuration so the public
    /// config shape stays stable, even though time-driven probing is unavailable.
    #[must_use]
    pub fn probe_delay(&self) -> Duration {
        self.probe_delay
    }

    /// Returns the configured sliding-window mode.
    #[must_use]
    pub fn window(&self) -> Window {
        self.window
    }
}

impl Default for BreakerConfig {
    fn default() -> Self {
        Self {
            failure_threshold: 0.5,
            minimum_call_count: 5,
            success_threshold: 2,
            probe_delay: Duration::from_secs(30),
            window: Window::count(10),
        }
    }
}

/// Sliding-window configuration.
///
/// A circuit breaker uses a sliding window to compute recent failure rate.
///
/// Available modes:
///
/// - [`Window::Count`]: track the most recent `size` calls
/// - [`Window::Time`]: track all calls within the last `duration`
///
/// The `Time` variant exists only when the `std` feature is enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Window {
    /// Count-based sliding window over the most recent `size` calls.
    Count {
        /// Number of recent calls retained in the window.
        size: u32,
    },

    /// Time-based sliding window over the last `duration`.
    #[cfg(feature = "std")]
    Time {
        /// Duration covered by the window.
        duration: Duration,
    },
}

impl Window {
    /// Creates a count-based sliding window configuration.
    #[must_use]
    pub const fn count(size: u32) -> Self {
        Self::Count { size }
    }

    /// Creates a time-based sliding window configuration.
    #[cfg(feature = "std")]
    #[must_use]
    pub const fn time(duration: Duration) -> Self {
        Self::Time { duration }
    }

    /// Returns the configured count size for a count-based window.
    #[must_use]
    pub const fn count_size(self) -> Option<u32> {
        match self {
            Self::Count { size } => Some(size),
            #[cfg(feature = "std")]
            Self::Time { .. } => None,
        }
    }

    /// Returns the configured duration for a time-based window.
    #[cfg(feature = "std")]
    #[must_use]
    pub const fn time_duration(self) -> Option<Duration> {
        match self {
            Self::Count { .. } => None,
            Self::Time { duration } => Some(duration),
        }
    }
}

impl Default for Window {
    fn default() -> Self {
        Self::count(10)
    }
}

/// Builder for [`BreakerConfig`].
///
/// This builder starts with documented defaults and validates all fields at
/// [`build`](Self::build) time.
#[derive(Debug, Clone, PartialEq)]
pub struct BreakerConfigBuilder {
    failure_threshold: f64,
    minimum_call_count: u32,
    success_threshold: u32,
    probe_delay: Duration,
    window: Window,
}

impl BreakerConfigBuilder {
    /// Sets the failure-rate threshold required to open the breaker.
    ///
    /// The value must be finite and in the inclusive range `0.0..=1.0`, and
    /// must be greater than `0.0`.
    #[must_use]
    pub fn failure_threshold(mut self, threshold: f64) -> Self {
        self.failure_threshold = threshold;
        self
    }

    /// Sets the minimum number of calls required before threshold evaluation.
    ///
    /// Must be greater than zero.
    #[must_use]
    pub fn minimum_call_count(mut self, count: u32) -> Self {
        self.minimum_call_count = count;
        self
    }

    /// Sets the number of consecutive successful probes required to close.
    ///
    /// Must be greater than zero.
    #[must_use]
    pub fn success_threshold(mut self, threshold: u32) -> Self {
        self.success_threshold = threshold;
        self
    }

    /// Sets how long the breaker remains open before allowing a recovery probe.
    ///
    /// Must be non-zero.
    #[must_use]
    pub fn probe_delay(mut self, delay: Duration) -> Self {
        self.probe_delay = delay;
        self
    }

    /// Sets the sliding-window configuration.
    #[must_use]
    pub fn window(mut self, window: Window) -> Self {
        self.window = window;
        self
    }

    /// Validates the builder state and returns an immutable configuration.
    pub fn build(self) -> Result<BreakerConfig, ConfigError> {
        validate_failure_threshold(self.failure_threshold)?;
        validate_minimum_call_count(self.minimum_call_count)?;
        validate_success_threshold(self.success_threshold)?;
        validate_probe_delay(self.probe_delay)?;
        validate_window(self.window)?;

        Ok(BreakerConfig {
            failure_threshold: self.failure_threshold,
            minimum_call_count: self.minimum_call_count,
            success_threshold: self.success_threshold,
            probe_delay: self.probe_delay,
            window: self.window,
        })
    }
}

impl Default for BreakerConfigBuilder {
    fn default() -> Self {
        let default = BreakerConfig::default();

        Self {
            failure_threshold: default.failure_threshold,
            minimum_call_count: default.minimum_call_count,
            success_threshold: default.success_threshold,
            probe_delay: default.probe_delay,
            window: default.window,
        }
    }
}

/// Errors returned when building an invalid [`BreakerConfig`].
#[derive(Debug, Clone, PartialEq, Error)]
#[non_exhaustive]
pub enum ConfigError {
    /// The failure threshold is outside the accepted range.
    #[error(
        "invalid failure_threshold {value}; expected a finite value in the range 0.0..=1.0"
    )]
    InvalidFailureThreshold {
        /// The rejected value.
        value: f64,
    },

    /// The minimum call count is zero.
    #[error("invalid minimum_call_count {value}; expected a value greater than zero")]
    InvalidMinimumCallCount {
        /// The rejected value.
        value: u32,
    },

    /// The success threshold is zero.
    #[error("invalid success_threshold {value}; expected a value greater than zero")]
    InvalidSuccessThreshold {
        /// The rejected value.
        value: u32,
    },

    /// The probe delay is zero.
    #[error("invalid probe_delay {value:?}; expected a non-zero duration")]
    InvalidProbeDelay {
        /// The rejected value.
        value: Duration,
    },

    /// The count-based window size is zero.
    #[error("invalid count window size {value}; expected a value greater than zero")]
    InvalidCountWindowSize {
        /// The rejected value.
        value: u32,
    },

    /// The time-based window duration is zero.
    #[cfg(feature = "std")]
    #[error("invalid time window duration {value:?}; expected a non-zero duration")]
    InvalidTimeWindowDuration {
        /// The rejected value.
        value: Duration,
    },
}

fn validate_failure_threshold(value: f64) -> Result<(), ConfigError> {
    if !value.is_finite() || !(0.0..=1.0).contains(&value) || value == 0.0 {
        return Err(ConfigError::InvalidFailureThreshold { value });
    }

    Ok(())
}

fn validate_minimum_call_count(value: u32) -> Result<(), ConfigError> {
    if value == 0 {
        return Err(ConfigError::InvalidMinimumCallCount { value });
    }

    Ok(())
}

fn validate_success_threshold(value: u32) -> Result<(), ConfigError> {
    if value == 0 {
        return Err(ConfigError::InvalidSuccessThreshold { value });
    }

    Ok(())
}

fn validate_probe_delay(value: Duration) -> Result<(), ConfigError> {
    if value.is_zero() {
        return Err(ConfigError::InvalidProbeDelay { value });
    }

    Ok(())
}

fn validate_window(window: Window) -> Result<(), ConfigError> {
    match window {
        Window::Count { size } if size == 0 => {
            Err(ConfigError::InvalidCountWindowSize { value: size })
        }
        #[cfg(feature = "std")]
        Window::Time { duration } if duration.is_zero() => {
            Err(ConfigError::InvalidTimeWindowDuration { value: duration })
        }
        _ => Ok(()),
    }
}

impl fmt::Display for BreakerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BreakerConfig")
            .field("failure_threshold", &self.failure_threshold)
            .field("minimum_call_count", &self.minimum_call_count)
            .field("success_threshold", &self.success_threshold)
            .field("probe_delay", &self.probe_delay)
            .field("window", &self.window)
            .finish()
    }
}