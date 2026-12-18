//! The current profile's direct connection records. With the background
//! service installed, access to the host's records still goes through the
//! resident pipe (`super::managed`).
use crate::account::api::DeviceList;
use crate::transport::NETWORK;
#[cfg(feature = "host")]
use anyhow::Result;
#[cfg(feature = "host")]
pub(crate) use farwing_client_core::transport::direct::store::{
    FriendDevice, TrustedDevice, device_id_of, with_view,
};
#[cfg(any(feature = "controller", feature = "host"))]
pub(crate) use farwing_client_core::transport::direct::store::{KnownHost, OwnDevice};

#[cfg(feature = "host")]
mod hosting;
#[cfg(feature = "host")]
pub(crate) use hosting::*;

#[cfg(feature = "host")]
pub(crate) fn known_hosts() -> Vec<KnownHost> {
    NETWORK.records.known_hosts()
}

#[cfg(feature = "controller")]
pub(crate) fn known_host(device_id: &str) -> Option<KnownHost> {
    NETWORK.records.known_host(device_id)
}

#[cfg(feature = "host")]
pub(crate) fn remember_host(host: KnownHost) {
    NETWORK.records.save_known_host(host)
}

#[cfg(feature = "host")]
pub(crate) fn forget_host(device_id: &str) -> Result<bool> {
    NETWORK.records.forget_host(device_id)
}

pub(crate) fn save_device_list(user_id: &str, list: &DeviceList) {
    NETWORK.records.save_device_list(user_id, list)
}

#[cfg(feature = "desktop")]
pub(crate) fn device_list(user_id: &str) -> Option<DeviceList> {
    NETWORK.records.device_list(user_id)
}

#[cfg(feature = "controller")]
pub(crate) fn own_devices(user_id: &str) -> Vec<OwnDevice> {
    NETWORK.records.own_devices(user_id)
}

#[cfg(feature = "host")]
pub(crate) fn own_device(user_id: &str, public_key: &str) -> Option<OwnDevice> {
    NETWORK.records.own_device(user_id, public_key)
}

#[cfg(feature = "controller")]
pub(crate) fn own_devices_account() -> Option<String> {
    NETWORK.records.own_devices_account()
}

pub(crate) fn clear_own_devices() {
    NETWORK.records.clear_own_devices()
}
