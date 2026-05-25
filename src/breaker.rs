//! Core circuit breaker implementation.
//!
//! Layering rules:
//! - Core behavior (atomic state machine, count-window) is available in
//!   `no_std + alloc` builds.
//! - Time-based windowing, `SystemClock`, `Instant`-based `retry_after`, and
//!   the clock-accepting constructor are available only when the `std`
//!   feature is set.

use alloc::sync::Arc;
use core::fmt;
use core::future::Future;

#[cfg(feature = "std")]
use core::time::Duration;
#[cfg(feature = "std")]
use std::time::Instant;

use crate::config::{BreakerConfig, Window};
use crate::error::BreakerError;
use crate::state::{AtomicState, BreakerSnapshot, State};
use crate::sync::Mutex;
use crate::window::{Outcome, SlidingWindow};

#[cfg(feature = "std")]
use crate::window::{remaining_until, Clock, CountWindow, SystemClock, TimeWindow};

#[cfg(not(feature = "std"))]
use crate::window::CountWindow;

/// A production-grade circuit breaker.
///
/// `CircuitBreaker` wraps fallible operations and protects callers from
/// cascading failures by tracking recent outcomes and temporarily rejecting
/// calls when the downstream dependency appears unhealthy.
pub struct CircuitBreaker {
    inner: Arc<Inner>,
}

struct Inner {
    config: BreakerConfig,
    state: AtomicState,
    window: Box<dyn SlidingWindow>,

    #[cfg(feature = "std")]
    clock: SystemClock,

    #[cfg(feature = "std")]
    open_since: Mutex<Option<Instant>>,

    half_open_successes: Mutex<u32>,
}

impl CircuitBreaker {
    /// Creates a new circuit breaker.
    ///
    /// In `std` builds, the breaker supports both count-based and time-based
    /// windows. In `no_std + alloc` builds, only count-based windows are
    /// supported.
    #[must_use]
    pub fn new(config: BreakerConfig) -> Self {
        let window = build_window(&config);

        Self {
            inner: Arc::new(Inner {
                config,
                state: AtomicState::new(),
                window,
                #[cfg(feature = "std")]
                clock: SystemClock,
                #[cfg(feature = "std")]
                open_since: Mutex::new(None),
                half_open_successes: Mutex::new(0),
            }),
        }
    }

