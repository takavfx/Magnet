//! Everything that calls libmpv, apart from drawing.

pub mod engine;
#[cfg_attr(
    target_os = "windows",
    expect(dead_code, reason = "Windows does not use the render API")
)]
pub mod ffi;

use std::sync::{Mutex, MutexGuard};

/// Locks a mutex that is never held across code that can panic.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .expect("no thread panics while it holds the lock")
}
