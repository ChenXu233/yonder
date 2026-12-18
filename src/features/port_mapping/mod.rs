//! Port forwarding v2 (`docs/protocol/v2-design.md` §9): TCP streams on the
//! tunnel channel with per-stream credit, UDP datagrams on the unreliable
//! dgram channel. Rules (local listener → target) exist only on the
//! controller; the host resolves and connects to whatever target an
//! authorized controller asks for.
//!
//! The transport is shared (`farwing_client_core`); the rule service, the
//! host end and the interface are this application's.
#[cfg(feature = "host")]
pub(crate) mod host;
#[cfg(feature = "controller")]
pub(crate) mod service;
#[cfg(feature = "controller")]
pub(crate) use farwing_client_core::features::port_mapping::store;
#[cfg(feature = "desktop")]
pub(crate) mod ui;

// The modules above take the transport, and the names it was written with,
// through `super::*`; which of them a build uses depends on its roles.
#[allow(unused_imports)]
pub(crate) use farwing_client_core::features::port_mapping::transport::*;
#[allow(unused_imports)]
use crate::i18n::t;
#[allow(unused_imports)]
use crate::transport::transfer::{Credit, INITIAL_WINDOW, Window};
#[allow(unused_imports)]
use anyhow::{Context, Result, ensure};
#[allow(unused_imports)]
use bytes::Bytes;
#[allow(unused_imports)]
use farwing_net::channel::{Channel, WeakChannel};
#[allow(unused_imports)]
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};
#[allow(unused_imports)]
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{Notify, mpsc},
    task::JoinSet,
};
#[allow(unused_imports)]
use tokio_util::sync::CancellationToken;
#[allow(unused_imports)]
use wire::Body;