    /// Executes an async operation through the breaker using the default
    /// classification policy: `Ok(_)` is success, `Err(_)` is failure.
    pub async fn call<F, Fut, T, E>(&self, f: F) -> Result<T, BreakerError<E>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        self.call_with_classifier(f, |result| result.is_err()).await
    }

    /// Executes an async operation through the breaker using a per-call classifier.
    pub async fn call_with_classifier<F, Fut, T, E, Classify>(
        &self,
        f: F,
        classify: Classify,
    ) -> Result<T, BreakerError<E>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
        Classify: FnOnce(&Result<T, E>) -> bool,
    {
        let permit = match self.begin_call() {
            Ok(permit) => permit,
            Err(snapshot) => return Err(BreakerError::Open { snapshot }),
        };

        let result = f().await;
        let outcome = if classify(&result) {
            Outcome::Failure
        } else {
            Outcome::Success
        };

        self.complete_call(permit, outcome);
        result.map_err(BreakerError::Inner)
    }

    /// Executes a synchronous operation through the breaker using the default
    /// classification policy: `Ok(_)` is success, `Err(_)` is failure.
    pub fn call_sync<F, T, E>(&self, f: F) -> Result<T, BreakerError<E>>
    where
        F: FnOnce() -> Result<T, E>,
    {
        self.call_sync_with_classifier(f, |result| result.is_err())
    }

    /// Executes a synchronous operation through the breaker using a per-call classifier.
    pub fn call_sync_with_classifier<F, T, E, Classify>(
        &self,
        f: F,
        classify: Classify,
    ) -> Result<T, BreakerError<E>>
    where
        F: FnOnce() -> Result<T, E>,
        Classify: FnOnce(&Result<T, E>) -> bool,
    {
        let permit = match self.begin_call() {
            Ok(permit) => permit,
            Err(snapshot) => return Err(BreakerError::Open { snapshot }),
        };

        let result = f();
        let outcome = if classify(&result) {
            Outcome::Failure
        } else {
            Outcome::Success
        };

        self.complete_call(permit, outcome);
        result.map_err(BreakerError::Inner)
    }

    /// Returns the current logical state.
    #[must_use]
    pub fn state(&self) -> State {
        self.inner.state.state()
    }

    /// Returns a point-in-time snapshot of breaker state and window statistics.
    #[must_use]
    pub fn snapshot(&self) -> BreakerSnapshot {
        let state_word = self.inner.state.load();
        let window = self.inner.window.snapshot();

        BreakerSnapshot {
            state: state_word.state,
            generation: state_word.generation,
            failure_count: window.failure_count,
            call_count: window.total_count,
            failure_rate: window.failure_rate(),
            #[cfg(feature = "std")]
            retry_after: self.retry_after_for_state(state_word.state),
        }
    }

    /// Manually resets the breaker to `Closed` and clears accumulated window state.
    pub fn reset(&self) {
        self.inner.state.force_close();
        self.inner.window.clear();

        #[cfg(feature = "std")]
        {
            let mut open_since = self.inner.open_since.lock();
            *open_since = None;
        }

        {
            let mut successes = self.inner.half_open_successes.lock();
            *successes = 0;
        }
    }

    /// Begins a breaker-guarded call and returns a permit if the call is allowed.
    pub(crate) fn begin_call(&self) -> Result<CallPermit, BreakerSnapshot> {
        loop {
            let current = self.inner.state.load();

            match current.state {
                State::Closed => {
                    return Ok(CallPermit::Closed {
                        generation: current.generation,
                    });
                }
                State::Open => {
                    #[cfg(feature = "std")]
                    {
                        if self.probe_delay_elapsed() {
                            if let Ok(next) = self.inner.state.try_half_open(current.generation) {
                                *self.inner.half_open_successes.lock() = 0;

                                #[cfg(feature = "tracing")]
                                tracing::info!(
                                    from = "open",
                                    to = "half_open",
                                    generation = next.generation,
                                    "circuit breaker probing"
                                );

                                return Ok(CallPermit::HalfOpenProbe {
                                    generation: next.generation,
                                });
                            }

                            continue;
                        }

                        #[cfg(feature = "tracing")]
                        tracing::debug!(state = "open", "circuit breaker rejected call");

                        return Err(self.snapshot());
                    }

                    #[cfg(not(feature = "std"))]
                    {
                        #[cfg(feature = "tracing")]
                        tracing::debug!(state = "open", "circuit breaker rejected call");

                        return Err(self.snapshot());
                    }
                }
                State::HalfOpen => {
                    #[cfg(feature = "tracing")]
                    tracing::debug!(state = "half_open", "probe already in progress");

                    return Err(self.snapshot());
                }
            }
        }
    }

    /// Completes a breaker-guarded call with its final classified outcome.
    pub(crate) fn complete_call(&self, permit: CallPermit, outcome: Outcome) {
        self.inner.window.record(outcome);

        match permit {
            CallPermit::Closed { generation } => {
                if outcome.is_failure() {
                    let snapshot = self.inner.window.snapshot();
                    let minimum_call_count = self.inner.config.minimum_call_count();
                    let failure_threshold = self.inner.config.failure_threshold();

                    if snapshot.total_count >= minimum_call_count
                        && snapshot.failure_rate() >= failure_threshold
                    {
                        if let Ok(next) = self.inner.state.try_open(generation) {
                            #[cfg(feature = "std")]
                            {
                                let mut open_since = self.inner.open_since.lock();
                                *open_since = Some(self.now());
                            }

                            {
                                let mut successes = self.inner.half_open_successes.lock();
                                *successes = 0;
                            }

                            #[cfg(feature = "tracing")]
                            tracing::warn!(
                                from = "closed",
                                to = "open",
                                generation = next.generation,
                                failure_rate = snapshot.failure_rate(),
                                call_count = snapshot.total_count,
                                "circuit breaker opened"
                            );
                        }
                    }
                }
            }
            CallPermit::HalfOpenProbe { generation } => match outcome {
                Outcome::Success => {
                    let mut successes = self.inner.half_open_successes.lock();
                    *successes += 1;

                    if *successes >= self.inner.config.success_threshold() {
                        if let Ok(next) = self.inner.state.try_close(generation) {
                            *successes = 0;

                            #[cfg(feature = "std")]
                            {
                                let mut open_since = self.inner.open_since.lock();
                                *open_since = None;
                            }

                            #[cfg(feature = "tracing")]
                            tracing::info!(
                                from = "half_open",
                                to = "closed",
                                generation = next.generation,
                                success_count = self.inner.config.success_threshold(),
                                "circuit breaker recovered"
                            );
                        }
                    }
                }
                Outcome::Failure => {
                    {
                        let mut successes = self.inner.half_open_successes.lock();
                        *successes = 0;
                    }

                    if let Ok(next) = self.inner.state.reopen_from_half_open(generation) {
                        #[cfg(feature = "std")]
                        {
                            let mut open_since = self.inner.open_since.lock();
                            *open_since = Some(self.now());
                        }

                        #[cfg(feature = "tracing")]
                        tracing::warn!(
                            from = "half_open",
                            to = "open",
                            generation = next.generation,
                            reason = "probe_failed",
                            "circuit breaker reopened"
                        );
                    }
                }
            },
        }
    }

    #[cfg(feature = "std")]
    fn now(&self) -> Instant {
        self.inner.clock.now()
    }

    #[cfg(feature = "std")]
    fn probe_delay_elapsed(&self) -> bool {
        let now = self.now();
        let open_since = *self.inner.open_since.lock();

        match open_since {
            Some(opened) => {
                now.saturating_duration_since(opened) >= self.inner.config.probe_delay()
            }
            None => false,
        }
    }

    #[cfg(feature = "std")]
    fn retry_after_for_state(&self, state: State) -> Option<Duration> {
        if state != State::Open {
            return None;
        }

        let now = self.now();
        let open_since = *self.inner.open_since.lock();

        open_since.map(|opened_at| {
            let deadline = opened_at + self.inner.config.probe_delay();
            remaining_until(deadline, now)
        })
    }
}

impl Clone for CircuitBreaker {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl fmt::Debug for CircuitBreaker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CircuitBreaker")
            .field("state", &self.state())
            .field("config", &self.inner.config)
            .finish()
    }
}

fn build_window(config: &BreakerConfig) -> Box<dyn SlidingWindow> {
    match config.window() {
        Window::Count { size } => Box::new(CountWindow::new(size)),
        #[cfg(feature = "std")]
        Window::Time { duration } => Box::new(TimeWindow::new(duration, SystemClock)),
        #[cfg(not(feature = "std"))]
        Window::Time { .. } => panic!("time-based windows require the `std` feature"),
    }
}

/// Admission token proving a call was accepted by the breaker.
/// Carries the generation observed at admission time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallPermit {
    Closed { generation: u64 },
    HalfOpenProbe { generation: u64 },
}