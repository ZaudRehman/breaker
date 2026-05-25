//! Error types for the `breaker` crate.
//!
//! All fallible operations in this crate return [`BreakerError<E>`], which
//! distinguishes between two fundamentally different failure modes:
//!
//! - The circuit breaker **rejected** the call before executing it
//!   ([`BreakerError::Open`]).
//! - The call **executed** and the inner operation returned an error
//!   ([`BreakerError::Inner`]).
//!
//! This distinction is critical for correct fallback logic: an [`Open`]
//! rejection means the dependency was not contacted at all, while an
//! [`Inner`] error means it was contacted and failed.
//!
//! [`Open`]: BreakerError::Open
//! [`Inner`]: BreakerError::Inner

use thiserror::Error;

use crate::state::BreakerSnapshot;

/// The error type returned by all [`CircuitBreaker`](crate::CircuitBreaker)
/// call methods.
///
/// # Variants
///
/// - [`Open`](Self::Open): The breaker rejected the call. The inner operation
///   was **not** executed. The attached [`BreakerSnapshot`] contains current
///   breaker state and recent window statistics. In `std` builds, the snapshot
///   also includes `retry_after` metadata for open-state rejections.
///
/// - [`Inner`](Self::Inner): The breaker allowed the call through, the
///   operation executed, and it returned `Err(E)`. The error value is wrapped
///   here.
///
/// # Pattern matching
///
/// ```rust,no_run
/// # use breaker::{BreakerConfig, BreakerError, CircuitBreaker};
/// # async fn example(breaker: CircuitBreaker) {
/// match breaker.call(|| async { Ok::<_, std::io::Error>(()) }).await {
///     Ok(_) => {}
///     Err(BreakerError::Open { snapshot }) => {
///         // The circuit is open. The dependency was not contacted.
///         eprintln!("circuit open: {snapshot}");
///
///         #[cfg(feature = "std")]
///         if let Some(retry_after) = snapshot.retry_after {
///             eprintln!("retry in {:?}", retry_after);
///         }
///     }
///     Err(BreakerError::Inner(e)) => {
///         // The call executed and returned an error.
///         eprintln!("call failed: {e}");
///     }
///     _ => {}
/// }
/// # }
/// ```
///
/// # Note on `#[non_exhaustive]`
///
/// This enum is marked `#[non_exhaustive]` to allow future variants without
/// breaking callers. Always include a wildcard arm when matching.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum BreakerError<E> {
    /// The circuit breaker rejected the call without executing the operation.
    ///
    /// The attached [`BreakerSnapshot`] provides diagnostic context such as the
    /// current state, call count, and failure rate. In `std` builds, it may
    /// also include the remaining time until the next probe is allowed.
    #[error("circuit breaker is open: {snapshot}")]
    Open {
        /// A point-in-time snapshot of the breaker's state at the moment of
        /// rejection.
        snapshot: BreakerSnapshot,
    },

    /// The call executed and the inner operation returned an error.
    ///
    /// The original error value from the wrapped operation is preserved here.
    #[error("inner call failed: {0}")]
    Inner(#[source] E),
}

impl<E: Clone> Clone for BreakerError<E> {
    fn clone(&self) -> Self {
        match self {
            Self::Open { snapshot } => Self::Open {
                snapshot: snapshot.clone(),
            },
            Self::Inner(e) => Self::Inner(e.clone()),
        }
    }
}

impl<E: PartialEq> PartialEq for BreakerError<E> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Open { snapshot: a }, Self::Open { snapshot: b }) => a == b,
            (Self::Inner(a), Self::Inner(b)) => a == b,
            _ => false,
        }
    }
}

impl<E> BreakerError<E> {
    /// Returns `true` if the breaker rejected the call due to being open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open { .. })
    }

    /// Returns `true` if the call executed and the inner operation failed.
    #[must_use]
    pub fn is_inner(&self) -> bool {
        matches!(self, Self::Inner(_))
    }

    /// Returns the inner error value if this is [`BreakerError::Inner`], or
    /// `None` if the breaker rejected the call.
    #[must_use]
    pub fn into_inner(self) -> Option<E> {
        match self {
            Self::Inner(e) => Some(e),
            _ => None,
        }
    }

    /// Returns a reference to the [`BreakerSnapshot`] if this is
    /// [`BreakerError::Open`].
    #[must_use]
    pub fn snapshot(&self) -> Option<&BreakerSnapshot> {
        match self {
            Self::Open { snapshot } => Some(snapshot),
            _ => None,
        }
    }
}