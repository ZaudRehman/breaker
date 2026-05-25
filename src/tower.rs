//! Tower integration for `breaker`.

#![cfg(feature = "tower")]

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use pin_project::pin_project;
use tower::{Layer, Service};

use crate::breaker::CallPermit;
use crate::{BreakerConfig, BreakerError, BreakerSnapshot, CircuitBreaker, State};
use crate::window::Outcome;

/// A [`tower::Layer`] that wraps services with a circuit breaker.
#[derive(Debug, Clone)]
pub struct BreakerLayer {
    config: BreakerConfig,
}

impl BreakerLayer {
    /// Creates a new layer with the provided breaker configuration.
    #[must_use]
    pub fn new(config: BreakerConfig) -> Self {
        Self { config }
    }
}

impl Default for BreakerLayer {
    fn default() -> Self {
        Self {
            config: BreakerConfig::default(),
        }
    }
}

impl<S> Layer<S> for BreakerLayer {
    type Service = BreakerService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        BreakerService::new(inner, self.config.clone())
    }
}

/// A [`tower::Service`] wrapped with a circuit breaker.
///
/// Clones of this service share the same breaker instance, so circuit state is
/// consistent across the entire service clone set.
pub struct BreakerService<S> {
    inner: S,
    breaker: Arc<CircuitBreaker>,
}

impl<S> BreakerService<S> {
    /// Creates a new breaker-wrapped service with its own breaker instance.
    #[must_use]
    pub fn new(inner: S, config: BreakerConfig) -> Self {
        Self {
            inner,
            breaker: Arc::new(CircuitBreaker::new(config)),
        }
    }

    /// Creates a new breaker-wrapped service using an existing breaker.
    #[must_use]
    pub fn with_breaker(inner: S, breaker: CircuitBreaker) -> Self {
        Self {
            inner,
            breaker: Arc::new(breaker),
        }
    }

    /// Returns a shared reference to the breaker.
    #[must_use]
    pub fn breaker(&self) -> &CircuitBreaker {
        &self.breaker
    }

    /// Returns a shared reference to the inner service.
    #[must_use]
    pub fn inner_ref(&self) -> &S {
        &self.inner
    }

    /// Returns a mutable reference to the inner service.
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut S {
        &mut self.inner
    }

    /// Consumes the wrapper and returns the inner service.
    #[must_use]
    pub fn into_inner(self) -> S {
        self.inner
    }
}

impl<S: Clone> Clone for BreakerService<S> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            breaker: Arc::clone(&self.breaker),
        }
    }
}

impl<S: std::fmt::Debug> std::fmt::Debug for BreakerService<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BreakerService")
            .field("inner", &self.inner)
            .field("breaker_state", &self.breaker.state())
            .finish()
    }
}

impl<S, Req> Service<Req> for BreakerService<S>
where
    S: Service<Req>,
    S::Future: Send + 'static,
    S::Error: std::error::Error + Send + Sync + 'static,
{
    type Response = S::Response;
    type Error = BreakerError<S::Error>;
    type Future = BreakerFuture<S::Future, S::Response, S::Error>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        if self.breaker.state() == State::Open {
            #[cfg(feature = "tracing")]
            tracing::debug!(state = "open", "tower service rejected readiness check");

            return Poll::Ready(Err(BreakerError::Open {
                snapshot: self.breaker.snapshot(),
            }));
        }

        self.inner.poll_ready(cx).map_err(BreakerError::Inner)
    }

    fn call(&mut self, req: Req) -> Self::Future {
        match self.breaker.begin_call() {
            Ok(permit) => BreakerFuture::running(
                self.inner.call(req),
                Arc::clone(&self.breaker),
                permit,
            ),
            Err(snapshot) => BreakerFuture::open(snapshot),
        }
    }
}

/// Future returned by [`BreakerService`].
///
/// This future owns the call permit granted by the breaker. When the inner
/// service future completes, it classifies the result and reports it back
/// through [`CircuitBreaker::complete_call`].
#[pin_project(project = BreakerFutureProj)]
pub struct BreakerFuture<F, T, E> {
    #[pin]
    state: BreakerFutureState<F, E>,
    _response: std::marker::PhantomData<T>,
}

#[pin_project(project = BreakerFutureStateProj)]
enum BreakerFutureState<F, E> {
    Running {
        #[pin]
        future: F,
        breaker: Arc<CircuitBreaker>,
        permit: CallPermit,
    },
    Open {
        snapshot: BreakerSnapshot,
    },
    Done,
    _Marker(std::marker::PhantomData<E>),
}

impl<F, T, E> BreakerFuture<F, T, E> {
    fn running(future: F, breaker: Arc<CircuitBreaker>, permit: CallPermit) -> Self {
        Self {
            state: BreakerFutureState::Running {
                future,
                breaker,
                permit,
            },
            _response: std::marker::PhantomData,
        }
    }

    fn open(snapshot: BreakerSnapshot) -> Self {
        Self {
            state: BreakerFutureState::Open { snapshot },
            _response: std::marker::PhantomData,
        }
    }
}

impl<F, T, E> Future for BreakerFuture<F, T, E>
where
    F: Future<Output = Result<T, E>>,
    E: std::error::Error + Send + Sync + 'static,
{
    type Output = Result<T, BreakerError<E>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut this = self.project();

        match this.state.as_mut().project() {
            BreakerFutureStateProj::Running {
                future,
                breaker,
                permit,
            } => match future.poll(cx) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(result) => {
                    let outcome = if result.is_err() {
                        Outcome::Failure
                    } else {
                        Outcome::Success
                    };

                    breaker.complete_call(*permit, outcome);
                    this.state.set(BreakerFutureState::Done);

                    Poll::Ready(result.map_err(BreakerError::Inner))
                }
            },
            BreakerFutureStateProj::Open { snapshot } => {
                let snapshot = snapshot.clone();
                this.state.set(BreakerFutureState::Done);
                Poll::Ready(Err(BreakerError::Open { snapshot }))
            }
            BreakerFutureStateProj::Done => {
                panic!("breaker future polled after completion")
            }
            BreakerFutureStateProj::_Marker(_) => unreachable!("marker state is never constructed"),
        }
    }
}