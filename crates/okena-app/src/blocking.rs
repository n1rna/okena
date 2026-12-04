//! Run blocking work (a daemon round trip, a file read) off the UI thread.
//!
//! Views call [`unblock`] rather than `smol::unblock` directly. In the app it
//! is `smol::unblock`: the work runs on smol's blocking pool. Under
//! `cfg(test)` it runs the work inline when the future is first polled.
//!
//! The reason is GPUI's test scheduler: it owns every thread a test runs on.
//! A blocking-pool thread finishing mid-test wakes the view's local task from
//! a thread the scheduler doesn't know, and the scheduler aborts the whole
//! test process ("local task dropped by a thread that didn't spawn it").
//! Tests point their client at a closed port, so the inline call fails at
//! once and never holds the test thread.

use std::future::Future;

#[cfg(not(test))]
pub fn unblock<T, F>(f: F) -> impl Future<Output = T> + Send + 'static
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    smol::unblock(f)
}

#[cfg(test)]
pub fn unblock<T, F>(f: F) -> impl Future<Output = T> + Send + 'static
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    async move { f() }
}
