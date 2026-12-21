//! Start one Windows pipeline for each shared encoder group.
use farwing_client_core::media::publish::encode_group::Registry;
pub(crate) use farwing_client_core::media::publish::encode_group::{
    End, Forwarded, Group, Joining, Key, MAX_ENCODERS, Membership, Vote,
};
use std::sync::{Arc, LazyLock};

pub(crate) static REGISTRY: LazyLock<Arc<Registry>> =
    LazyLock::new(|| Arc::new(Registry::new(super::pipeline::spawn)));
