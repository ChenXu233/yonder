//! Local viewer shortcuts. Schema 1 stores an eight-bit key number and four
//! modifier bits. These are profile values, independent of remote HID usages.
use crate::i18n::t;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub const FILE_NAME: &str = "shortcuts.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    ReleaseMouse,
    Fullscreen,
    Close,
    Performance,
    MiniWindow,
}
impl Action {
    pub const ALL: [Self; 5] = [
        Self::ReleaseMouse,
        Self::Fullscreen,
        Self::Close,
        Self::Performance,
        Self::MiniWindow,
    ];
    pub fn label(self) -> &'static str {
        let t = &t().features;
        match self {
            Self::ReleaseMouse => t.shortcut_release_control,
            Self::Fullscreen => t.shortcut_fullscreen,
            Self::Close => t.shortcut_close,
            Self::Performance => t.shortcut_performance,
            Self::MiniWindow => t.shortcut_mini_window,
        }
    }
    pub fn index(self) -> usize {
        self as usize
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub key: u16,
    pub modifiers: u8,
}

pub fn modifiers(control: bool, shift: bool, alt: bool, system: bool) -> u8 {
    u8::from(control) | (u8::from(shift) << 1) | (u8::from(alt) << 2) | (u8::from(system) << 3)
}

/// Convert an English key name to the local profile's key number.
/// Layout-specific symbols come from the platform instead.
pub fn key_code(name: &str) -> Option<u16> {
    if name.len() == 1 {
        let b = name.as_bytes()[0].to_ascii_uppercase();
        if b.is_ascii_alphanumeric() {
            return Some(u16::from(b));
        }
    }
    if let Some(f) = name.strip_prefix('F').and_then(|n| n.parse::<u16>().ok())
        && (1..=24).contains(&f)
    {
        return Some(111 + f);
    }
    Some(match name {
        "Left" => 37,
        "Up" => 38,
        "Right" => 39,
        "Down" => 40,
        "Escape" => 27,
        "Tab" => 9,
        "Backspace" => 8,
        "Enter" => 13,
        "Space" => 32,
        "Insert" => 45,
        "Delete" => 46,
        "Home" => 36,
        "End" => 35,
        "PageUp" => 33,
        "PageDown" => 34,
        _ => return None,
    })
}

impl Binding {
    /// A frontend supplies its system modifier name and optional layout-specific key label.
    pub fn label(self, system: &str, local: Option<String>) -> String {
        let mut words = Vec::new();
        for (bit, name) in [(1, "Ctrl"), (2, "Shift"), (4, "Alt"), (8, system)] {
            if self.modifiers & bit != 0 {
                words.push(name.to_owned());
            }
        }

        let key = self.key;
        words.push(local.unwrap_or_else(|| match key {
            1 => t().features.plugin_mouse_left.into(),
            2 => t().features.plugin_mouse_right.into(),
            4 => t().features.plugin_mouse_middle.into(),
            5 => t().features.plugin_mouse_side_1.into(),
            6 => t().features.plugin_mouse_side_2.into(),
            65..=90 | 48..=57 => char::from_u32(u32::from(key)).unwrap_or('?').to_string(),
            112..=135 => format!("F{}", key - 111),
            8 => "Backspace".into(),
            9 => "Tab".into(),
            13 => "Enter".into(),
            27 => "Esc".into(),
            32 => "Space".into(),
            37 => "←".into(),
            38 => "↑".into(),
            39 => "→".into(),
            40 => "↓".into(),
            _ => format!("Key {}", key),
        }));
        words.join(" + ")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    schema: u8,
    pub bindings: [Option<Binding>; 5],
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: 1,
            bindings: [90, 70, 81, 83, 77].map(|key| Some(Binding { key, modifiers: 7 })),
        }
    }
}
impl Settings {
    fn validate(&self, check_platform: fn(Binding) -> Result<()>) -> Result<()> {
        ensure!(self.schema == 1, t().features.shortcut_format_unsupported);
        for (index, binding) in self.bindings.iter().enumerate() {
            if let Some(b) = binding {
                ensure!(
                    (8..=254).contains(&b.key)
                        && !matches!(b.key, 16..=18 | 91..=92 | 160..=165 | 229 | 231)
                        && b.modifiers <= 15,
                    t().features.shortcut_key_unsupported
                );
                ensure!(
                    !(b.key == 27 && b.modifiers == 0),
                    t().features.shortcut_esc_needs_modifier
                );
                check_platform(*b)?;
                if let Some(other) = self.bindings[..index].iter().position(|v| v == binding) {
                    bail!((t().features.shortcut_duplicate)(
                        Action::ALL[other].label(),
                        Action::ALL[index].label(),
                    ));
                }
            }
        }
        Ok(())
    }
    /// 12 bits a binding: the key (below 255) and four modifier bits.
    fn packed(&self) -> u64 {
        self.bindings.iter().enumerate().fold(0, |value, (i, b)| {
            value | (b.map_or(0, |b| u64::from(b.key) | (u64::from(b.modifiers) << 8)) << (i * 12))
        })
    }
    fn unpack(packed: u64) -> Self {
        Self {
            schema: 1,
            bindings: std::array::from_fn(|i| {
                let word = ((packed >> (i * 12)) & 0xFFF) as u16;
                (word != 0).then_some(Binding {
                    key: word & 255,
                    modifiers: (word >> 8) as u8,
                })
            }),
        }
    }
}
struct Cache {
    revision: u64,
    checked: Option<Instant>,
    bytes: Option<Vec<u8>>,
    error: Option<String>,
}
/// One per profile. Input dispatch only reads the atomic bindings, never the file.
pub struct Runtime {
    active: AtomicU64,
    check_platform: fn(Binding) -> Result<()>,
    cache: Mutex<Cache>,
}

