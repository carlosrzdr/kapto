// SPDX-License-Identifier: Apache-2.0

//! Locking that outlives a panic elsewhere.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Locks `mutex`, using what it guards as it was left if a thread panicked
/// while holding it: that panic is reported where it happened, and one
/// failed thread shouldn't take every other one that shares the value down
/// with it.
pub fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
