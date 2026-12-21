//! Host account operations accepted only on authenticated presence.
use std::sync::{Mutex, MutexGuard};
use tokio_util::sync::CancellationToken;

pub mod power;
pub mod wol;

pub trait Account: Clone + Send + Sync + 'static {
    fn is_guest(&self) -> bool;
    fn ended(&self) -> CancellationToken;

    fn active(&self) -> bool {
        !self.ended().is_cancelled()
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
