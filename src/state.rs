//! Lock-free state representation for the `breaker` crate.
//!
//! This module owns the packed atomic representation of the breaker's logical
//! state machine. It is intentionally low-level and policy-free: it knows about
//! states, generations, and CAS-based transitions, but not about sliding-window
//! accounting, probe delays, or Tower integration.

use core::fmt;
use core::sync::atomic::{AtomicU64, Ordering};

/// The logical state of the circuit breaker.
///
/// - [`Closed`]: calls are allowed through normally.
/// - [`Open`]: calls are rejected immediately.
/// - [`HalfOpen`]: exactly one probe call is allowed to test recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// Calls execute normally and outcomes are recorded.
    Closed,
    /// Calls are rejected immediately without executing the operation.
    Open,
    /// A single recovery probe is allowed through.
    HalfOpen,
}

impl State {
    const CLOSED_BITS: u64 = 0;
    const OPEN_BITS: u64 = 1;
    const HALF_OPEN_BITS: u64 = 2;

    const fn from_bits(bits: u64) -> Option<Self> {
        match bits {
            Self::CLOSED_BITS => Some(Self::Closed),
            Self::OPEN_BITS => Some(Self::Open),
            Self::HALF_OPEN_BITS => Some(Self::HalfOpen),
            _ => None,
        }
    }

    const fn bits(self) -> u64 {
        match self {
            Self::Closed => Self::CLOSED_BITS,
            Self::Open => Self::OPEN_BITS,
            Self::HalfOpen => Self::HALF_OPEN_BITS,
        }
    }
}

/// A point-in-time snapshot of the breaker's externally visible state.
///
/// This type is returned by [`crate::CircuitBreaker::snapshot`] and is also
/// attached to [`crate::BreakerError::Open`].
#[derive(Debug, Clone, PartialEq)]
pub struct BreakerSnapshot {
    /// Current logical state.
    pub state: State,
    /// Monotonic generation number of the breaker cycle.
    pub generation: u64,
    /// Number of failures currently represented in the active window.
    pub failure_count: u32,
    /// Total calls currently represented in the active window.
    pub call_count: u32,
    /// Current failure rate in the active window.
    pub failure_rate: f64,
    /// Time remaining until the next probe may be attempted.
    ///
    /// This field is present only when the `std` feature is enabled.
    #[cfg(feature = "std")]
    pub retry_after: Option<core::time::Duration>,
}

#[cfg(feature = "std")]
impl fmt::Display for BreakerSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.retry_after {
            Some(retry_after) => write!(
                f,
                "state={:?}, generation={}, failure_count={}, call_count={}, failure_rate={:.3}, retry_after={:?}",
                self.state,
                self.generation,
                self.failure_count,
                self.call_count,
                self.failure_rate,
                retry_after
            ),
            None => write!(
                f,
                "state={:?}, generation={}, failure_count={}, call_count={}, failure_rate={:.3}",
                self.state,
                self.generation,
                self.failure_count,
                self.call_count,
                self.failure_rate
            ),
        }
    }
}

#[cfg(not(feature = "std"))]
impl fmt::Display for BreakerSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "state={:?}, generation={}, failure_count={}, call_count={}, failure_rate={:.3}",
            self.state,
            self.generation,
            self.failure_count,
            self.call_count,
            self.failure_rate
        )
    }
}

/// A lock-free packed atomic state word.
///
/// Layout:
///
/// - bits `[1:0]`  => [`State`]
/// - bits `[63:2]` => generation counter
///
/// The generation is incremented on every transition into `Open`. This lets the
/// breaker invalidate stale probe attempts from an earlier open/half-open cycle.
#[derive(Debug)]
pub(crate) struct AtomicState {
    word: AtomicU64,
}

impl AtomicState {
    const STATE_MASK: u64 = 0b11;
    const GENERATION_SHIFT: u32 = 2;

    /// Creates a new atomic state initialized to `Closed`, generation `0`.
    pub(crate) const fn new() -> Self {
        Self {
            word: AtomicU64::new(Self::pack(State::Closed, 0)),
        }
    }

