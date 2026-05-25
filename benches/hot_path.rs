use std::hint::black_box;
use std::time::Duration;

use breaker::{BreakerConfig, BreakerError, CircuitBreaker, Window};
use criterion::{criterion_group, criterion_main, Criterion};

#[cfg(feature = "testing")]
use breaker::MockClock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TestError;

type StdBreaker = CircuitBreaker;

fn default_config() -> BreakerConfig {
    BreakerConfig::builder()
        .failurethreshold(0.5)
        .minimumcallcount(5)
        .successthreshold(2)
        .probedelay(Duration::from_secs(30))
        .window(Window::count(10))
        .build()
        .expect("benchmark config must be valid")
}

fn make_default_breaker() -> StdBreaker {
    CircuitBreaker::new(default_config())
}

fn make_open_breaker() -> StdBreaker {
    let breaker = make_default_breaker();

    for _ in 0..5 {
        let result = breaker.callsync(|| Err::<(), TestError>(TestError));
        assert!(matches!(result, Err(BreakerError::Inner(TestError))));
    }

    let rejected = breaker.callsync(|| Ok::<(), TestError>(()));
    assert!(matches!(rejected, Err(BreakerError::Open { .. })));

    breaker
}

#[cfg(feature = "testing")]
fn make_half_open_breaker() -> (CircuitBreaker<MockClock>, MockClock) {
    let clock = MockClock::new();

    let config = BreakerConfig::builder()
        .failurethreshold(0.5)
        .minimumcallcount(5)
        .successthreshold(2)
        .probedelay(Duration::from_secs(30))
        .window(Window::time(Duration::from_secs(60)))
        .build()
        .expect("benchmark config must be valid");

    let breaker = CircuitBreaker::withclock(config, clock.clone());

    for _ in 0..5 {
        let result = breaker.callsync(|| Err::<(), TestError>(TestError));
        assert!(matches!(result, Err(BreakerError::Inner(TestError))));
    }

    let rejected = breaker.callsync(|| Ok::<(), TestError>(()));
    assert!(matches!(rejected, Err(BreakerError::Open { .. })));

    clock.advance(Duration::from_secs(31));

    (breaker, clock)
}

fn bench_direct_success(c: &mut Criterion) {
    c.bench_function("direct_sync_success", |b| {
        b.iter(|| {
            let result = (|| Ok::<u64, TestError>(black_box(42_u64)))();

            match black_box(result) {
                Ok(v) => black_box(v),
                Err(_) => panic!("direct baseline must succeed"),
            }
        });
    });
}

fn bench_closed_success(c: &mut Criterion) {
    let breaker = make_default_breaker();

    c.bench_function("closed_breaker_callsync_success", |b| {
        b.iter(|| {
            let result = breaker.callsync(|| Ok::<u64, TestError>(black_box(42_u64)));

            match black_box(result) {
                Ok(v) => black_box(v),
                Err(BreakerError::Open { .. }) => {
                    panic!("closed-breaker success benchmark unexpectedly opened")
                }
                Err(BreakerError::Inner(_)) => {
                    panic!("closed-breaker success benchmark unexpectedly failed")
                }
                Err(_) => panic!("unexpected breaker error variant"),
            }
        });
    });
}

fn bench_closed_failure_no_transition(c: &mut Criterion) {
    let config = BreakerConfig::builder()
        .failurethreshold(1.0)
        .minimumcallcount(100)
        .successthreshold(2)
        .probedelay(Duration::from_secs(30))
        .window(Window::count(128))
        .build()
        .expect("benchmark config must be valid");

    let breaker = CircuitBreaker::new(config);

    c.bench_function("closed_breaker_callsync_failure_no_transition", |b| {
        b.iter(|| {
            let result = breaker.callsync(|| Err::<(), TestError>(TestError));

            match black_box(result) {
                Err(BreakerError::Inner(TestError)) => {}
                Err(BreakerError::Open { .. }) => {
                    panic!("failure-no-transition benchmark unexpectedly opened")
                }
                Ok(_) => panic!("failure-no-transition benchmark unexpectedly succeeded"),
                Err(_) => panic!("unexpected breaker error variant"),
            }
        });
    });
}

fn bench_open_fast_fail(c: &mut Criterion) {
    let breaker = make_open_breaker();

    c.bench_function("open_breaker_callsync_fast_fail", |b| {
        b.iter(|| {
            let result = breaker.callsync(|| -> Result<(), TestError> {
                panic!("open breaker must not execute the closure");
            });

            match black_box(result) {
                Err(BreakerError::Open { .. }) => {}
                Err(BreakerError::Inner(_)) => {
                    panic!("open fast-fail benchmark executed the inner closure")
                }
                Ok(_) => panic!("open fast-fail benchmark unexpectedly succeeded"),
                Err(_) => panic!("unexpected breaker error variant"),
            }
        });
    });
}

#[cfg(feature = "testing")]
fn bench_half_open_probe_success(c: &mut Criterion) {
    c.bench_function("half_open_probe_callsync_success", |b| {
        b.iter(|| {
            let (breaker, _clock) = make_half_open_breaker();

            let result = breaker.callsync(|| Ok::<u64, TestError>(black_box(7_u64)));

            match black_box(result) {
                Ok(v) => black_box(v),
                Err(BreakerError::Open { .. }) => {
                    panic!("half-open probe benchmark should allow the probe call")
                }
                Err(BreakerError::Inner(_)) => {
                    panic!("half-open probe benchmark unexpectedly failed")
                }
                Err(_) => panic!("unexpected breaker error variant"),
            }
        });
    });
}

#[cfg(feature = "testing")]
criterion_group!(
    benches,
    bench_direct_success,
    bench_closed_success,
    bench_closed_failure_no_transition,
    bench_open_fast_fail,
    bench_half_open_probe_success
);

#[cfg(not(feature = "testing"))]
criterion_group!(
    benches,
    bench_direct_success,
    bench_closed_success,
    bench_closed_failure_no_transition,
    bench_open_fast_fail
);

criterion_main!(benches);