//! Single source of Yonder product identity and the per-process profile.
//!
//! A *profile* isolates per-user identity: data directories, credential
//! service names, kernel object names, pipes and the window markers used for
//! single-instance activation. Independent client instances with different
//! profiles can therefore run concurrently on one machine (mainly for
//! development). The `default` profile keeps the plain product names; every
//! other profile adds its name as an extra segment.
//!
//! Machine-wide components (Windows service, drivers, component installation)
//! belong to the default profile; their names are only meaningful there.
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use std::sync::OnceLock;
use windows::core::PCWSTR;

pub use crate::desktop::product::*;

pub(crate) const PLATFORM: farwing_protocol::Platform = farwing_protocol::Platform::Windows;
/// Whether this build can host, independently of the owner's access settings.
pub(crate) const SUPPORTS_HOST: bool = cfg!(feature = "host");
/// File name of the application image (`%ProgramFiles%\Yonder\Yonder.exe`).
pub const EXECUTABLE_NAME: &str = "Yonder.exe";
/// Machine-wide Windows service (default profile only). Literal copies exist
/// where `w!` needs a string literal; keep them in sync.
pub const SERVICE_NAME: &str = "YonderHostService";
pub const SERVICE_DISPLAY_NAME: &str = "Yonder Host Service";
/// Stable, distribution-specific CLSID of the Windows toast activator.
pub(crate) const TOAST_ACTIVATOR: windows::core::GUID =
    windows::core::GUID::from_u128(0x6cc732da_bdd2_4157_96ef_ee2f586454fb);

/// URI scheme for toast activation: `yonder-notification` for the default
/// profile and `yonder-<profile>-notification` otherwise.
pub fn notification_scheme() -> String {
    if is_default_profile() {
        format!("{PRODUCT_PREFIX}-notification")
    } else {
        format!("{PRODUCT_PREFIX}-{}-notification", profile())
    }
}

/// Application User Model ID of the toast sender: `Yonder.RemoteAccess` or
/// `Yonder.RemoteAccess.<profile>`.
pub fn aumid() -> String {
    if is_default_profile() {
        format!("{PRODUCT_NAME}.RemoteAccess")
    } else {
        format!("{PRODUCT_NAME}.RemoteAccess.{}", profile())
    }
}

/// Start-menu shortcut carrying the profile's [`aumid`]: `Yonder.lnk` or
/// `Yonder (<profile>).lnk`. One shortcut holds one AUMID, so profiles need
/// distinct files.
pub fn shortcut_file_name() -> String {
    format!("{}.lnk", display_name())
}

/// `%LOCALAPPDATA%`, validated as an absolute directory.
pub fn local_app_data() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Ok(path);
    }
    known_folder(&windows::Win32::UI::Shell::FOLDERID_LocalAppData)
        .context(crate::i18n::t().system.local_app_data_unknown)
}

/// Device registration replaces the capabilities of an existing key. A
/// controller-only login must never re-register the host's installation key.
pub(crate) fn profile_scope() -> Option<String> {
    if !SUPPORTS_HOST {
        // A dot cannot occur in a user-selected profile name.
        Some(format!("controller.{}", profile()))
    } else if is_default_profile() {
        None
    } else {
        Some(profile().to_owned())
    }
}

/// Machine scope `%ProgramData%\Yonder`. Owned by the machine-wide service,
/// so it is only meaningful for the default profile.
pub fn program_data_dir() -> Result<PathBuf> {
    Ok(
        known_folder(&windows::Win32::UI::Shell::FOLDERID_ProgramData)
            .context(crate::i18n::t().system.program_data_unknown)?
            .join(PRODUCT_NAME),
    )
}

fn known_folder(id: &windows::core::GUID) -> Result<PathBuf> {
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath},
    };
    let raw = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)? };
    let text = unsafe { raw.to_string() };
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    let path = PathBuf::from(text?);
    ensure!(
        path.is_absolute(),
        "{}",
        (crate::i18n::t().system.system_folder_invalid)(&path.display().to_string())
    );
    Ok(path)
}

/// Kernel objects use the same identity scope as the profile directory.
pub fn object_name(suffix: &str) -> String {
    match profile_scope() {
        Some(scope) => format!("{PRODUCT_NAME}.{scope}.{suffix}"),
        None => machine_object_name(suffix),
    }
}

/// Profile-independent object name `Yonder.<suffix>`, for machine-wide
/// components and for names whose cross-profile sharing is harmless
/// (process-local window classes, clipboard formats).
pub fn machine_object_name(suffix: &str) -> String {
    format!("{PRODUCT_NAME}.{suffix}")
}

/// `Local\` + [`object_name`]: session-local, profile-specific kernel object.
pub fn local_object(suffix: &str) -> String {
    format!("Local\\{}", object_name(suffix))
}

/// `Global\` + [`object_name`]: machine-visible, profile-specific kernel object.
pub fn global_object(suffix: &str) -> String {
    format!("Global\\{}", object_name(suffix))
}

/// `Global\Yonder.<suffix>` regardless of profile, for locks that guard
/// machine-wide state such as component installation.
pub fn machine_global_object(suffix: &str) -> String {
    format!("Global\\{}", machine_object_name(suffix))
}