    /// Returns the current state and generation.
    ///
    /// Ordering: `Acquire` is sufficient because transitions publish updates
    /// with `AcqRel`, and readers only need to observe a committed state word.
    pub(crate) fn load(&self) -> StateWord {
        let raw = self.word.load(Ordering::Acquire);
        Self::unpack(raw)
    }

    /// Returns the current logical state.
    pub(crate) fn state(&self) -> State {
        self.load().state
    }

    /// Returns the current generation.
    pub(crate) fn generation(&self) -> u64 {
        self.load().generation
    }

    /// Resets the breaker to `Closed`, preserving generation.
    pub(crate) fn force_close(&self) {
        let current = self.load();
        let next = Self::pack(State::Closed, current.generation);
        self.word.store(next, Ordering::Release);
    }

    /// Attempts `Closed -> Open`, incrementing generation on success.
    pub(crate) fn try_open(&self, expected_generation: u64) -> Result<StateWord, StateWord> {
        let current = self.load();

        if current.state != State::Closed || current.generation != expected_generation {
            return Err(current);
        }

        let next_generation = current.generation.wrapping_add(1);
        let next_raw = Self::pack(State::Open, next_generation);

        match self.word.compare_exchange(
            Self::pack(current.state, current.generation),
            next_raw,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => Ok(StateWord {
                state: State::Open,
                generation: next_generation,
            }),
            Err(actual) => Err(Self::unpack(actual)),
        }
    }

    /// Attempts `Open -> HalfOpen` for the current generation.
    pub(crate) fn try_half_open(&self, expected_generation: u64) -> Result<StateWord, StateWord> {
        let current = self.load();

        if current.state != State::Open || current.generation != expected_generation {
            return Err(current);
        }

        let next_raw = Self::pack(State::HalfOpen, current.generation);

        match self.word.compare_exchange(
            Self::pack(current.state, current.generation),
            next_raw,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => Ok(StateWord {
                state: State::HalfOpen,
                generation: current.generation,
            }),
            Err(actual) => Err(Self::unpack(actual)),
        }
    }

    /// Attempts `HalfOpen -> Closed` for the current generation.
    pub(crate) fn try_close(&self, expected_generation: u64) -> Result<StateWord, StateWord> {
        let current = self.load();

        if current.state != State::HalfOpen || current.generation != expected_generation {
            return Err(current);
        }

        let next_raw = Self::pack(State::Closed, current.generation);

        match self.word.compare_exchange(
            Self::pack(current.state, current.generation),
            next_raw,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => Ok(StateWord {
                state: State::Closed,
                generation: current.generation,
            }),
            Err(actual) => Err(Self::unpack(actual)),
        }
    }

    /// Attempts `HalfOpen -> Open`, incrementing generation on success.
    pub(crate) fn reopen_from_half_open(
        &self,
        expected_generation: u64,
    ) -> Result<StateWord, StateWord> {
        let current = self.load();

        if current.state != State::HalfOpen || current.generation != expected_generation {
            return Err(current);
        }

        let next_generation = current.generation.wrapping_add(1);
        let next_raw = Self::pack(State::Open, next_generation);

        match self.word.compare_exchange(
            Self::pack(current.state, current.generation),
            next_raw,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => Ok(StateWord {
                state: State::Open,
                generation: next_generation,
            }),
            Err(actual) => Err(Self::unpack(actual)),
        }
    }

    const fn pack(state: State, generation: u64) -> u64 {
        (generation << Self::GENERATION_SHIFT) | state.bits()
    }

    const fn unpack(raw: u64) -> StateWord {
        let state_bits = raw & Self::STATE_MASK;
        let generation = raw >> Self::GENERATION_SHIFT;

        let state = match State::from_bits(state_bits) {
            Some(state) => state,
            None => State::Closed,
        };

        StateWord { state, generation }
    }
}

/// Decoded atomic state word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StateWord {
    /// Current logical state.
    pub(crate) state: State,
    /// Current monotonic generation.
    pub(crate) generation: u64,
}