//! File management and transfer, FILE v2 (`docs/protocol/v2-design.md` §8.1):
//! typed requests on the session channel, file data as `TRANSFER`/`FLOW` on
//! the bulk channel.
#[cfg(feature = "host")]
pub(crate) mod host;
pub(crate) use farwing_client_core::features::file_transfer::{model, wire};
mod storage;
#[cfg(feature = "controller")]
pub(crate) use storage::Store;
#[cfg(feature = "controller")]
pub(crate) mod service;
#[cfg(feature = "controller")]
mod tasks;
#[cfg(feature = "desktop")]
pub(crate) mod ui;

#[cfg(feature = "controller")]
pub(crate) use farwing_client_core::features::file_transfer::controller::{
    Inbound, Registration, Transport,
};
// The modules below take these through `super::*`; which of them a build
// has depends on its roles.
#[allow(unused_imports)]
pub(crate) use farwing_client_core::features::file_transfer::{TIMEOUT, lock};
#[allow(unused_imports)]
use std::{sync::Mutex, time::Duration};