/// Named pipe path `\\.\pipe\Yonder.<suffix>` / `\\.\pipe\Yonder.<profile>.<suffix>`.
pub fn pipe_name(suffix: &str) -> String {
    format!(r"\\.\pipe\{}", object_name(suffix))
}

/// Window class name. Classes are process-local, so they stay profile-independent.
pub fn window_class(suffix: &str) -> String {
    machine_object_name(suffix)
}

/// Window property or registered window message used to find or address
/// another instance. Always profile-specific so profiles never activate,
/// close or update each other.
pub fn instance_atom(suffix: &str) -> String {
    object_name(suffix)
}

#[cfg(windows)]
pub(crate) static PRODUCT_NAME_WIDE: WideName = WideName::new(|| PRODUCT_NAME.to_owned());
#[cfg(windows)]
pub(crate) static SERVICE_NAME_WIDE: WideName = WideName::new(|| SERVICE_NAME.to_owned());

/// A null-terminated UTF-16 name built once on first use and kept for the
/// process lifetime, for Win32 APIs and structures that take `PCWSTR`.
///
/// ```ignore
/// static CLASS: WideName = WideName::new(|| product::local_object("Example.v1"));
/// unsafe { CreateMutexW(None, false, CLASS.pcwstr()) };
/// ```
pub struct WideName {
    make: fn() -> String,
    cell: OnceLock<Vec<u16>>,
}
impl WideName {
    pub const fn new(make: fn() -> String) -> Self {
        Self {
            make,
            cell: OnceLock::new(),
        }
    }
    /// Includes the terminating null.
    pub fn wide(&self) -> &[u16] {
        self.cell
            .get_or_init(|| (self.make)().encode_utf16().chain(Some(0)).collect())
    }
    pub fn pcwstr(&self) -> PCWSTR {
        PCWSTR(self.wide().as_ptr())
    }
}

/// Null-terminated UTF-16 copy of `text` for a single Win32 call.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distribution_identity() {
        farwing_net::set_product_name(PRODUCT_NAME);
        assert_eq!(farwing_net::product_name(), PRODUCT_NAME);
        assert_eq!(PRODUCT_NAME, "Yonder");
        assert_eq!(BRAND_NAME, "Yonder · 彼方");
        assert_eq!(TAGLINE, "心向彼方，振翅翱翔");
        assert_eq!(CLIENT_NAME, "Yonder Client");
        assert_eq!(PRODUCT_PREFIX, "yonder");
        assert_eq!(EXECUTABLE_NAME, "Yonder.exe");
        assert_eq!(crate::VIEWER_TITLE_PREFIX, "Yonder — ");
        assert_eq!(SERVICE_NAME, "YonderHostService");
        assert_eq!(SERVICE_DISPLAY_NAME, "Yonder Host Service");
        assert_eq!(machine_global_object("Setup"), r"Global\Yonder.Setup");
        #[cfg(windows)]
        {
            assert_eq!(farwing_bootstrap::PRODUCT, PRODUCT_NAME);
            assert_eq!(farwing_bootstrap::IMAGE, EXECUTABLE_NAME);
            assert_eq!(
                farwing_bootstrap::DEPLOYMENT_OWNER,
                "Yonder deployment v1\n"
            );
        }
    }

    #[test]
    fn user_identity_is_scoped_to_the_distribution_and_profile() {
        let mut expected = local_app_data().unwrap().join("Yonder");
        let mut object = String::from("Yonder");
        let mut keyring = String::from("yonder");
        let mut scheme = String::from("yonder");
        let mut sender = String::from("Yonder.RemoteAccess");
        let scope = if !cfg!(feature = "host") {
            Some(format!("controller.{}", profile()))
        } else {
            (!is_default_profile()).then(|| profile().to_owned())
        };
        if let Some(scope) = scope {
            expected = expected.join("profiles").join(&scope);
            object.push_str(&format!(".{scope}"));
            keyring.push_str(&format!(".{scope}"));
        }
        if !is_default_profile() {
            scheme.push_str(&format!("-{}", profile()));
            sender.push_str(&format!(".{}", profile()));
        }
        assert_eq!(local_data_dir().unwrap(), expected);
        assert_eq!(pipe_name("Test"), format!(r"\\.\pipe\{object}.Test"));
        assert_eq!(keyring_service("session"), format!("{keyring}.session"));
        assert_eq!(notification_scheme(), format!("{scheme}-notification"));
        assert_eq!(aumid(), sender);
    }

    #[test]
    fn controller_identity_is_separate_from_host_profiles() {
        let standalone = !cfg!(feature = "host");
        let scope = format!("controller.{}", profile());
        assert!(!valid_profile(&scope));
        assert_eq!(local_data_dir().unwrap().ends_with(&scope), standalone);
        assert_eq!(
            keyring_service("session") == format!("yonder.{scope}.session"),
            standalone
        );
        assert_eq!(
            object_name("Presence") == format!("Yonder.{scope}.Presence"),
            standalone
        );
    }
}
