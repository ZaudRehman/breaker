#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![deny(rustdoc::broken_intra_doc_links)]
#![deny(rustdoc::bare_urls)]

//! Production-grade, async-native circuit breaker for Rust.
//!
//! `breaker` protects callers from cascading failures when a downstream
//! dependency becomes degraded or unavailable. It implements the classic
//! three-state circuit breaker model:
//!
//! - [`State::Closed`]: calls execute normally and outcomes are recorded.
//! - [`State::Open`]: calls are rejected immediately without executing the
//!   operation.
//! - [`State::HalfOpen`]: exactly one probe call is allowed through to test
//!   recovery.
//!
//! The crate is designed to work in both `std` and `no_std + alloc` builds.
//! In `no_std`, the core count-window path remains available. In `std` builds,
//! time-based windows, monotonic timing, and richer diagnostics are enabled.
//!
//! # Capabilities
//!
//! - Count-based sliding windows in the core crate.
//! - Time-based sliding windows with the `std` feature.
//! - Default error-based failure classification.
//! - Per-call custom classification for domain-specific semantics.
//! - Structured observability via the optional `tracing` feature.
//! - Optional [`tower`] integration behind the `tower` feature.
//!
//! # Quick start
//!
//! ```rust,no_run
//! use breaker::{BreakerConfig, CircuitBreaker, Window};
//! use std::time::Duration;
//!
//! # async fn demo() -> Result<(), breaker::BreakerError<std::io::Error>> {
//! let config = BreakerConfig::builder()
//!     .failure_threshold(0.5)
//!     .minimum_call_count(10)
//!     .success_threshold(2)
//!     .probe_delay(Duration::from_secs(30))
//!     .window(Window::count(20))
//!     .build()
//!     .expect("valid breaker config");
//!
//! let breaker = CircuitBreaker::new(config);
//!
//! let _value = breaker
//!     .call(|| async { Ok::<_, std::io::Error>(42) })
//!     .await?;
//! # Ok(())
//! # }
//! ```
//!
//! # Feature flags
//!
//! - `std` *(default)*: Enables standard library support, time-based windows,
//!   retry timing, and clock abstractions.
//! - `tracing`: Enables structured tracing events.
//! - `tokio`: Enables Tokio-specific time/test integrations where applicable.
//! - `tower`: Enables [`BreakerLayer`] and [`BreakerService`].
//! - `testing`: Enables test-only helpers such as [`MockClock`].
//!
//! # Stability
//!
//! The public API exposed from the crate root is the intended primary surface.
//! Internal modules remain crate-private unless explicitly re-exported here.

extern crate alloc;

mod breaker;
mod config;
mod error;
mod state;
mod window;

#[cfg(feature = "tower")]
mod tower;

/// Internal synchronization abstraction.
///
/// This module is crate-private and exists to unify `std::sync::Mutex` and
/// `spin::Mutex` behind one internal interface.
mod sync;

pub use crate::breaker::CircuitBreaker;
pub use crate::config::{BreakerConfig, BreakerConfigBuilder, ConfigError, Window};
pub use crate::error::BreakerError;
pub use crate::state::{BreakerSnapshot, State};

#[cfg(feature = "std")]
pub use crate::window::{Clock, SystemClock};

#[cfg(feature = "testing")]
pub use crate::window::MockClock;

#[cfg(feature = "tower")]
pub use crate::tower::{BreakerFuture, BreakerLayer, BreakerService};