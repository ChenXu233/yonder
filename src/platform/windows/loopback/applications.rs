//! Match a saved executable name in the capture session. Electron programs
//! frequently render in a child with the same name as their main process.
use super::Endpoint;
use crate::i18n::t;
use crate::platform::windows::{Handle, desktop_state, process_loopback};
use anyhow::{Result, ensure};
use farwing_client_core::features::host::audio::Application;
use std::collections::{BTreeMap, HashMap, HashSet};
use windows::Win32::{
    Foundation::ERROR_NO_MORE_FILES,
    Media::Audio::{AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2},
    System::{
        Com::CLSCTX_ALL,
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    },
};
use windows::core::Interface;

#[derive(Default)]
struct Processes {
    parents: HashMap<u32, u32>,
    apps: BTreeMap<String, (String, Vec<u32>)>,
}

impl Processes {
    fn read(wanted: Option<&str>) -> Result<Self> {
        let session = desktop_state::session(std::process::id())?;
        let snapshot = Handle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)? });
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut processes = Self::default();
        let mut result = unsafe { Process32FirstW(snapshot.0, &mut entry) };
        while result.is_ok() {
            let pid = entry.th32ProcessID;
            processes.parents.insert(pid, entry.th32ParentProcessID);
            let len = entry
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if pid != 0
                && !name.is_empty()
                && wanted.is_none_or(|app| app.eq_ignore_ascii_case(&name))
                && desktop_state::session(pid).ok() == Some(session)
            {
                processes
                    .apps
                    .entry(name.to_ascii_lowercase())
                    .or_insert_with(|| (name, Vec::new()))
                    .1
                    .push(pid);
            }
            result = unsafe { Process32NextW(snapshot.0, &mut entry) };
        }
        if let Err(error) = result
            && error.code() != ERROR_NO_MORE_FILES.to_hresult()
        {
            return Err(error.into());
        }
        Ok(processes)
    }

    /// A helper with a different executable name can sit between two matches.
    fn roots<'a>(&'a self, ids: &'a [u32]) -> impl Iterator<Item = u32> + 'a {
        ids.iter().copied().filter(|id| {
            let mut current = *id;
            for _ in 0..self.parents.len() {
                let Some(&parent) = self.parents.get(&current) else {
                    break;
                };
                if parent == 0 {
                    break;
                }
                if ids.contains(&parent) {
                    return false;
                }
                current = parent;
            }
            true
        })
    }

    fn target(&self, app: &str) -> Result<Option<u32>> {
        let Some((_, ids)) = self.apps.get(&app.to_ascii_lowercase()) else {
            return Ok(None);
        };
        let mut roots = self.roots(ids);
        let pid = roots.next();
        ensure!(
            pid.is_some() && roots.next().is_none(),
            "{}",
            t().system.audio_app_multiple
        );
        Ok(pid)
    }
}

pub(crate) fn target(app: &str) -> Result<Option<u32>> {
    Processes::read(Some(app))?.target(app)
}

pub(crate) fn list(devices: &[Endpoint]) -> Result<Option<Vec<Application>>> {
    if !process_loopback::supported() {
        return Ok(None);
    }
    let processes = Processes::read(None)?;
    let mut playing = HashSet::new();
    for endpoint in devices {
        // Session state only influences the order in the picker. A disconnected
        // endpoint must not remove an otherwise selectable program.
        unsafe {
            let Ok(manager) = endpoint
                .device
                .Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
            else {
                continue;
            };
            let Ok(sessions) = manager.GetSessionEnumerator() else {
                continue;
            };
            for index in 0..sessions.GetCount().unwrap_or(0) {
                if let Ok(control) = sessions.GetSession(index)
                    && control.GetState().ok() == Some(AudioSessionStateActive)
                    && let Ok(control) = control.cast::<IAudioSessionControl2>()
                    && let Ok(pid) = control.GetProcessId()
                {
                    playing.insert(pid);
                }
            }
        }
    }
    let mut apps: Vec<_> = processes
        .apps
        .values()
        .map(|(name, ids)| Application {
            name: name.clone(),
            playing: ids.iter().any(|id| playing.contains(id)),
            multiple: processes.roots(ids).count() != 1,
        })
        .collect();
    apps.sort_by_key(|app| !app.playing);
    Ok(Some(apps))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follow_the_whole_tree_and_reject_ambiguous_instances() -> Result<()> {
        let mut processes = Processes {
            parents: HashMap::from([(100, 1), (101, 100), (102, 101), (103, 100), (200, 1)]),
            apps: BTreeMap::from([(
                "voice.exe".into(),
                ("Voice.exe".into(), vec![102, 103, 100]),
            )]),
        };
        assert_eq!(processes.target("VOICE.exe")?, Some(100));
        assert_eq!(processes.target("Other.exe")?, None);
        processes.apps.get_mut("voice.exe").unwrap().1.push(200);
        assert!(processes.target("Voice.exe").is_err());
        processes.apps.get_mut("voice.exe").unwrap().1 = vec![200];
        assert_eq!(processes.target("Voice.exe")?, Some(200));
        Ok(())
    }
}
