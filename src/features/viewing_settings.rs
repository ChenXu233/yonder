//! Per-account, per-publisher viewing choices are shared
//! (`farwing_client_core`); they are kept in this profile's data directory.
pub(crate) use farwing_client_core::features::viewing_settings::store::{
    PreferenceWriter, ViewingSettingsStore,
};
pub(crate) use farwing_client_core::features::viewing_settings::{PerformancePanelMode, WeakNetwork};
