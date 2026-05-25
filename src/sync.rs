//! Internal synchronization primitives.
//!
//! This module provides a small crate-local mutex abstraction so the rest of
//! the crate can use a single API in both `std` and `no_std + alloc` builds.
//!
//! Design goals:
//!
//! - Keep synchronization choices out of core logic modules.
//! - Use `std::sync::Mutex` when the `std` feature is enabled.
//! - Use `spin::Mutex` when building without `std`.
//! - Present one consistent interface to internal callers.
//!
//! This module is intentionally crate-private. It is an implementation detail,
//! not part of the public API contract.

use core::fmt;
use core::ops::{Deref, DerefMut};

#[cfg(feature = "std")]
type RawMutex<T> = std::sync::Mutex<T>;

#[cfg(not(feature = "std"))]
type RawMutex<T> = spin::Mutex<T>;

/// A crate-local mutex abstraction.
///
/// Under `std`, this wraps [`std::sync::Mutex`]. Under `no_std`, it wraps
/// [`spin::Mutex`].
///
/// The wrapper normalizes lock acquisition so internal callers do not need to
/// care about poisoning semantics under `std` or the absence of poisoning under
/// `spin`.
pub(crate) struct Mutex<T> {
    inner: RawMutex<T>,
}

impl<T> Mutex<T> {
    /// Creates a new mutex protecting `value`.
    pub(crate) fn new(value: T) -> Self {
        Self {
            inner: RawMutex::new(value),
        }
    }

    /// Acquires the mutex and returns a guard.
    ///
    /// Under `std`, poisoned mutexes are recovered by taking ownership of the
    /// inner guard. This crate treats poisoning as non-fatal because breaker
    /// state is not memory-unsafe to access after unwinding, and the library
    /// should remain available rather than permanently fail closed due to an
    /// earlier panic in user code.
    pub(crate) fn lock(&self) -> MutexGuard<'_, T> {
        #[cfg(feature = "std")]
        {
            let guard = match self.inner.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };

            MutexGuard {
                #[cfg(feature = "std")]
                inner: guard,
            }
        }

        #[cfg(not(feature = "std"))]
        {
            MutexGuard {
                #[cfg(not(feature = "std"))]
                inner: self.inner.lock(),
            }
        }
    }

    /// Returns a mutable reference to the underlying value.
    ///
    /// This requires exclusive access to the mutex itself and is mainly useful
    /// during initialization or test setup.
    pub(crate) fn get_mut(&mut self) -> &mut T {
        #[cfg(feature = "std")]
        {
            self.inner
                .get_mut()
                .expect("std mutex get_mut should not fail with exclusive access")
        }

        #[cfg(not(feature = "std"))]
        {
            self.inner.get_mut()
        }
    }

    /// Consumes the mutex and returns the inner value.
    pub(crate) fn into_inner(self) -> T {
        #[cfg(feature = "std")]
        {
            match self.inner.into_inner() {
                Ok(value) => value,
                Err(poisoned) => poisoned.into_inner(),
            }
        }

        #[cfg(not(feature = "std"))]
        {
            self.inner.into_inner()
        }
    }
}

impl<T: Default> Default for Mutex<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T> From<T> for Mutex<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T: fmt::Debug> fmt::Debug for Mutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Mutex { .. }")
    }
}

/// A guard returned by [`Mutex::lock`].
///
/// This guard dereferences to the protected value and automatically releases
/// the lock when dropped.
pub(crate) struct MutexGuard<'a, T> {
    #[cfg(feature = "std")]
    inner: std::sync::MutexGuard<'a, T>,

    #[cfg(not(feature = "std"))]
    inner: spin::MutexGuard<'a, T>,
}

impl<T> Deref for MutexGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<T> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl<T: fmt::Debug> fmt::Debug for MutexGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.inner, f)
    }
}