/// The last valid settings plus the saved bytes (even when invalid) for editing.
pub struct Snapshot {
    pub settings: Settings,
    pub bytes: Option<Vec<u8>>,
    pub error: Option<String>,
}

impl Runtime {
    pub fn new(check_platform: fn(Binding) -> Result<()>) -> Self {
        Self {
            active: AtomicU64::new(Settings::default().packed()),
            check_platform,
            cache: Mutex::new(Cache {
                revision: 0,
                checked: None,
                bytes: None,
                error: None,
            }),
        }
    }

    pub fn revision(&self) -> u64 {
        self.active.load(Ordering::Acquire)
    }

    pub fn match_key(&self, key: u16, modifiers: u8) -> Option<Action> {
        let settings = Settings::unpack(self.revision());
        Action::ALL
            .into_iter()
            .find(|a| settings.bindings[a.index()] == Some(Binding { key, modifiers }))
    }

    pub fn binding(&self, action: Action) -> Option<Binding> {
        Settings::unpack(self.revision()).bindings[action.index()]
    }

    pub fn validate(&self, settings: &Settings) -> Result<()> {
        settings.validate(self.check_platform)
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn snapshot(&self) -> Snapshot {
        let cache = self.cache();
        Snapshot {
            settings: Settings::unpack(self.revision()),
            bytes: cache.bytes.clone(),
            error: cache.error.clone(),
        }
    }

    pub fn changed_since(&self, baseline: Option<&[u8]>) -> bool {
        baseline != self.cache().bytes.as_deref()
    }

    /// Called by the platform watcher, outside the render and input threads.
    pub fn refresh(&self, path: impl FnOnce() -> Result<PathBuf>) {
        let revision = {
            let mut cache = self.cache();
            if cache
                .checked
                .is_some_and(|at| at.elapsed() < Duration::from_millis(500))
            {
                return;
            }
            cache.checked = Some(Instant::now());
            cache.revision
        };
        let result = path().and_then(|p| read(&p));
        self.apply_refresh(revision, result);
    }

    fn apply_refresh(&self, revision: u64, result: Result<Option<Vec<u8>>>) {
        let mut cache = self.cache();
        // An intervening edit took effect while the file was being read.
        if cache.revision != revision {
            return;
        }
        cache.revision = cache.revision.wrapping_add(1);
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(error) => {
                cache.error = Some(error.to_string());
                return;
            }
        };
        if bytes == cache.bytes && cache.error.is_none() {
            return;
        }
        cache.bytes = bytes;
        let parsed = cache
            .bytes
            .as_deref()
            .map_or_else(
                || Ok(Settings::default()),
                |b| {
                    serde_json::from_slice::<Settings>(b)
                        .context(t().features.shortcut_settings_invalid)
                },
            )
            .and_then(|settings| {
                self.validate(&settings)?;
                Ok(settings)
            });
        match parsed {
            Ok(settings) => {
                self.active.store(settings.packed(), Ordering::Release);
                cache.error = None;
            }
            Err(error) => cache.error = Some(error.to_string()),
        }
    }

