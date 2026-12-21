//! Device status shared by the catalogue and an active viewer.
use super::api::DeviceInfo;
use crate::features::port_mapping::service::Snapshot;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Online,
    Offline,
    Unknown,
    Restricted,
    OtherDevice,
    Connecting,
    Connected,
    Viewing,
    Controlling,
    Forwarding,
    Closing,
    PowerPending,
}

#[derive(Clone, Copy)]
pub struct Activity {
    pub viewing: bool,
    pub controlling: bool,
}

/// `viewer` is absent unless a window is open and is true once it plays.
pub fn resolve(
    device: &DeviceInfo,
    activity: Option<Activity>,
    mapping: Option<&Snapshot>,
    viewer: Option<bool>,
    closing: bool,
    power_pending: bool,
) -> State {
    let forwarding = mapping.is_some_and(|s| s.enabled && s.connected) && activity.is_some();
    if power_pending {
        State::PowerPending
    } else if viewer.is_some() && closing {
        State::Closing
    } else if activity
        .as_ref()
        .is_some_and(|s| s.viewing && s.controlling)
    {
        State::Controlling
    } else if viewer == Some(true) && activity.is_some() {
        State::Viewing
    } else if viewer.is_some() {
        State::Connecting
    } else if activity.as_ref().is_some_and(|s| s.viewing) {
        State::Viewing
    } else if forwarding {
        State::Forwarding
    } else if activity.is_some() {
        State::Connected
    } else if mapping.is_some_and(|s| s.enabled && s.busy) {
        State::Connecting
    } else if device.is_offline() {
        State::Offline
    } else if !device.is_connected() {
        State::Unknown
    } else if device.participant_count() > 0 {
        State::OtherDevice
    } else if device.platform.is_desktop() && (!device.controllable || !device.controlled_support) {
        State::Restricted
    } else {
        State::Online
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_activity_takes_priority_over_the_cached_device_entry() {
        let device = DeviceInfo {
            status: "offline".into(),
            ..Default::default()
        };
        let control = Some(Activity {
            viewing: true,
            controlling: true,
        });
        let port = Some(Activity {
            viewing: false,
            controlling: false,
        });
        let mapping = Snapshot {
            enabled: true,
            connected: true,
            ..Default::default()
        };
        let status = |session, viewer, closing, power| {
            resolve(&device, session, Some(&mapping), viewer, closing, power)
        };
        assert_eq!(status(control, Some(true), true, true), State::PowerPending);
        assert_eq!(status(control, Some(true), true, false), State::Closing);
        assert_eq!(
            status(control, Some(false), false, false),
            State::Controlling
        );
        assert_eq!(status(port, Some(true), false, false), State::Viewing);
        assert_eq!(status(port, Some(false), false, false), State::Connecting);
        assert_eq!(status(port, None, false, false), State::Forwarding);
        assert_eq!(status(None, None, false, false), State::Offline);
    }
}
