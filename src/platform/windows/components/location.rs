use anyhow::Result;
use std::path::PathBuf;
use windows::{
    Win32::{System::Com::CoTaskMemFree, UI::Shell::*},
    core::GUID,
};

/// Shared `owner.txt` marker checked by both the installed client and the launcher.
pub(crate) use farwing_bootstrap::DEPLOYMENT_OWNER as RECEIPT;

pub(super) fn folder(id: &GUID) -> Result<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let text = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        Ok(PathBuf::from(text?))
    }
}

/// `%ProgramFiles%\Yonder`. There is no other installation layout.
pub(crate) fn directory() -> Result<PathBuf> {
    Ok(folder(&FOLDERID_ProgramFiles)?.join(crate::product::PRODUCT_NAME))
}
pub(crate) fn image() -> Result<PathBuf> {
    Ok(directory()?.join(crate::product::EXECUTABLE_NAME))
}