    /// The application's cross-process guard spans the comparison, the atomic
    /// file replacement and publication of the new bindings to the input loop.
    pub fn save<G>(
        &self,
        expected: Option<&[u8]>,
        settings: &Settings,
        lock_file: impl FnOnce() -> Result<(PathBuf, G)>,
    ) -> Result<()> {
        self.validate(settings)?;
        let (path, _guard) = lock_file()?;
        ensure!(
            read(&path)?.as_deref() == expected,
            t().features.shortcut_changed_elsewhere
        );
        let bytes = serde_json::to_vec_pretty(settings)?;
        crate::storage::write_bytes(&path, &bytes)?;
        let mut cache = self.cache();
        cache.revision = cache.revision.wrapping_add(1);
        self.active.store(settings.packed(), Ordering::Release);
        cache.bytes = Some(bytes);
        cache.error = None;
        cache.checked = Some(Instant::now());
        Ok(())
    }
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut bytes = Vec::new();
    file.take(8193).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 8192,
        t().features.shortcut_settings_too_large
    );
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duplicate_names_both_conflicting_actions() {
        let mut settings = Settings::default();
        settings.bindings[Action::Performance.index()] =
            settings.bindings[Action::MiniWindow.index()];
        let error = settings.validate(|_| Ok(())).unwrap_err().to_string();
        assert!(error.contains(Action::Performance.label()));
        assert!(error.contains(Action::MiniWindow.label()));
    }

    #[test]
    fn defaults_match_only_the_exact_chord() {
        let runtime = Runtime::new(|_| Ok(()));
        let ctrl_shift_alt = modifiers(true, true, true, false);
        for (name, action) in [
            ("z", Action::ReleaseMouse),
            ("F", Action::Fullscreen),
            ("Q", Action::Close),
            ("S", Action::Performance),
            ("M", Action::MiniWindow),
        ] {
            let key = key_code(name).unwrap();
            assert_eq!(runtime.match_key(key, ctrl_shift_alt), Some(action));
            assert_eq!(
                runtime.match_key(key, modifiers(true, false, true, false)),
                None
            );
            assert_eq!(
                runtime.match_key(key, modifiers(true, true, true, true)),
                None
            );
        }
        assert_eq!(key_code("Left"), Some(37));
        assert_eq!(key_code("F24"), Some(135));
        assert_eq!(key_code("F25"), None);
        assert_eq!(key_code("ControlLeft"), None);
        let binding = Binding {
            key: 135,
            modifiers: modifiers(true, false, true, true),
        };
        assert_eq!(binding.label("Super", None), "Ctrl + Alt + Super + F24");
        assert_eq!(
            binding.label("Win", Some("Numpad 9".into())),
            "Ctrl + Alt + Win + Numpad 9"
        );
    }

    #[test]
    fn profile_and_platform_checks_run_before_publishing() {
        let runtime = Runtime::new(|binding| {
            ensure!(binding.key != 133, "reserved here");
            Ok(())
        });
        let mut settings = Settings::default();
        for (key, modifiers) in [
            (7, 0),
            (255, 0),
            (16, 1),
            (91, 0),
            (160, 0),
            (229, 0),
            (231, 0),
            (65, 16),
            (27, 0),
            (133, 0),
        ] {
            settings.bindings[1] = Some(Binding { key, modifiers });
            assert!(runtime.validate(&settings).is_err());
        }
        settings.bindings[1] = settings.bindings[0];
        let error = runtime.validate(&settings).unwrap_err();
        assert!(error.to_string().contains(Action::ReleaseMouse.label()));
        settings.bindings[1] = Some(Binding {
            key: 27,
            modifiers: 1,
        });
        runtime.validate(&settings).unwrap();
        settings.schema = 2;
        assert!(runtime.validate(&settings).is_err());
    }

    #[test]
    fn schema_one_round_trips_and_stale_reads_never_replace_an_edit() -> Result<()> {
        let path =
            std::env::temp_dir().join(format!("farwing-shortcuts-{}.json", uuid::Uuid::new_v4()));
        let previous = br#"{"schema":1,"bindings":[null,{"key":122,"modifiers":0},null,null,{"key":254,"modifiers":15}]}"#;
        std::fs::write(&path, previous)?;
        let runtime = Runtime::new(|_| Ok(()));
        runtime.refresh(|| Ok(path.clone()));
        assert_eq!(runtime.match_key(122, 0), Some(Action::Fullscreen));
        assert_eq!(runtime.match_key(254, 15), Some(Action::MiniWindow));
        assert!(runtime.binding(Action::Close).is_none());

        let mut snapshot = runtime.snapshot();
        let read_revision = runtime.cache().revision;
        snapshot.settings.bindings[1] = None;
        runtime.save(snapshot.bytes.as_deref(), &snapshot.settings, || {
            Ok((path.clone(), ()))
        })?;
        runtime.apply_refresh(read_revision, Ok(Some(previous.to_vec())));
        assert!(runtime.binding(Action::Fullscreen).is_none());
        assert!(runtime.changed_since(snapshot.bytes.as_deref()));
        assert!(
            runtime
                .save(snapshot.bytes.as_deref(), &Settings::default(), || Ok((
                    path.clone(),
                    ()
                )))
                .is_err()
        );
        let loaded = Runtime::new(|_| Ok(()));
        loaded.refresh(|| Ok(path.clone()));
        assert_eq!(loaded.snapshot().settings, snapshot.settings);
        assert_eq!(loaded.revision(), runtime.revision());
        std::fs::remove_file(path)?;
        Ok(())
    }

    #[test]
    fn malformed_refresh_preserves_the_last_valid_settings() {
        let runtime = Runtime::new(|_| Ok(()));
        let mut settings = Settings::default();
        settings.bindings[Action::Fullscreen.index()] = None;
        runtime.apply_refresh(0, Ok(Some(serde_json::to_vec(&settings).unwrap())));
        runtime.apply_refresh(
            1,
            Ok(Some(
                br#"{"schema":1,"bindings":[null,null,null,null,null],"extra":true}"#.to_vec(),
            )),
        );
        let stale = runtime.snapshot();
        assert!(stale.error.is_some());
        assert_eq!(stale.settings, settings);
        runtime.apply_refresh(2, Ok(None));
        assert!(runtime.snapshot().error.is_none());
        assert_eq!(runtime.snapshot().settings, Settings::default());
    }
}
