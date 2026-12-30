//! In-session FILE v2 client over the bound viewing `Transport`, task manager and local FS.

use anyhow::{Context, Result, bail, ensure};
use farwing_client_core::features::file_transfer::controller::{Inbound, Registration, Transport};
use farwing_client_core::features::file_transfer::model::{
    FileEntry, FileInfo, PartialFile, entry,
};
use farwing_client_core::features::file_transfer::plan::{self, Conflict, Existing, Holding};
use farwing_client_core::features::file_transfer::state::{Direction, Record, TaskState};
use farwing_client_core::features::file_transfer::storage::{Change, LocalFiles, resume_child};
use farwing_client_core::features::file_transfer::wire::{self, Body, code, conflict};
use farwing_client_core::transport::transfer::{CHUNK, Chunk, kind};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

const ROOTS: &str = ":/";
const MAX_CONCURRENT_TASKS: usize = 3;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn backslash() -> char {
    char::from(92)
}

/// Parent of a remote path; empty string means the roots (drives/locations) list.
pub fn remote_parent(path: &str) -> String {
    if path.is_empty() || path == ROOTS {
        return String::new();
    }
    let bs = backslash();
    let trimmed = path.trim_end_matches(['/', bs]);
    if trimmed.is_empty() || trimmed.ends_with(':') {
        return String::new();
    }
    match trimmed.rfind(['/', bs]) {
        Some(0) => "/".to_owned(),
        Some(i) if trimmed[..i].ends_with(':') => trimmed[..=i].to_owned(),
        Some(i) => trimmed[..i].to_owned(),
        None => String::new(),
    }
}

/// A single path component safe as a file or folder name.
pub fn is_safe_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains(backslash())
        && !name.contains(char::from(0))
}

fn same_component(a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> bool {
    if cfg!(windows) {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}

/// Component-wise containment of `path` under `root` (case-insensitive on Windows).
pub fn is_path_under(path: &Path, root: &Path) -> bool {
    let mut p = path.components();
    let mut r = root.components();
    loop {
        match r.next() {
            None => return true,
            Some(rc) => match p.next() {
                Some(pc) if same_component(&pc.as_os_str(), &rc.as_os_str()) => continue,
                _ => return false,
            },
        }
    }
}

#[cfg(windows)]
fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy().into_owned();
    let bs = backslash();
    let unc_prefix = format!("{bs}{bs}?{bs}UNC{bs}");
    let plain_prefix = format!("{bs}{bs}?{bs}");
    if let Some(rest) = s.strip_prefix(&unc_prefix) {
        return PathBuf::from(format!("{bs}{bs}{rest}"));
    }
    if let Some(rest) = s.strip_prefix(&plain_prefix) {
        return PathBuf::from(rest);
    }
    p
}

#[cfg(not(windows))]
fn strip_verbatim(p: PathBuf) -> PathBuf {
    p
}

fn canonical_clean(p: &Path) -> Result<PathBuf> {
    Ok(strip_verbatim(std::fs::canonicalize(p)?))
}

/// Whether an existing local path may be accessed under the containment policy.
pub fn is_local_path_allowed(path: &Path, local_root: &Path, allow_all_storage: bool) -> bool {
    if local_root.as_os_str().is_empty() || !local_root.is_absolute() {
        return false;
    }
    let Ok(canon_root) = canonical_clean(local_root) else {
        return false;
    };
    if canon_root.as_os_str().is_empty() {
        return false;
    }
    let target = if path.as_os_str().is_empty() {
        canon_root.clone()
    } else if path.is_absolute() {
        path.to_path_buf()
    } else {
        canon_root.join(path)
    };
    let Ok(canon_target) = canonical_clean(&target) else {
        return false;
    };
    allow_all_storage || is_path_under(&canon_target, &canon_root)
}

/// Resolve a local directory under containment policy; must exist and be a directory.
pub fn resolve_local_dir(
    path: &Path,
    local_root: &Path,
    allow_all_storage: bool,
) -> Result<PathBuf> {
    if local_root.as_os_str().is_empty() || !local_root.is_absolute() {
        bail!(crate::i18n::files::t(crate::i18n::lang()).err_local_root_unset);
    }
    let canon_root = canonical_clean(local_root)
        .context(crate::i18n::files::t(crate::i18n::lang()).err_local_root_unavailable)?;
    let target = if path.as_os_str().is_empty() {
        canon_root.clone()
    } else if path.is_absolute() {
        path.to_path_buf()
    } else {
        canon_root.join(path)
    };
    ensure!(
        not_link(&target)?.is_dir(),
        crate::i18n::files::t(crate::i18n::lang()).err_not_directory
    );
    let canon_target = canonical_clean(&target)
        .context(crate::i18n::files::t(crate::i18n::lang()).err_resolve_dir)?;
    ensure!(
        allow_all_storage || is_path_under(&canon_target, &canon_root),
        crate::i18n::files::t(crate::i18n::lang()).err_outside_browse_scope
    );
    Ok(canon_target)
}

fn join_remote(parent: &str, name: &str) -> String {
    let bs = backslash();
    let sep = if parent.contains(bs) || parent.as_bytes().get(1) == Some(&b':') {
        bs
    } else {
        '/'
    };
    format!("{}{}{}", parent.trim_end_matches(['/', bs]), sep, name)
}

fn extension_of(name: &str) -> String {
    Path::new(name)
        .extension()
        .filter(|v| !v.is_empty())
        .map(|v| format!(".{}", v.to_string_lossy()))
        .unwrap_or_default()
}

fn modified_ns(m: &std::fs::Metadata) -> u64 {
    m.modified()
        .ok()
        .and_then(|v| v.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

fn is_link_meta(m: &std::fs::Metadata) -> bool {
    if m.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        return m.file_attributes() & 0x400 != 0;
    }
    #[cfg(not(windows))]
    false
}

fn is_hidden_entry(name: &std::ffi::OsStr, m: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        if m.file_attributes() & 0x2 != 0 {
            return true;
        }
    }
    let _ = m;
    name.to_string_lossy().starts_with('.')
}

fn not_link(p: &Path) -> Result<std::fs::Metadata> {
    let m = std::fs::symlink_metadata(p)?;
    ensure!(
        !is_link_meta(&m),
        "{}",
        crate::i18n::files::fmt_link_or_reparse_denied(crate::i18n::lang(), p.display())
    );
    Ok(m)
}

fn canonical_dir(p: &Path) -> Result<PathBuf> {
    ensure!(
        p.is_absolute(),
        crate::i18n::files::t(crate::i18n::lang()).dir_not_absolute
    );
    ensure!(
        not_link(p)?.is_dir(),
        crate::i18n::files::t(crate::i18n::lang()).err_path_not_dir
    );
    canonical_clean(p)
}

/// Cross-platform relative manifest path validator.
fn safe_relative(name: &str) -> Result<PathBuf> {
    ensure!(
        !name.is_empty() && name.len() < 65_536,
        crate::i18n::files::t(crate::i18n::lang()).err_path_empty_or_too_long
    );
    let mut result = PathBuf::new();
    for part in name.split('/') {
        ensure!(
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part
                    .chars()
                    .any(|c| (c as u32) < 32 || c == char::from(127) || c == backslash()),
            crate::i18n::files::fmt_path_invalid_name(crate::i18n::lang(), part)
        );
        #[cfg(windows)]
        {
            ensure!(
                !part.contains(':') && !part.ends_with('.') && !part.ends_with(' '),
                crate::i18n::files::fmt_windows_reserved_name(crate::i18n::lang(), part)
            );
        }
        result.push(part);
    }
    Ok(result)
}

fn validate_manifest_local(files: &[FileInfo]) -> Result<u64> {
    plan::validate_manifest(files)
}

fn list_local_dir(dir: &Path) -> Result<Vec<FileEntry>> {
    let root = canonical_dir(dir)?;
    let mut entries = Vec::new();
    for e in std::fs::read_dir(&root)? {
        let e = e?;
        let p = e.path();
        let m = std::fs::symlink_metadata(&p)?;
        let link = is_link_meta(&m);
        let is_dir = m.is_dir() || (link && p.is_dir());
        let entry_type = match (is_dir, link) {
            (true, true) => entry::DIRECTORY_LINK,
            (true, false) => entry::DIRECTORY,
            (false, true) => entry::FILE_LINK,
            (false, false) => entry::FILE,
        };
        let name = e.file_name().to_string_lossy().into_owned();
        if !crate::saf_plan::is_local_listing_entry(&name) {
            continue;
        }
        let hidden = is_hidden_entry(&e.file_name(), &m);
        let icon_type = if is_dir {
            String::new()
        } else {
            extension_of(&name)
        };
        entries.push(FileEntry {
            entry_type,
            name,
            size: m.len(),
            modified_ns: modified_ns(&m),
            full_path: p.to_string_lossy().into_owned(),
            icon_type,
            hidden,
        });
        ensure!(
            entries.len() <= plan::MAX_FILES,
            crate::i18n::files::t(crate::i18n::lang()).err_too_many_entries
        );
    }
    entries.sort_by(|a, b| {
        (a.entry_type >= entry::FILE, a.name.to_lowercase())
            .cmp(&(b.entry_type >= entry::FILE, b.name.to_lowercase()))
    });
    Ok(entries)
}

fn change_local(path: &str, action: Change, stop: &CancellationToken) -> Result<()> {
    let p = Path::new(path);
    ensure!(
        p.is_absolute(),
        crate::i18n::files::t(crate::i18n::lang()).err_not_absolute
    );
    match action {
        Change::Create(name) => {
            ensure!(
                is_safe_name(&name),
                crate::i18n::files::t(crate::i18n::lang()).err_invalid_name
            );
            let parent = canonical_dir(p)?;
            let target = parent.join(&name);
            std::fs::create_dir(&target)?;
        }
        Change::Rename(name) => {
            ensure!(
                is_safe_name(&name),
                crate::i18n::files::t(crate::i18n::lang()).err_invalid_name
            );
            let parent = canonical_dir(
                p.parent()
                    .context(crate::i18n::files::t(crate::i18n::lang()).err_no_parent_dir)?,
            )?;
            not_link(p)?;
            let target = parent.join(&name);
            ensure!(
                !target.exists(),
                crate::i18n::files::t(crate::i18n::lang()).same_name_exists
            );
            std::fs::rename(p, target)?;
        }
        Change::Delete { recursive } => {
            let m = not_link(p)?;
            if m.is_dir() {
                ensure!(
                    recursive,
                    crate::i18n::files::t(crate::i18n::lang()).err_recursive_delete_required
                );
                ensure!(
                    !stop.is_cancelled(),
                    crate::i18n::files::t(crate::i18n::lang()).err_operation_cancelled
                );
                std::fs::remove_dir_all(p)?;
            } else {
                std::fs::remove_file(p)?;
            }
        }
    }
    Ok(())
}

fn temp_path(root: &Path, relative: &Path, key: &str) -> PathBuf {
    let mut p = root.join(relative);
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    p.set_file_name(format!(".{name}.{key}.downloading"));
    p
}

/// Ensure every ancestor directory under `root` is a normal directory (no links).
fn ensure_parents(root: &Path, relative: &Path, create: bool) -> Result<()> {
    let mut cur = root.to_path_buf();
    ensure!(
        not_link(&cur)?.is_dir(),
        crate::i18n::files::t(crate::i18n::lang()).err_target_root_not_dir
    );
    if let Some(parent) = relative.parent() {
        for comp in parent.components() {
            cur.push(comp.as_os_str());
            if create {
                match std::fs::create_dir(&cur) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e.into()),
                }
            }
            ensure!(
                not_link(&cur)?.is_dir(),
                crate::i18n::files::t(crate::i18n::lang()).err_target_parent_not_dir
            );
        }
    }
    Ok(())
}

fn inspect_partial(root: &Path, key: &str, name: &str, size: u64) -> Result<Existing> {
    let target = safe_relative(name)?;
    let temp = temp_path(root, &target, key);
    match std::fs::symlink_metadata(&temp) {
        Ok(m) if m.is_file() && !is_link_meta(&m) => {
            ensure_parents(root, &target, false)?;
            let mut file = OpenOptions::new().read(true).open(&temp)?;
            let offset = file.metadata()?.len();
            Existing::partial(&mut file, offset, size)
        }
        Ok(_) => bail!(crate::i18n::files::t(crate::i18n::lang()).err_partial_replaced),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::symlink_metadata(root.join(&target)) {
                Ok(m) if m.is_file() && !is_link_meta(&m) => Ok(Existing::Saved {
                    size: m.len(),
                    modified_ns: modified_ns(&m),
                }),
                _ => Ok(Existing::Missing),
            }
        }
        Err(e) => Err(e.into()),
    }
}

fn scan_local(source: &Path, stop: &CancellationToken) -> Result<(PathBuf, String, Vec<FileInfo>)> {
    let meta = not_link(source)?;
    let source = canonical_clean(source)?;
    let folder = if meta.is_dir() {
        source
            .file_name()
            .context(crate::i18n::files::t(crate::i18n::lang()).err_cannot_upload_root)?
            .to_string_lossy()
            .into_owned()
    } else {
        String::new()
    };
    let root = if meta.is_dir() {
        source.clone()
    } else {
        source
            .parent()
            .context(crate::i18n::files::t(crate::i18n::lang()).err_no_file_parent)?
            .to_path_buf()
    };
    let relative = |path: &Path| -> Result<String> {
        Ok(path
            .strip_prefix(&root)?
            .to_str()
            .context(crate::i18n::files::t(crate::i18n::lang()).err_path_invalid_chars)?
            .replace(backslash(), "/"))
    };
    let mut files = Vec::new();
    let mut pending = vec![source];
    let mut visited = 0usize;
    while let Some(path) = pending.pop() {
        ensure!(
            !stop.is_cancelled(),
            crate::i18n::files::t(crate::i18n::lang()).scan_cancelled_label
        );
        visited += 1;
        ensure!(
            visited <= plan::MAX_FILES * 2,
            crate::i18n::files::t(crate::i18n::lang()).err_folder_too_many_items
        );
        let m = not_link(&path)?;
        if m.is_dir() {
            let before = pending.len();
            for e in std::fs::read_dir(&path)? {
                pending.push(e?.path());
            }
            if pending.len() == before && path != root {
                files.push(FileInfo::directory(relative(&path)?));
            }
        } else if m.is_file() {
            files.push(FileInfo::file(relative(&path)?, m.len(), modified_ns(&m)));
        }
        ensure!(
            files.len() <= plan::MAX_FILES,
            crate::i18n::files::t(crate::i18n::lang()).err_file_count_limit
        );
    }
    files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    validate_manifest_local(&files)?;
    Ok((root, folder, files))
}

/// Cross-platform local file backend implementing the shared `LocalFiles` contract.
pub struct LocalBackend;

/// In-progress local download receiving into a temporary partial file.
pub struct LocalReceiving {
    pub file: tokio::fs::File,
    pub partial: PartialFile,
    pub position: u64,
}

impl LocalFiles for LocalBackend {
    type DownloadRoot = PathBuf;
    type Receiving = LocalReceiving;

    fn list(path: &str) -> Result<Vec<FileEntry>> {
        list_local_dir(Path::new(path))
    }

    fn change(path: &str, action: Change, stop: &CancellationToken) -> Result<()> {
        change_local(path, action, stop)
    }

    fn destination_key(path: &str) -> String {
        if cfg!(windows) {
            path.to_lowercase()
        } else {
            path.to_owned()
        }
    }

    fn download_exists(dest: &Path, relative: &Path) -> Result<bool> {
        Ok(dest.join(relative).exists())
    }

    fn scan(source: &Path, stop: &CancellationToken) -> Result<(PathBuf, String, Vec<FileInfo>)> {
        scan_local(source, stop)
    }

    fn open_source(root: &Path, item: &FileInfo) -> Result<File> {
        ensure!(
            !item.directory,
            crate::i18n::files::t(crate::i18n::lang()).err_dir_no_content
        );
        let path = root.join(safe_relative(&item.rel_path)?);
        not_link(&path)?;
        let f = OpenOptions::new().read(true).open(&path)?;
        let real = canonical_clean(&path)?;
        ensure!(
            is_path_under(&real, root),
            crate::i18n::files::t(crate::i18n::lang()).err_source_outside_root
        );
        let m = f.metadata()?;
        ensure!(
            m.is_file() && m.len() == item.size && item.same_time(modified_ns(&m)),
            wire::Failure::new(
                code::CHANGED,
                crate::i18n::files::t(crate::i18n::lang()).err_source_changed
            )
        );
        Ok(f)
    }

    fn download_root(dest: &Path, folder: &str, policy: i32) -> Result<PathBuf> {
        if !dest.exists() {
            std::fs::create_dir_all(dest)?;
        }
        let root = canonical_dir(dest)?;
        if folder.is_empty() {
            return Ok(root);
        }
        let relative = safe_relative(folder)?;
        ensure!(
            relative.components().count() == 1,
            crate::i18n::files::t(crate::i18n::lang()).err_remote_folder_invalid
        );
        let mut target = root.join(&relative);
        if target.exists() && policy == conflict::RENAME {
            for i in 1..10000 {
                target = root.join(format!("{folder} ({i})"));
                if !target.exists() {
                    break;
                }
            }
            ensure!(
                !target.exists(),
                crate::i18n::files::t(crate::i18n::lang()).err_no_unique_folder
            );
        }
        if !target.exists() {
            std::fs::create_dir(&target)?;
        }
        let canon = canonical_dir(&target)?;
        ensure!(
            is_path_under(&canon, &root),
            crate::i18n::files::t(crate::i18n::lang()).err_folder_outside_download
        );
        Ok(canon)
    }

    fn resume_root(dest: &Path, selected: &Path) -> Result<Option<Self::DownloadRoot>> {
        if !dest.exists() {
            return Ok(None);
        }
        let root = canonical_dir(dest)?;
        if !selected.exists() {
            return Ok(None);
        }
        let selected = canonical_dir(selected)?;
        match resume_child(&root, &selected)? {
            None => Ok(Some(root)),
            Some(name) => {
                let child = root.join(name);
                if !child.exists() {
                    return Ok(None);
                }
                Ok(Some(canonical_dir(&child)?))
            }
        }
    }

    fn plan(
        root: &Self::DownloadRoot,
        key: &str,
        item: &FileInfo,
        policy: i32,
        old: Option<&PartialFile>,
    ) -> Result<Holding> {
        ensure!(
            uuid::Uuid::parse_str(key).is_ok(),
            crate::i18n::files::t(crate::i18n::lang()).err_invalid_task_key
        );
        let relative = safe_relative(&item.rel_path)?;
        plan::plan(
            item,
            policy,
            old,
            || Ok(root.join(&relative).exists()),
            |name| inspect_partial(root, key, name, item.size),
        )
    }

    fn make_directory(root: &Self::DownloadRoot, item: &FileInfo) -> Result<()> {
        let relative = safe_relative(&item.rel_path)?;
        ensure_parents(root, &relative, true)?;
        let path = root.join(&relative);
        match std::fs::create_dir(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        ensure!(
            not_link(&path)?.is_dir(),
            crate::i18n::files::t(crate::i18n::lang()).err_target_not_dir
        );
        Ok(())
    }

    fn open(
        root: &Self::DownloadRoot,
        key: &str,
        partial: &PartialFile,
        offset: u64,
    ) -> Result<Self::Receiving> {
        ensure!(
            uuid::Uuid::parse_str(key).is_ok(),
            crate::i18n::files::t(crate::i18n::lang()).err_invalid_task_key
        );
        ensure!(
            !partial.info.directory,
            crate::i18n::files::t(crate::i18n::lang()).err_dir_no_content
        );
        let target = safe_relative(&partial.target)?;
        ensure_parents(root, &target, true)?;
        let temp = temp_path(root, &target, key);
        if let Ok(meta) = std::fs::symlink_metadata(&temp) {
            ensure!(
                meta.is_file() && !is_link_meta(&meta),
                crate::i18n::files::t(crate::i18n::lang()).err_partial_replaced
            );
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(&temp)?;
        let length = file.metadata()?.len();
        ensure!(
            offset <= length && offset <= partial.info.size,
            wire::Failure::new(
                code::CHANGED,
                crate::i18n::files::t(crate::i18n::lang()).err_resume_offset_invalid_local
            )
        );
        if length != offset {
            file.set_len(offset)?;
        }
        file.seek(SeekFrom::Start(offset))?;
        Ok(LocalReceiving {
            file: tokio::fs::File::from_std(file),
            partial: partial.clone(),
            position: offset,
        })
    }

    fn output(receiving: &mut Self::Receiving) -> (&mut tokio::fs::File, &mut u64) {
        (&mut receiving.file, &mut receiving.position)
    }

    async fn finish(
        receiving: Self::Receiving,
        root: &Self::DownloadRoot,
        key: &str,
        policy: i32,
    ) -> Result<PartialFile> {
        ensure!(
            receiving.position == receiving.partial.info.size,
            crate::i18n::files::t(crate::i18n::lang()).err_size_mismatch
        );
        let LocalReceiving {
            file, mut partial, ..
        } = receiving;
        file.sync_all().await?;
        let std_file = file.into_std().await;
        let root = root.to_path_buf();
        let key = key.to_owned();
        tokio::task::spawn_blocking(move || -> Result<PartialFile> {
            if partial.info.mtime_ns() > 0 {
                let t = UNIX_EPOCH + Duration::from_nanos(partial.info.mtime_ns());
                let _ = std_file.set_times(std::fs::FileTimes::new().set_modified(t));
            }
            drop(std_file);
            let relative = safe_relative(&partial.target)?;
            let source = temp_path(&root, &relative, &key);
            let mut target = relative.clone();
            let mut replace = false;
            if std::fs::symlink_metadata(root.join(&target)).is_ok() {
                ensure!(
                    not_link(&root.join(&target))?.is_file(),
                    crate::i18n::files::t(crate::i18n::lang()).err_target_is_dir
                );
                match plan::on_conflict(&relative, policy, |name| {
                    std::fs::symlink_metadata(root.join(name)).is_ok()
                })? {
                    Conflict::Overwrite => replace = true,
                    Conflict::Skip => {
                        std::fs::remove_file(&source)?;
                        partial.skipped = true;
                        return Ok(partial);
                    }
                    Conflict::Rename(name) => target = name,
                }
            }
            let src = source;
            let dst = root.join(&target);
            match std::fs::rename(&src, &dst) {
                Ok(()) => {}
                Err(first) => {
                    if replace && std::fs::symlink_metadata(&dst).is_ok() {
                        std::fs::remove_file(&dst)?;
                        std::fs::rename(&src, &dst)?;
                    } else {
                        return Err(first)
                            .context(crate::i18n::files::t(crate::i18n::lang()).err_save_failed);
                    }
                }
            }
            partial.target = target.to_string_lossy().replace(backslash(), "/");
            partial.done = true;
            Ok(partial)
        })
        .await?
    }

    fn cleanup(root: &Self::DownloadRoot, key: &str, items: &[PartialFile]) -> Result<()> {
        ensure!(
            uuid::Uuid::parse_str(key).is_ok(),
            crate::i18n::files::t(crate::i18n::lang()).err_invalid_task_key
        );
        for item in items
            .iter()
            .filter(|i| !i.done && !i.skipped && !i.info.directory)
        {
            let rel = safe_relative(&item.target)?;
            let p = temp_path(root, &rel, key);
            match std::fs::symlink_metadata(&p) {
                Ok(m) => {
                    if m.is_file() && !is_link_meta(&m) {
                        std::fs::remove_file(&p)?;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}

// ------------------------------------------------------------- task model

struct TaskSlot {
    record: Record,
    display_name: String,
    progress_bytes: u64,
    running: bool,
    resume_queued: bool,
    attempt: u64,
    cancel_flag: Arc<AtomicBool>,
    cancel: Option<CancellationToken>,
}

fn is_finished_state(state: TaskState) -> bool {
    matches!(
        state,
        TaskState::Done | TaskState::Skipped | TaskState::Failed | TaskState::Cancelled
    )
}

pub fn task_status_label(
    state: TaskState,
    uploading: bool,
    lang: crate::i18n::Lang,
) -> &'static str {
    use crate::i18n::files::TaskStatus;
    let ts = match state {
        TaskState::Queued => TaskStatus::Queued,
        TaskState::Running => {
            if uploading {
                TaskStatus::Uploading
            } else {
                TaskStatus::Downloading
            }
        }
        TaskState::Paused => TaskStatus::Paused,
        TaskState::Failed => TaskStatus::Failed,
        TaskState::Done => TaskStatus::Done,
        TaskState::Cancelled => TaskStatus::Cancelled,
        TaskState::Skipped => TaskStatus::Skipped,
    };
    crate::i18n::files::task_status_text(lang, ts)
}

fn slot_row(slot: &TaskSlot) -> FileTaskRow {
    let uploading = slot.record.direction == Direction::Upload;
    let total = slot.record.total;
    let done = if slot.record.state == TaskState::Done {
        total
    } else {
        slot.progress_bytes.max(slot.record.completed_bytes())
    };
    FileTaskRow {
        key: slot.record.key.clone(),
        uploading,
        name: slot.display_name.clone(),
        state: slot.record.state,
        state_text: task_status_label(slot.record.state, uploading, crate::i18n::lang()).to_owned(),
        running: slot.running,
        paused: slot.record.state == TaskState::Paused,
        finished: is_finished_state(slot.record.state),
        error: slot.record.error.clone(),
        done_bytes: done,
        total_bytes: total,
    }
}

struct ManagerState {
    tasks: Vec<TaskSlot>,
    terminal_emitted: BTreeSet<String>,
    staged_dirs: BTreeMap<String, PathBuf>,
    staging_batches: BTreeSet<PathBuf>,
    remote_path: String,
    remote_entries: Vec<FileEntry>,
    remote_busy: bool,
    remote_error: Option<String>,
    remote_generation: u64,
    local_path: String,
    local_entries: Vec<FileEntry>,
    notice: String,
    remote_query_stop: Arc<Mutex<CancellationToken>>,
}

fn with_slot<R>(
    state: &Arc<Mutex<ManagerState>>,
    key: &str,
    attempt: u64,
    f: impl FnOnce(&mut TaskSlot) -> R,
) -> Option<R> {
    let mut guard = lock(state);
    let slot = guard.tasks.iter_mut().find(|s| s.record.key == key)?;
    if slot.attempt != attempt {
        return None;
    }
    Some(f(slot))
}

fn sync_record(state: &Arc<Mutex<ManagerState>>, key: &str, attempt: u64, r: &Record) {
    with_slot(state, key, attempt, |slot| {
        slot.record = r.clone();
    });
}

fn report_progress(state: &Arc<Mutex<ManagerState>>, key: &str, attempt: u64, bytes: u64) {
    with_slot(state, key, attempt, |slot| {
        slot.progress_bytes = bytes;
    });
}

struct Saver(Instant);

impl Saver {
    fn new() -> Self {
        Self(Instant::now())
    }

    fn save(&mut self, state: &Arc<Mutex<ManagerState>>, key: &str, attempt: u64, r: &Record) {
        if self.0.elapsed() >= Duration::from_secs(1) {
            sync_record(state, key, attempt, r);
            self.0 = Instant::now();
        }
    }
}

fn finished_item(r: &Record, f: &FileInfo) -> bool {
    r.partial
        .iter()
        .any(|p| p.info.rel_path == f.rel_path && (p.done || p.skipped))
}

fn upsert(r: &mut Record, p: PartialFile) {
    if let Some(old) = r
        .partial
        .iter_mut()
        .find(|o| o.info.rel_path == p.info.rel_path)
    {
        *old = p;
    } else {
        r.partial.push(p);
    }
}

fn item_failure(done: &wire::ItemDone, items: &[FileInfo]) -> anyhow::Error {
    let failure = done
        .failure()
        .unwrap_or_else(|| wire::Failure::new(code::PROTOCOL, ""));
    match items.get(done.entry as usize) {
        Some(item) => anyhow::Error::new(failure).context(crate::i18n::files::fmt_item_failure(
            crate::i18n::lang(),
            &(item.rel_path),
        )),
        None => failure.into(),
    }
}

// ------------------------------------------------------------- protocol ops

fn convert_listing(listing: wire::Listing, requested: &str) -> Result<(String, Vec<FileEntry>)> {
    let roots = requested.is_empty() || requested == ROOTS;
    ensure!(
        listing.entries.len() <= plan::MAX_FILES,
        crate::i18n::files::t(crate::i18n::lang()).err_remote_too_many_items
    );
    let base = if listing.path.is_empty() {
        requested.to_owned()
    } else {
        listing.path.clone()
    };
    let mut entries = Vec::with_capacity(listing.entries.len());
    for e in listing.entries {
        ensure!(
            !e.name.is_empty()
                && e.name.len() < 65_536
                && e.path.len() < 65_536
                && e.name != "."
                && e.name != ".."
                && !e.name.contains(char::from(0))
                && !e.path.contains(char::from(0)),
            crate::i18n::files::t(crate::i18n::lang()).err_remote_bad_name
        );
        let full_path = if roots {
            ensure!(
                !e.path.is_empty(),
                crate::i18n::files::t(crate::i18n::lang()).err_remote_root_no_path
            );
            e.path
        } else {
            ensure!(
                !e.name.contains(['/', backslash()]),
                crate::i18n::files::t(crate::i18n::lang()).err_remote_name_separator
            );
            join_remote(&base, &e.name)
        };
        let entry_type = match e.kind {
            wire::kind::DIR => entry::DIRECTORY,
            wire::kind::DRIVE => entry::DRIVE,
            wire::kind::FILE => entry::FILE,
            _ => entry::FILE_LINK,
        };
        let icon_type = if !e.icon.is_empty() {
            e.icon
        } else if entry_type == entry::FILE {
            extension_of(&e.name)
        } else {
            String::new()
        };
        entries.push(FileEntry {
            entry_type,
            name: e.name,
            size: e.size,
            modified_ns: e.mtime_ns,
            full_path,
            icon_type,
            hidden: e.hidden,
        });
    }
    entries.sort_by(|a, b| {
        (a.entry_type >= entry::FILE, a.name.to_lowercase())
            .cmp(&(b.entry_type >= entry::FILE, b.name.to_lowercase()))
    });
    let resolved = if listing.path.is_empty() {
        if roots {
            String::new()
        } else {
            requested.to_owned()
        }
    } else {
        listing.path
    };
    Ok((resolved, entries))
}

async fn remote_listing(
    wire: &Arc<Transport>,
    path: String,
    stop: &CancellationToken,
) -> Result<(String, Vec<FileEntry>)> {
    let roots = path.is_empty() || path == ROOTS;
    let request = wire::List {
        path: if roots { String::new() } else { path.clone() },
    };
    let body = wire.request(Body::List(request), stop).await?;
    let Body::Listing(listing) = body else {
        bail!(crate::i18n::files::t(crate::i18n::lang()).err_no_remote_listing);
    };
    convert_listing(listing, &path)
}

async fn make_dir_req(
    wire: &Arc<Transport>,
    parent: String,
    name: String,
    stop: &CancellationToken,
) -> Result<String> {
    match wire
        .request(Body::MakeDir(wire::MakeDir { parent, name }), stop)
        .await?
    {
        Body::Done(done) => Ok(done.path),
        _ => bail!(crate::i18n::files::t(crate::i18n::lang()).err_mkdir_bad_response),
    }
}

async fn rename_req(
    wire: &Arc<Transport>,
    path: String,
    name: String,
    stop: &CancellationToken,
) -> Result<String> {
    match wire
        .request(Body::Rename(wire::Rename { path, name }), stop)
        .await?
    {
        Body::Done(done) => Ok(done.path),
        _ => bail!(crate::i18n::files::t(crate::i18n::lang()).err_rename_bad_response),
    }
}

async fn remove_req(
    wire: &Arc<Transport>,
    path: String,
    recursive: bool,
    stop: &CancellationToken,
) -> Result<()> {
    match wire
        .request(Body::Remove(wire::Remove { path, recursive }), stop)
        .await?
    {
        Body::Done(_) => Ok(()),
        _ => bail!(crate::i18n::files::t(crate::i18n::lang()).err_delete_bad_response),
    }
}

async fn remote_exists(
    wire: &Arc<Transport>,
    dir: String,
    name: String,
    stop: &CancellationToken,
) -> Result<(bool, bool)> {
    let request = wire::Exists {
        dir,
        names: vec![name.clone()],
    };
    match wire.request(Body::Exists(request), stop).await? {
        Body::Existing(v) => Ok((v.present.contains(&name), v.writing.contains(&name))),
        _ => bail!(crate::i18n::files::t(crate::i18n::lang()).err_no_exists_result),
    }
}

/// Stop the host side of `transfer`; partial files are kept for a resume.
async fn stop_remote(wire: &Arc<Transport>, transfer: u32) {
    let cancel = wire::Cancel {
        transfer,
        key: String::new(),
        discard: false,
    };
    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        wire.request(Body::Cancel(cancel), &CancellationToken::new()),
    )
    .await;
}

/// Delete the host's partial files belonging to task `key`.
async fn discard_remote(wire: &Arc<Transport>, key: String) -> Result<()> {
    let cancel = wire::Cancel {
        transfer: 0,
        key,
        discard: true,
    };
    let reply = tokio::time::timeout(
        Duration::from_secs(10),
        wire.request(Body::Cancel(cancel), &CancellationToken::new()),
    )
    .await
    .context(crate::i18n::files::t(crate::i18n::lang()).err_remote_cleanup_timeout)??;
    ensure!(
        matches!(reply, Body::Done(_)),
        crate::i18n::files::t(crate::i18n::lang()).err_remote_cleanup_refused
    );
    Ok(())
}

fn is_deletable_remote(path: &str) -> bool {
    let t = path.trim_end_matches(['/', backslash()]);
    !t.is_empty() && !t.ends_with(':')
}

async fn run_remote_listing(
    state: Arc<Mutex<ManagerState>>,
    wire: Arc<Transport>,
    path: String,
    generation: u64,
    stop: CancellationToken,
) {
    let result = remote_listing(&wire, path, &stop).await;
    let mut guard = lock(&state);
    if guard.remote_generation != generation {
        return;
    }
    guard.remote_busy = false;
    match result {
        Ok((resolved, entries)) => {
            guard.remote_path = resolved;
            guard.remote_entries = entries;
            guard.remote_error = None;
        }
        Err(e) => {
            if !stop.is_cancelled() {
                guard.remote_error = Some(format!("{e:#}"));
            }
        }
    }
}

fn start_remote_listing(
    state: &Arc<Mutex<ManagerState>>,
    wire: &Arc<Transport>,
    path: String,
    query_stop_slot: &Arc<Mutex<CancellationToken>>,
) {
    let req_path = if path.is_empty() || path == ROOTS {
        String::new()
    } else {
        path
    };
    let (generation, stop) = {
        let stop = {
            let mut slot = lock(query_stop_slot);
            slot.cancel();
            let token = CancellationToken::new();
            *slot = token.clone();
            token
        };
        let mut guard = lock(state);
        guard.remote_generation = guard.remote_generation.wrapping_add(1);
        guard.remote_busy = true;
        guard.remote_error = None;
        (guard.remote_generation, stop)
    };
    let st = state.clone();
    let w = wire.clone();
    crate::runtime().spawn(async move {
        run_remote_listing(st, w, req_path, generation, stop).await;
    });
}

// ------------------------------------------------------------- upload

async fn upload_task(
    wire: &Arc<Transport>,
    state: &Arc<Mutex<ManagerState>>,
    key: &str,
    attempt: u64,
    stop: &CancellationToken,
    r: &mut Record,
) -> Result<()> {
    if !r.initialized {
        let source = PathBuf::from(&r.source);
        let scan_stop = stop.clone();
        let (root, folder, files, total) = tokio::task::spawn_blocking(move || -> Result<_> {
            let (root, folder, files) = LocalBackend::scan(&source, &scan_stop)?;
            let total = validate_manifest_local(&files)?;
            Ok((root, folder, files, total))
        })
        .await??;
        r.local_root = Some(root);
        r.folder = folder;
        r.files = files;
        r.initialized = true;
        r.total = total;
        sync_record(state, key, attempt, r);
    }
    let root = r
        .local_root
        .clone()
        .context(crate::i18n::files::t(crate::i18n::lang()).err_local_source_invalid)?;
    if !r.started {
        let name = if r.folder.is_empty() {
            r.files
                .first()
                .context(crate::i18n::files::t(crate::i18n::lang()).err_nothing_to_upload)?
                .rel_path
                .clone()
        } else {
            r.folder.clone()
        };
        let (present, writing) = remote_exists(wire, r.destination.clone(), name, stop).await?;
        ensure!(
            !writing,
            crate::i18n::files::t(crate::i18n::lang()).err_remote_name_writing
        );
        if present && r.policy == conflict::SKIP {
            r.state = TaskState::Skipped;
            return Ok(());
        }
    }
    let pending = r
        .files
        .iter()
        .filter(|f| !finished_item(r, f))
        .cloned()
        .collect::<Vec<_>>();
    if r.started && pending.is_empty() {
        return Ok(());
    }
    let mut transfer = wire.register(stop.clone())?;
    let request = wire::Upload {
        transfer: transfer.id,
        dir: r.destination.clone(),
        folder: r.folder.clone(),
        items: pending.iter().map(wire::Item::from).collect(),
        conflict: r.policy,
        key: r.key.clone(),
    };
    let body = wire.request(Body::Upload(request), stop).await?;
    let Body::Plan(plan) = body else {
        bail!(crate::i18n::files::t(crate::i18n::lang()).err_no_upload_plan);
    };
    r.started = true;
    sync_record(state, key, attempt, r);
    let result = send_items(
        wire,
        state,
        key,
        attempt,
        stop,
        &mut transfer,
        r,
        &root,
        &pending,
        plan,
    )
    .await;
    if result.is_err() {
        stop_remote(wire, transfer.id).await;
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn send_items(
    wire: &Arc<Transport>,
    state: &Arc<Mutex<ManagerState>>,
    key: &str,
    attempt: u64,
    stop: &CancellationToken,
    transfer: &mut Registration,
    r: &mut Record,
    root: &Path,
    pending: &[FileInfo],
    plan: wire::Plan,
) -> Result<()> {
    ensure!(
        plan.transfer == transfer.id && plan.items.len() == pending.len(),
        crate::i18n::files::t(crate::i18n::lang()).err_upload_plan_mismatch
    );
    let offsets = {
        let (root_c, items, plans) = (root.to_path_buf(), pending.to_vec(), plan.items.clone());
        tokio::task::spawn_blocking(move || {
            items
                .iter()
                .zip(&plans)
                .map(|(item, p)| {
                    plan::confirm(item, p, || LocalBackend::open_source(&root_c, item))
                })
                .collect::<Result<Vec<_>>>()
        })
        .await??
    };
    for (item, p) in pending.iter().zip(&plan.items) {
        if p.skip {
            upsert(
                r,
                PartialFile {
                    target: item.rel_path.clone(),
                    info: item.clone(),
                    done: false,
                    skipped: true,
                },
            );
        }
    }
    sync_record(state, key, attempt, r);
    let start = wire::UploadStart {
        transfer: transfer.id,
        offsets: offsets.clone(),
    };
    let reply = wire.request(Body::UploadStart(start), stop).await?;
    ensure!(
        matches!(reply, Body::Done(_)),
        crate::i18n::files::t(crate::i18n::lang()).err_upload_start_refused
    );
    let mut saver = Saver::new();
    let mut sent = r.completed_bytes();
    let mut unconfirmed = 0usize;
    let confirm = |message: Inbound, r: &mut Record, unconfirmed: &mut usize| -> Result<()> {
        let Inbound::ItemDone(done) = message else {
            bail!(crate::i18n::files::t(crate::i18n::lang()).err_unexpected_upload_data);
        };
        if !done.error.is_empty() {
            return Err(item_failure(&done, pending));
        }
        let item = pending
            .get(done.entry as usize)
            .context(crate::i18n::files::t(crate::i18n::lang()).err_unknown_item_acked)?;
        upsert(
            r,
            PartialFile {
                target: item.rel_path.clone(),
                info: item.clone(),
                done: true,
                skipped: false,
            },
        );
        *unconfirmed = unconfirmed
            .checked_sub(1)
            .context(crate::i18n::files::t(crate::i18n::lang()).err_duplicate_item_acked)?;
        Ok(())
    };
    for (index, item) in pending.iter().enumerate() {
        if plan.items[index].skip {
            continue;
        }
        let entry = index as u32;
        let offset = offsets[index];
        let mut file = if item.directory {
            None
        } else {
            let (root_c, item_c) = (root.to_path_buf(), item.clone());
            let f =
                tokio::task::spawn_blocking(move || LocalBackend::open_source(&root_c, &item_c))
                    .await??;
            let mut f = tokio::fs::File::from_std(f);
            f.seek(SeekFrom::Start(offset)).await?;
            Some(f)
        };
        let mut position = offset;
        sent += offset;
        loop {
            while let Ok(message) = transfer.inbound.try_recv() {
                confirm(message, r, &mut unconfirmed)?;
                saver.save(state, key, attempt, r);
            }
            let remaining = item.size.saturating_sub(position);
            let len = if remaining == 0 {
                0
            } else {
                wire.credit(transfer)
                    .await?
                    .min(remaining)
                    .min(CHUNK as u64) as usize
            };
            let mut data = vec![0u8; len];
            if let Some(f) = &mut file {
                tokio::select! {
                    biased;
                    _ = transfer.cancelled() => bail!("{}", transfer.failure()),
                    read = f.read_exact(&mut data) => { read.context(crate::i18n::files::t(crate::i18n::lang()).err_read_source_failed)?; }
                }
            }
            let last = position + len as u64 == item.size;
            let chunk = Chunk {
                stream: transfer.id,
                kind: kind::FILE,
                offset: position,
                data: data.into(),
                last,
                entry,
            };
            wire.send_chunk(transfer, chunk).await?;
            position += len as u64;
            sent += len as u64;
            report_progress(state, key, attempt, sent);
            if last {
                break;
            }
        }
        unconfirmed += 1;
    }
    while unconfirmed > 0 {
        let message = transfer
            .next()
            .await
            .context(crate::i18n::files::t(crate::i18n::lang()).err_wait_ack_failed)?;
        confirm(message, r, &mut unconfirmed)?;
        saver.save(state, key, attempt, r);
    }
    sync_record(state, key, attempt, r);
    Ok(())
}

// ------------------------------------------------------------- download

async fn download_task(
    wire: &Arc<Transport>,
    state: &Arc<Mutex<ManagerState>>,
    key: &str,
    attempt: u64,
    stop: &CancellationToken,
    r: &mut Record,
) -> Result<()> {
    if !r.started {
        let bs = backslash();
        let name = r
            .source
            .trim_end_matches(['/', bs])
            .rsplit(['/', bs])
            .next()
            .filter(|n| !n.is_empty())
            .context(crate::i18n::files::t(crate::i18n::lang()).err_remote_source_invalid)?;
        let relative = safe_relative(name)?;
        if r.policy == conflict::SKIP {
            let dest = PathBuf::from(&r.destination);
            if LocalBackend::download_exists(&dest, &relative)? {
                r.state = TaskState::Skipped;
                return Ok(());
            }
        }
    }
    let mut transfer = wire.register(stop.clone())?;
    let request = wire::Download {
        transfer: transfer.id,
        paths: vec![r.source.clone()],
        key: r.key.clone(),
    };
    let body = wire.request(Body::Download(request), stop).await?;
    let Body::Manifest(manifest) = body else {
        bail!(crate::i18n::files::t(crate::i18n::lang()).err_no_download_manifest);
    };
    let result = receive_items(wire, state, key, attempt, stop, &mut transfer, r, manifest).await;
    if result.is_err() {
        stop_remote(wire, transfer.id).await;
    }
    result
}

async fn receive_items(
    wire: &Arc<Transport>,
    state: &Arc<Mutex<ManagerState>>,
    key: &str,
    attempt: u64,
    stop: &CancellationToken,
    transfer: &mut Registration,
    r: &mut Record,
    manifest: wire::Manifest,
) -> Result<()> {
    ensure!(
        manifest.transfer == transfer.id,
        crate::i18n::files::t(crate::i18n::lang()).err_manifest_mismatch
    );
    let files = manifest
        .items
        .iter()
        .map(FileInfo::from)
        .collect::<Vec<_>>();
    let total = validate_manifest_local(&files)?;
    if r.initialized {
        ensure!(
            r.folder == manifest.folder
                && r.files.len() == files.len()
                && r.files.iter().zip(&files).all(|(a, b)| a.same(b)),
            wire::Failure::new(
                code::CHANGED,
                crate::i18n::files::t(crate::i18n::lang()).err_remote_source_changed
            )
        );
    } else {
        r.files = files;
        r.folder = manifest.folder.clone();
        r.total = total;
        r.initialized = true;
    }
    let dest = PathBuf::from(&r.destination);
    let root = if let Some(selected) = r.local_root.clone() {
        let resume_dest = dest.clone();
        tokio::task::spawn_blocking(move || LocalBackend::resume_root(&resume_dest, &selected))
            .await??
            .context(crate::i18n::files::t(crate::i18n::lang()).err_download_dir_invalid)?
    } else {
        let folder = r.folder.clone();
        let policy = r.policy;
        let root_dest = dest.clone();
        let root = tokio::task::spawn_blocking(move || {
            LocalBackend::download_root(&root_dest, &folder, policy)
        })
        .await??;
        r.local_root = Some(root.clone());
        root
    };
    r.started = true;
    sync_record(state, key, attempt, r);
    let holdings = {
        let (root_c, key_c, policy) = (root.clone(), r.key.clone(), r.policy);
        let (files_c, partial_c) = (r.files.clone(), r.partial.clone());
        tokio::task::spawn_blocking(move || {
            files_c
                .iter()
                .map(|item| {
                    let old = partial_c.iter().find(|p| p.info.rel_path == item.rel_path);
                    LocalBackend::plan(&root_c, &key_c, item, policy, old)
                })
                .collect::<Result<Vec<_>>>()
        })
        .await??
    };
    for holding in &holdings {
        upsert(r, holding.partial.clone());
    }
    sync_record(state, key, attempt, r);
    let start = wire::DownloadStart {
        transfer: transfer.id,
        items: holdings.iter().map(|h| h.plan.clone()).collect(),
    };
    let body = wire.request(Body::DownloadStart(start), stop).await?;
    let Body::Accepted(accepted) = body else {
        bail!(crate::i18n::files::t(crate::i18n::lang()).err_download_start_refused);
    };
    ensure!(
        accepted.offsets.len() == holdings.len()
            && holdings
                .iter()
                .zip(&accepted.offsets)
                .all(|(h, &offset)| h.plan.skip || offset == 0 || offset == h.plan.offset),
        crate::i18n::files::t(crate::i18n::lang()).err_remote_resume_invalid
    );
    let expected = (0..holdings.len())
        .filter(|&i| !holdings[i].plan.skip)
        .collect::<Vec<_>>();
    let mut received =
        r.completed_bytes() + expected.iter().map(|&i| accepted.offsets[i]).sum::<u64>();
    report_progress(state, key, attempt, received);
    let mut saver = Saver::new();
    let mut open: Option<LocalReceiving> = None;
    let mut next_item = 0usize;
    while next_item < expected.len() {
        let message = transfer
            .next()
            .await
            .context(crate::i18n::files::t(crate::i18n::lang()).err_receive_interrupted)?;
        let chunk = match message {
            Inbound::Chunk(chunk) => chunk,
            Inbound::ItemDone(done) => {
                ensure!(
                    !done.error.is_empty(),
                    crate::i18n::files::t(crate::i18n::lang()).err_unexpected_download_ack
                );
                return Err(item_failure(&done, &r.files));
            }
        };
        let index = expected[next_item];
        ensure!(
            chunk.entry as usize == index,
            crate::i18n::files::t(crate::i18n::lang()).err_out_of_order_item
        );
        let item = r.files[index].clone();
        if item.directory {
            ensure!(
                chunk.data.is_empty() && chunk.last,
                crate::i18n::files::t(crate::i18n::lang()).err_data_for_dir
            );
            let (root_c, directory) = (root.clone(), item.clone());
            tokio::task::spawn_blocking(move || LocalBackend::make_directory(&root_c, &directory))
                .await??;
            upsert(
                r,
                PartialFile {
                    target: item.rel_path.clone(),
                    info: item,
                    done: true,
                    skipped: false,
                },
            );
            saver.save(state, key, attempt, r);
            next_item += 1;
            continue;
        }
        if open.is_none() {
            let partial = holdings[index].partial.clone();
            let (root_c, key_c, offset) = (root.clone(), r.key.clone(), accepted.offsets[index]);
            open = Some(
                tokio::task::spawn_blocking(move || {
                    LocalBackend::open(&root_c, &key_c, &partial, offset)
                })
                .await??,
            );
        }
        let (file, position) = LocalBackend::output(open.as_mut().expect("opened above"));
        ensure!(
            chunk.offset == *position,
            crate::i18n::files::t(crate::i18n::lang()).err_noncontiguous_data
        );
        let len = chunk.data.len();
        let end = (*position)
            .checked_add(len as u64)
            .filter(|end| *end <= item.size)
            .context(crate::i18n::files::t(crate::i18n::lang()).err_chunk_too_large)?;
        file.write_all(&chunk.data)
            .await
            .context(crate::i18n::files::t(crate::i18n::lang()).err_write_local_failed)?;
        *position = end;
        wire.delivered(transfer, len).await?;
        received += len as u64;
        report_progress(state, key, attempt, received);
        if chunk.last {
            let receiving = open.take().expect("opened above");
            receiving_done(state, key, attempt, r, receiving, &root).await?;
            next_item += 1;
            sync_record(state, key, attempt, r);
        }
    }
    Ok(())
}

async fn receiving_done(
    state: &Arc<Mutex<ManagerState>>,
    key: &str,
    attempt: u64,
    r: &mut Record,
    mut receiving: LocalReceiving,
    root: &PathBuf,
) -> Result<()> {
    LocalBackend::output(&mut receiving).0.flush().await?;
    let partial = LocalBackend::finish(receiving, root, &r.key, r.policy).await?;
    upsert(r, partial);
    sync_record(state, key, attempt, r);
    Ok(())
}

// ------------------------------------------------------------- runner

async fn cleanup_partials(wire: &Arc<Transport>, record: &Record) -> Result<()> {
    if record.direction == Direction::Download {
        if let Some(root) = &record.local_root {
            let root = root.clone();
            let key = record.key.clone();
            let items = record.partial.clone();
            tokio::task::spawn_blocking(move || LocalBackend::cleanup(&root, &key, &items))
                .await??;
        }
    } else if wire.supported() && wire.allowed() {
        discard_remote(wire, record.key.clone()).await?;
    }
    Ok(())
}

async fn run_task(
    state: Arc<Mutex<ManagerState>>,
    wire: Arc<Transport>,
    queue_notify: Arc<tokio::sync::Notify>,
    key: String,
    attempt: u64,
    stop: CancellationToken,
    cancel_flag: Arc<AtomicBool>,
) {
    let Some(mut record) = with_slot(&state, &key, attempt, |slot| {
        slot.record.state = TaskState::Running;
        slot.record.error = None;
        slot.record.clone()
    }) else {
        queue_notify.notify_one();
        return;
    };
    let uploading = record.direction == Direction::Upload;
    let outcome = if uploading {
        upload_task(&wire, &state, &key, attempt, &stop, &mut record).await
    } else {
        download_task(&wire, &state, &key, attempt, &stop, &mut record).await
    };

    let cancelled_by_user = cancel_flag.load(Ordering::Acquire);
    let paused = !cancelled_by_user && stop.is_cancelled();
    let mut should_refresh_remote = false;
    let final_state = if cancelled_by_user {
        let clean = cleanup_partials(&wire, &record).await;
        record.error = clean
            .err()
            .map(|e| crate::i18n::files::fmt_cleanup_temp_failed_detail(crate::i18n::lang(), e));
        TaskState::Cancelled
    } else if paused {
        record.error = None;
        TaskState::Paused
    } else if outcome.is_ok() {
        if record.state == TaskState::Skipped {
            TaskState::Skipped
        } else {
            record.confirmed = record.total;
            should_refresh_remote = uploading;
            TaskState::Done
        }
    } else {
        TaskState::Failed
    };
    if final_state == TaskState::Failed {
        record.error = outcome.err().map(|e| format!("{e:#}"));
    }
    record.state = final_state;

    with_slot(&state, &key, attempt, |slot| {
        if slot.resume_queued && !cancelled_by_user {
            slot.resume_queued = false;
            record.state = TaskState::Queued;
            record.error = None;
        }
        slot.record = record;
        slot.running = false;
        slot.cancel = None;
        if slot.record.state == TaskState::Done {
            slot.progress_bytes = slot.record.total;
        }
    });
    queue_notify.notify_one();
    if should_refresh_remote {
        let (current_path, query_stop) = {
            let guard = lock(&state);
            (guard.remote_path.clone(), guard.remote_query_stop.clone())
        };
        start_remote_listing(&state, &wire, current_path, &query_stop);
    }
}

fn spawn_supervisor(inner: &Arc<Inner>) {
    let weak = Arc::downgrade(inner);
    let notify = inner.queue_notify.clone();
    let shutdown_token = inner.shutdown_token.clone();
    crate::runtime().spawn(async move {
        loop {
            let notified = notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let Some(inner_ref) = weak.upgrade() else {
                break;
            };
            if inner_ref.shutdown.load(Ordering::Acquire) {
                break;
            }
            let state = inner_ref.state.clone();
            let wire = inner_ref.wire.clone();
            let to_spawn = {
                let mut guard = lock(&state);
                let running = guard.tasks.iter().filter(|s| s.running).count();
                let mut budget = MAX_CONCURRENT_TASKS.saturating_sub(running);
                let mut list = Vec::new();
                for slot in guard.tasks.iter_mut().rev() {
                    if budget == 0 {
                        break;
                    }
                    if slot.running || slot.record.state != TaskState::Queued {
                        continue;
                    }
                    let token = shutdown_token.child_token();
                    slot.attempt = slot.attempt.wrapping_add(1);
                    slot.running = true;
                    slot.resume_queued = false;
                    slot.record.state = TaskState::Running;
                    slot.record.error = None;
                    let cf = Arc::new(AtomicBool::new(false));
                    slot.cancel_flag = cf.clone();
                    slot.cancel = Some(token.clone());
                    list.push((slot.record.key.clone(), slot.attempt, token, cf));
                    budget -= 1;
                }
                list
            };
            drop(inner_ref);
            for (key, attempt, token, cf) in to_spawn {
                crate::runtime().spawn(run_task(
                    state.clone(),
                    wire.clone(),
                    notify.clone(),
                    key,
                    attempt,
                    token,
                    cf,
                ));
            }
            tokio::select! {
                _ = shutdown_token.cancelled() => break,
                _ = &mut notified => {},
                _ = tokio::time::sleep(Duration::from_millis(1000)) => {},
            }
        }
    });
}

// ------------------------------------------------------------- public manager

#[derive(Clone)]
pub struct FileTaskRow {
    pub key: String,
    pub uploading: bool,
    pub name: String,
    pub state: TaskState,
    pub state_text: String,
    pub running: bool,
    pub paused: bool,
    pub finished: bool,
    pub error: Option<String>,
    pub done_bytes: u64,
    pub total_bytes: u64,
}

fn state_debug_name(state: TaskState) -> &'static str {
    match state {
        TaskState::Queued => "Queued",
        TaskState::Running => "Running",
        TaskState::Paused => "Paused",
        TaskState::Failed => "Failed",
        TaskState::Done => "Done",
        TaskState::Cancelled => "Cancelled",
        TaskState::Skipped => "Skipped",
    }
}

impl std::fmt::Debug for FileTaskRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileTaskRow")
            .field("key", &self.key)
            .field("uploading", &self.uploading)
            .field("name", &self.name)
            .field("state", &state_debug_name(self.state))
            .field("state_text", &self.state_text)
            .field("running", &self.running)
            .field("paused", &self.paused)
            .field("finished", &self.finished)
            .field("error", &self.error)
            .field("done_bytes", &self.done_bytes)
            .field("total_bytes", &self.total_bytes)
            .finish()
    }
}

impl Default for FileTaskRow {
    fn default() -> Self {
        Self {
            key: String::new(),
            uploading: false,
            name: String::new(),
            state: TaskState::Queued,
            state_text: String::new(),
            running: false,
            paused: false,
            finished: false,
            error: None,
            done_bytes: 0,
            total_bytes: 0,
        }
    }
}

/// Snapshot counts by structured task state (`done` = Done, `failed` = Failed;
/// cancelled/skipped tasks are counted in `total` and not in either bucket).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileTaskSummary {
    pub active: usize,
    pub done: usize,
    pub failed: usize,
    pub total: usize,
}

/// Terminal transition emitted at most once per run to a finished state.
pub struct FinishedTaskEvent {
    pub key: String,
    pub name: String,
    pub state: TaskState,
    pub error: Option<String>,
}

impl Clone for FinishedTaskEvent {
    fn clone(&self) -> Self {
        Self {
            key: self.key.clone(),
            name: self.name.clone(),
            state: self.state,
            error: self.error.clone(),
        }
    }
}

impl std::fmt::Debug for FinishedTaskEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FinishedTaskEvent")
            .field("key", &self.key)
            .field("name", &self.name)
            .field("state", &state_debug_name(self.state))
            .field("error", &self.error)
            .finish()
    }
}

/// Pure check: `dir` is an existing non-symlink DIRECT child directory of
/// `staging_root` with a safe non-dot name, never `staging_root` itself.
pub fn is_safe_batch_cleanup_dir(staging_root: &Path, dir: &Path) -> bool {
    let Some(name) = dir.file_name().map(|n| n.to_string_lossy()) else {
        return false;
    };
    if !is_safe_name(&name) || name.chars().any(|c| (c as u32) < 32) {
        return false;
    }
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return false;
    }
    let Ok(canon_root) = canonical_clean(staging_root) else {
        return false;
    };
    let Ok(canon_dir) = canonical_clean(dir) else {
        return false;
    };
    canon_dir != canon_root
        && is_path_under(&canon_dir, &canon_root)
        && canon_dir.parent() == Some(canon_root.as_path())
        && canon_dir.is_dir()
}

/// A staged batch dir may be removed once no tracked task still running,
/// non-terminal, paused, or failed-and-retryable references it.
fn slot_blocks_staging_cleanup(state: &ManagerState, slot: &TaskSlot, dir: &Path) -> bool {
    if state
        .staged_dirs
        .get(&slot.record.key)
        .map(PathBuf::as_path)
        != Some(dir)
    {
        return false;
    }
    slot.running
        || !matches!(
            slot.record.state,
            TaskState::Done | TaskState::Skipped | TaskState::Cancelled
        )
}

fn cleanable_staging_dirs(state: &ManagerState) -> Vec<PathBuf> {
    state
        .staging_batches
        .iter()
        .filter(|dir| {
            !state
                .tasks
                .iter()
                .any(|slot| slot_blocks_staging_cleanup(state, slot, dir))
        })
        .cloned()
        .collect()
}

fn untrack_staging_dirs(state: &mut ManagerState, dirs: &[PathBuf]) {
    for d in dirs {
        state.staging_batches.remove(d);
    }
    state.staged_dirs.retain(|_, d| !dirs.contains(d));
}

fn remove_staging_dirs_on_disk(local_root: &Path, dirs: Vec<PathBuf>) {
    let staging_root = crate::saf_plan::staging_root(local_root);
    for dir in dirs {
        if is_safe_batch_cleanup_dir(&staging_root, &dir) {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct FileManagerSnapshot {
    pub supported: bool,
    pub allowed: bool,
    pub remote_path: String,
    pub remote_entries: Vec<FileEntry>,
    pub remote_busy: bool,
    pub remote_error: Option<String>,
    pub local_path: String,
    pub local_entries: Vec<FileEntry>,
    pub tasks: Vec<FileTaskRow>,
    pub notice: String,
}

struct Inner {
    wire: Arc<Transport>,
    local_root: PathBuf,
    allow_all_storage: AtomicBool,
    started: AtomicBool,
    shutdown: AtomicBool,
    shutdown_token: CancellationToken,
    state: Arc<Mutex<ManagerState>>,
    remote_query_stop: Arc<Mutex<CancellationToken>>,
    queue_notify: Arc<tokio::sync::Notify>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        self.shutdown_token.cancel();
        lock(&self.remote_query_stop).cancel();
        self.queue_notify.notify_waiters();
        self.queue_notify.notify_one();
        let dirs: Vec<PathBuf> = {
            let mut guard = lock(&self.state);
            let all: Vec<PathBuf> = guard.staging_batches.iter().cloned().collect();
            untrack_staging_dirs(&mut guard, &all);
            all
        };
        remove_staging_dirs_on_disk(&self.local_root, dirs);
    }
}

/// In-session FILE v2 file manager bound to a viewing session's `Transport`.
#[derive(Clone)]
pub struct FileManager {
    inner: Arc<Inner>,
}

impl FileManager {
    pub fn new(wire: Arc<Transport>, local_root: PathBuf, allow_all_storage: bool) -> Self {
        let root = canonical_clean(&local_root).unwrap_or(local_root);
        let local_entries = list_local_dir(&root).unwrap_or_default();
        let local_path = if root.as_os_str().is_empty() {
            String::new()
        } else {
            root.to_string_lossy().into_owned()
        };
        let query_stop = Arc::new(Mutex::new(CancellationToken::new()));
        let state = Arc::new(Mutex::new(ManagerState {
            tasks: Vec::new(),
            terminal_emitted: BTreeSet::new(),
            staged_dirs: BTreeMap::new(),
            staging_batches: BTreeSet::new(),
            remote_path: String::new(),
            remote_entries: Vec::new(),
            remote_busy: false,
            remote_error: None,
            remote_generation: 0,
            local_path,
            local_entries,
            notice: String::new(),
            remote_query_stop: query_stop.clone(),
        }));
        let mgr = Self {
            inner: Arc::new(Inner {
                wire,
                local_root: root,
                allow_all_storage: AtomicBool::new(allow_all_storage),
                started: AtomicBool::new(false),
                shutdown: AtomicBool::new(false),
                shutdown_token: CancellationToken::new(),
                state,
                remote_query_stop: query_stop,
                queue_notify: Arc::new(tokio::sync::Notify::new()),
            }),
        };
        mgr.cleanup_stale_staging_at(std::time::SystemTime::now());
        mgr
    }

    /// Canonical local root directory.
    pub fn local_root(&self) -> PathBuf {
        self.inner.local_root.clone()
    }

    /// Restricted discard of an untracked/pre-upload staged batch dir. Refuses
    /// anything that is not a direct child of `.saf-staging` or that any current
    /// task still references as source or staged batch.
    pub fn discard_staging_batch(&self, batch_dir: &Path) -> bool {
        let staging_root = self.staging_root();
        if !is_safe_batch_cleanup_dir(&staging_root, batch_dir) {
            return false;
        }
        let Ok(canon) = canonical_clean(batch_dir) else {
            return false;
        };
        {
            let mut guard = lock(&self.inner.state);
            let referenced = guard.tasks.iter().any(|slot| {
                if guard
                    .staged_dirs
                    .get(&slot.record.key)
                    .is_some_and(|d| d == &canon)
                {
                    return true;
                }
                if slot.record.direction == Direction::Upload
                    && let Ok(src) = canonical_clean(Path::new(&slot.record.source))
                {
                    return is_path_under(&src, &canon);
                }
                false
            });
            if referenced {
                return false;
            }
            guard.staging_batches.remove(&canon);
            guard.staged_dirs.retain(|_, d| d != &canon);
        }
        if !is_safe_batch_cleanup_dir(&staging_root, &canon) {
            return false;
        }
        std::fs::remove_dir_all(&canon).is_ok()
    }

    /// Root directory for SAF staged batches (`<local_root>/.saf-staging`).
    pub fn staging_root(&self) -> PathBuf {
        crate::saf_plan::staging_root(&self.inner.local_root)
    }

    /// Remove tracked staged batch dirs that are safe direct children of
    /// `staging_root` and no longer referenced by live/retryable tasks.
    fn sweep_cleanable_staging(&self) {
        let dirs = {
            let mut guard = lock(&self.inner.state);
            let dirs = cleanable_staging_dirs(&guard);
            untrack_staging_dirs(&mut guard, &dirs);
            dirs
        };
        remove_staging_dirs_on_disk(&self.inner.local_root, dirs);
    }

    /// Delete batch dirs directly inside `.saf-staging` older than 24h at `now`.
    pub fn cleanup_stale_staging_at(&self, now: std::time::SystemTime) {
        const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
        let root = self.staging_root();
        let Ok(rd) = std::fs::read_dir(&root) else {
            return;
        };
        let mut candidates = Vec::new();
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() || ft.is_symlink() {
                continue;
            }
            if !is_safe_batch_cleanup_dir(&root, &path) {
                continue;
            }
            let old_enough = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|mtime| now.duration_since(mtime).ok())
                .is_some_and(|age| age > MAX_AGE);
            if old_enough {
                candidates.push(path);
            }
        }
        if candidates.is_empty() {
            return;
        }
        let mut guard = lock(&self.inner.state);
        let before = candidates.len();
        candidates.retain(|dir| {
            !guard
                .tasks
                .iter()
                .any(|slot| slot_blocks_staging_cleanup(&guard, slot, dir))
        });
        let _ = before;
        untrack_staging_dirs(&mut guard, &candidates);
        drop(guard);
        remove_staging_dirs_on_disk(&self.inner.local_root, candidates);
    }

    pub fn set_allow_all_storage(&self, allow: bool) {
        self.inner.allow_all_storage.store(allow, Ordering::Release);
        if !allow {
            let cur = lock(&self.inner.state).local_path.clone();
            if !is_local_path_allowed(Path::new(&cur), &self.inner.local_root, false) {
                self.open_local(self.inner.local_root.clone());
            }
        }
    }

    pub fn allow_all_storage(&self) -> bool {
        self.inner.allow_all_storage.load(Ordering::Acquire)
    }

    pub fn start(&self) {
        if self.inner.started.swap(true, Ordering::AcqRel) {
            return;
        }
        if self.inner.shutdown.load(Ordering::Acquire) {
            return;
        }
        spawn_supervisor(&self.inner);
    }

    pub fn snapshot(&self) -> FileManagerSnapshot {
        let supported = self.inner.wire.supported();
        let allowed = self.inner.wire.allowed();
        let guard = lock(&self.inner.state);
        FileManagerSnapshot {
            supported,
            allowed,
            remote_path: guard.remote_path.clone(),
            remote_entries: guard.remote_entries.clone(),
            remote_busy: guard.remote_busy,
            remote_error: guard.remote_error.clone(),
            local_path: guard.local_path.clone(),
            local_entries: guard.local_entries.clone(),
            tasks: guard.tasks.iter().map(slot_row).collect(),
            notice: guard.notice.clone(),
        }
    }

    pub fn open_remote(&self, path: String) {
        self.start();
        start_remote_listing(
            &self.inner.state,
            &self.inner.wire,
            path,
            &self.inner.remote_query_stop,
        );
    }

    pub fn refresh_remote(&self) {
        let cur = lock(&self.inner.state).remote_path.clone();
        self.open_remote(cur);
    }

    pub fn open_local(&self, path: PathBuf) {
        let root = self.inner.local_root.clone();
        let allow = self.allow_all_storage();
        match resolve_local_dir(&path, &root, allow) {
            Ok(dir) => match list_local_dir(&dir) {
                Ok(entries) => {
                    let mut guard = lock(&self.inner.state);
                    guard.local_path = dir.to_string_lossy().into_owned();
                    guard.local_entries = entries;
                }
                Err(e) => {
                    lock(&self.inner.state).notice =
                        crate::i18n::files::fmt_read_local_dir_failed_detail(
                            crate::i18n::lang(),
                            e,
                        );
                }
            },
            Err(e) => {
                self.set_notice(crate::i18n::files::fmt_open_local_dir_failed_detail(
                    crate::i18n::lang(),
                    e,
                ));
            }
        }
    }

    /// Synchronous, containment-checked local listing helper.
    pub fn local_listing_at(&self, path: &Path) -> Result<Vec<FileEntry>> {
        let dir = resolve_local_dir(path, &self.inner.local_root, self.allow_all_storage())?;
        list_local_dir(&dir)
    }

    pub fn local_up_dir(&self) -> Option<PathBuf> {
        let cur = lock(&self.inner.state).local_path.clone();
        let resolved = resolve_local_dir(
            Path::new(&cur),
            &self.inner.local_root,
            self.allow_all_storage(),
        )
        .ok()?;
        let parent = resolved.parent()?;
        resolve_local_dir(parent, &self.inner.local_root, self.allow_all_storage()).ok()
    }

    fn enqueue(&self, record: Record, display_name: String) -> bool {
        {
            let mut guard = lock(&self.inner.state);
            let duplicate = guard.tasks.iter().any(|s| {
                s.record.direction == record.direction
                    && s.record.source == record.source
                    && s.record.destination == record.destination
                    && !is_finished_state(s.record.state)
            });
            if duplicate {
                guard.notice = crate::i18n::files::t(crate::i18n::lang())
                    .notice_duplicate_task
                    .to_owned();
                return false;
            }
            guard.tasks.insert(
                0,
                TaskSlot {
                    record,
                    display_name,
                    progress_bytes: 0,
                    running: false,
                    resume_queued: false,
                    attempt: 0,
                    cancel_flag: Arc::new(AtomicBool::new(false)),
                    cancel: None,
                },
            );
        }
        self.start();
        self.inner.queue_notify.notify_one();
        true
    }

    /// Enqueue one local upload; returns the task key when enqueued, `None` when
    /// refused (remote root, outside local scope, or duplicate active task).
    pub fn upload(&self, local_path: PathBuf, remote_dir: String) -> Option<String> {
        if remote_dir.trim().is_empty() || remote_dir == ROOTS {
            self.set_notice(
                crate::i18n::files::t(crate::i18n::lang())
                    .notice_upload_needs_subdir
                    .to_owned(),
            );
            return None;
        }
        if !is_local_path_allowed(
            &local_path,
            &self.inner.local_root,
            self.allow_all_storage(),
        ) {
            self.set_notice(
                crate::i18n::files::t(crate::i18n::lang())
                    .notice_local_outside_scope
                    .to_owned(),
            );
            return None;
        }
        let canonical = canonical_clean(&local_path).unwrap_or(local_path);
        if canonical.is_dir() {
            self.set_notice(
                crate::i18n::files::t(crate::i18n::lang())
                    .select_specific_file_upload
                    .to_owned(),
            );
            return None;
        }
        let name = canonical
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| canonical.to_string_lossy().into_owned());
        let record = Record::new(
            Direction::Upload,
            canonical.to_string_lossy().into_owned(),
            remote_dir,
            conflict::RENAME,
        );
        let key = record.key.clone();
        if self.enqueue(record, name) {
            self.set_notice(
                crate::i18n::files::t(crate::i18n::lang())
                    .notice_upload_queued
                    .to_owned(),
            );
            Some(key)
        } else {
            None
        }
    }

    /// Enqueue multiple uploads; returns the keys that were actually enqueued.
    pub fn upload_many(&self, local_paths: Vec<PathBuf>, remote_dir: String) -> Vec<String> {
        if local_paths.is_empty() {
            return Vec::new();
        }
        if remote_dir.trim().is_empty() || remote_dir == ROOTS {
            self.set_notice(
                crate::i18n::files::t(crate::i18n::lang())
                    .notice_upload_needs_subdir
                    .to_owned(),
            );
            return Vec::new();
        }
        local_paths
            .into_iter()
            .filter_map(|p| self.upload(p, remote_dir.clone()))
            .collect()
    }

    /// Enqueue staged SAF files strictly inside `batch_dir` (a direct child of
    /// `.saf-staging`). Returns `(enqueued_keys, rejection_reasons)`. Tracks
    /// `batch_dir` so it is removed once all its tasks are non-resumable and idle.
    pub fn upload_staged_files(
        &self,
        batch_dir: &Path,
        remote_dir: &str,
        files: &[PathBuf],
    ) -> (Vec<String>, Vec<String>) {
        let mut keys = Vec::new();
        let mut rejected = Vec::new();
        if files.is_empty() {
            return (keys, rejected);
        }
        if remote_dir.trim().is_empty() || remote_dir == ROOTS {
            self.set_notice(
                crate::i18n::files::t(crate::i18n::lang())
                    .notice_upload_needs_subdir
                    .to_owned(),
            );
            for _ in files {
                rejected.push(
                    crate::i18n::files::t(crate::i18n::lang())
                        .notice_upload_needs_subdir
                        .to_owned(),
                );
            }
            return (keys, rejected);
        }
        let staging_root = self.staging_root();
        let Ok(canon_batch) = canonical_clean(batch_dir) else {
            for _ in files {
                rejected.push(
                    crate::i18n::files::t(crate::i18n::lang())
                        .staging_dir_missing
                        .to_owned(),
                );
            }
            return (keys, rejected);
        };
        if !is_safe_batch_cleanup_dir(&staging_root, &canon_batch) {
            for _ in files {
                rejected.push(
                    crate::i18n::files::t(crate::i18n::lang())
                        .staging_dir_outside_scope
                        .to_owned(),
                );
            }
            return (keys, rejected);
        }
        {
            let mut guard = lock(&self.inner.state);
            guard.staging_batches.insert(canon_batch.clone());
        }
        for file in files {
            let canon_f = match canonical_clean(file) {
                Ok(p) => p,
                Err(_) => {
                    rejected.push(crate::i18n::files::fmt_staging_file_missing(
                        crate::i18n::lang(),
                        file.display(),
                    ));
                    continue;
                }
            };
            let meta = std::fs::symlink_metadata(&canon_f).ok();
            let safe_file_meta = meta
                .as_ref()
                .is_some_and(|m| m.is_file() && !m.file_type().is_symlink());
            let file_name_ok = canon_f
                .file_name()
                .map(|n| n.to_string_lossy())
                .is_some_and(|n| is_safe_name(&n) && !n.chars().any(|c| (c as u32) < 32));
            if !safe_file_meta || !file_name_ok {
                rejected.push(crate::i18n::files::fmt_staging_not_regular_file(
                    crate::i18n::lang(),
                    canon_f.display(),
                ));
                continue;
            }
            if !is_path_under(&canon_f, &canon_batch)
                || canon_f == canon_batch
                || !is_local_path_allowed(&canon_f, &self.inner.local_root, false)
            {
                rejected.push(crate::i18n::files::fmt_staging_outside_batch(
                    crate::i18n::lang(),
                    file.display(),
                ));
                continue;
            }
            match self.upload(canon_f.clone(), remote_dir.to_owned()) {
                Some(key) => {
                    lock(&self.inner.state)
                        .staged_dirs
                        .insert(key.clone(), canon_batch.clone());
                    keys.push(key);
                }
                None => {
                    rejected.push(crate::i18n::files::fmt_staging_enqueue_failed(
                        crate::i18n::lang(),
                        canon_f.display(),
                    ));
                }
            }
        }
        self.sweep_cleanable_staging();
        (keys, rejected)
    }

    pub fn download(&self, entries: Vec<FileEntry>, dest_dir: PathBuf) {
        let Ok(dest) =
            resolve_local_dir(&dest_dir, &self.inner.local_root, self.allow_all_storage())
        else {
            self.set_notice(
                crate::i18n::files::t(crate::i18n::lang())
                    .notice_download_outside_scope
                    .to_owned(),
            );
            return;
        };
        let dest_str = dest.to_string_lossy().into_owned();
        let mut added = 0usize;
        for e in entries {
            if e.entry_type == entry::FILE_LINK || e.full_path.is_empty() {
                continue;
            }
            let name = if e.name.is_empty() {
                e.full_path
                    .trim_end_matches(['/', backslash()])
                    .rsplit(['/', backslash()])
                    .next()
                    .unwrap_or(crate::i18n::files::t(crate::i18n::lang()).default_download_item)
                    .to_owned()
            } else {
                e.name.clone()
            };
            let record = Record::new(
                Direction::Download,
                e.full_path.clone(),
                dest_str.clone(),
                conflict::RENAME,
            );
            if self.enqueue(record, name) {
                added += 1;
            }
        }
        if added > 0 {
            self.set_notice(crate::i18n::files::fmt_download_tasks_added(
                crate::i18n::lang(),
                added,
            ));
        } else {
            self.set_notice(
                crate::i18n::files::t(crate::i18n::lang())
                    .notice_nothing_to_download
                    .to_owned(),
            );
        }
    }

    pub fn mkdir_remote(&self, parent: String, name: String) {
        if !is_safe_name(&name) || name.chars().any(|c| (c as u32) < 32) {
            self.set_notice(
                crate::i18n::files::t(crate::i18n::lang())
                    .notice_invalid_folder_name
                    .to_owned(),
            );
            return;
        }
        if parent.is_empty() || parent == ROOTS {
            self.set_notice(
                crate::i18n::files::t(crate::i18n::lang())
                    .mkdir_needs_subdir
                    .to_owned(),
            );
            return;
        }
        let state = self.inner.state.clone();
        let wire = self.inner.wire.clone();
        let qstop = self.inner.remote_query_stop.clone();
        let stop = self.inner.shutdown_token.child_token();
        self.set_notice(
            crate::i18n::files::t(crate::i18n::lang())
                .notice_mkdir_working
                .to_owned(),
        );
        crate::runtime().spawn(async move {
            match make_dir_req(&wire, parent, name, &stop).await {
                Ok(_) => {
                    lock(&state).notice = crate::i18n::files::t(crate::i18n::lang())
                        .notice_mkdir_done
                        .to_owned();
                    let cur = lock(&state).remote_path.clone();
                    start_remote_listing(&state, &wire, cur, &qstop);
                }
                Err(e) => {
                    if !stop.is_cancelled() {
                        lock(&state).notice =
                            crate::i18n::files::fmt_mkdir_failed_detail(crate::i18n::lang(), e);
                    }
                }
            }
        });
    }

    pub fn delete_remote(&self, paths: Vec<String>) {
        let valid: Vec<String> = paths
            .into_iter()
            .filter(|p| is_deletable_remote(p))
            .collect();
        if valid.is_empty() {
            self.set_notice(
                crate::i18n::files::t(crate::i18n::lang())
                    .notice_delete_select_valid
                    .to_owned(),
            );
            return;
        }
        let count = valid.len();
        let state = self.inner.state.clone();
        let wire = self.inner.wire.clone();
        let qstop = self.inner.remote_query_stop.clone();
        let stop = self.inner.shutdown_token.child_token();
        self.set_notice(
            crate::i18n::files::t(crate::i18n::lang())
                .notice_deleting
                .to_owned(),
        );
        crate::runtime().spawn(async move {
            let mut first_err: Option<String> = None;
            for path in valid {
                if stop.is_cancelled() {
                    break;
                }
                if let Err(e) = remove_req(&wire, path, true, &stop).await {
                    first_err.get_or_insert_with(|| format!("{e:#}"));
                }
            }
            {
                let mut guard = lock(&state);
                guard.notice = match &first_err {
                    Some(e) => {
                        crate::i18n::files::fmt_partial_delete_failed_detail(crate::i18n::lang(), e)
                    }
                    None => crate::i18n::files::fmt_deleted_count(crate::i18n::lang(), count),
                };
            }
            let cur = lock(&state).remote_path.clone();
            start_remote_listing(&state, &wire, cur, &qstop);
        });
    }

    pub fn rename_remote(&self, full_path: String, new_name: String) {
        if !is_safe_name(&new_name) || new_name.chars().any(|c| (c as u32) < 32) {
            self.set_notice(
                crate::i18n::files::t(crate::i18n::lang())
                    .notice_invalid_new_name
                    .to_owned(),
            );
            return;
        }
        if !is_deletable_remote(&full_path) {
            self.set_notice(
                crate::i18n::files::t(crate::i18n::lang())
                    .notice_cannot_rename_root
                    .to_owned(),
            );
            return;
        }
        let state = self.inner.state.clone();
        let wire = self.inner.wire.clone();
        let qstop = self.inner.remote_query_stop.clone();
        let stop = self.inner.shutdown_token.child_token();
        self.set_notice(
            crate::i18n::files::t(crate::i18n::lang())
                .notice_renaming
                .to_owned(),
        );
        crate::runtime().spawn(async move {
            match rename_req(&wire, full_path, new_name, &stop).await {
                Ok(_) => {
                    lock(&state).notice = crate::i18n::files::t(crate::i18n::lang())
                        .notice_renamed
                        .to_owned();
                    let cur = lock(&state).remote_path.clone();
                    start_remote_listing(&state, &wire, cur, &qstop);
                }
                Err(e) => {
                    if !stop.is_cancelled() {
                        lock(&state).notice =
                            crate::i18n::files::fmt_rename_failed_detail(crate::i18n::lang(), e);
                    }
                }
            }
        });
    }

    pub fn pause(&self, key: &str) {
        {
            let mut guard = lock(&self.inner.state);
            if let Some(slot) = guard.tasks.iter_mut().find(|s| s.record.key == key) {
                if is_finished_state(slot.record.state) {
                    return;
                }
                slot.resume_queued = false;
                slot.cancel_flag.store(false, Ordering::Release);
                if let Some(t) = &slot.cancel {
                    t.cancel();
                }
                slot.record.state = TaskState::Paused;
                slot.record.error = None;
            }
        }
        self.inner.queue_notify.notify_one();
    }

    pub fn resume(&self, key: &str) {
        self.start();
        {
            let mut guard = lock(&self.inner.state);
            guard.terminal_emitted.remove(key);
            if let Some(slot) = guard.tasks.iter_mut().find(|s| s.record.key == key) {
                if slot.running {
                    if slot.record.state == TaskState::Paused {
                        slot.resume_queued = true;
                        slot.record.state = TaskState::Queued;
                        slot.record.error = None;
                    }
                } else if matches!(slot.record.state, TaskState::Paused | TaskState::Failed) {
                    slot.record.state = TaskState::Queued;
                    slot.record.error = None;
                }
            }
        }
        self.inner.queue_notify.notify_one();
    }

    pub fn cancel(&self, key: &str) {
        let cleanup_record = {
            let mut guard = lock(&self.inner.state);
            let Some(slot) = guard.tasks.iter_mut().find(|s| s.record.key == key) else {
                return;
            };
            let was_active = !is_finished_state(slot.record.state);
            slot.resume_queued = false;
            slot.record.state = TaskState::Cancelled;
            slot.record.error = None;
            if slot.running {
                slot.cancel_flag.store(true, Ordering::Release);
                if let Some(t) = &slot.cancel {
                    t.cancel();
                }
                None
            } else if was_active {
                Some(slot.record.clone())
            } else {
                None
            }
        };
        if let Some(record) = cleanup_record {
            let wire = self.inner.wire.clone();
            crate::runtime().spawn(async move {
                let _ = cleanup_partials(&wire, &record).await;
            });
        }
        self.inner.queue_notify.notify_one();
    }

    pub fn remove_task(&self, key: &str) {
        let removed = {
            let mut guard = lock(&self.inner.state);
            guard
                .tasks
                .iter()
                .position(|s| s.record.key == key)
                .map(|i| guard.tasks.remove(i))
        };
        let Some(removed) = removed else {
            return;
        };
        if removed.running {
            removed.cancel_flag.store(true, Ordering::Release);
            if let Some(t) = &removed.cancel {
                t.cancel();
            }
        }
        if !removed.running
            && !matches!(
                removed.record.state,
                TaskState::Done | TaskState::Skipped | TaskState::Cancelled
            )
        {
            let wire = self.inner.wire.clone();
            crate::runtime().spawn(async move {
                let _ = cleanup_partials(&wire, &removed.record).await;
            });
        }
        self.sweep_cleanable_staging();
        self.inner.queue_notify.notify_one();
    }

    /// Whether any transfer task is still active (Queued, Running or Paused).
    /// Cheap lock-only check: never deep-copies directory listings.
    pub fn has_active_tasks(&self) -> bool {
        lock(&self.inner.state)
            .tasks
            .iter()
            .any(|s| !is_finished_state(s.record.state))
    }

    /// Lightweight `(active_count, done_tasks, total_tasks)` progress summary
    /// for the foreground-service notification without deep-copying records.
    pub fn active_transfer_summary(&self) -> (usize, i64, i64) {
        let guard = lock(&self.inner.state);
        let total = guard.tasks.len();
        let active = guard
            .tasks
            .iter()
            .filter(|s| !is_finished_state(s.record.state))
            .count();
        let done = total.saturating_sub(active);
        (
            active,
            done.min(i64::MAX as usize) as i64,
            total.min(i64::MAX as usize) as i64,
        )
    }

    /// Cancel every task that is not in a finished state; finished tasks keep
    /// their recorded outcome. State flips to `Cancelled` synchronously.
    pub fn cancel_active_tasks(&self) {
        let keys: Vec<String> = {
            let guard = lock(&self.inner.state);
            guard
                .tasks
                .iter()
                .filter(|s| !is_finished_state(s.record.state))
                .map(|s| s.record.key.clone())
                .collect()
        };
        for key in keys {
            self.cancel(&key);
        }
    }

    #[cfg(test)]
    pub(crate) fn insert_test_task_for_back(&self, state: TaskState) -> String {
        let mut record = Record::new(
            Direction::Upload,
            "back-probe.txt".to_owned(),
            "/remote".to_owned(),
            conflict::RENAME,
        );
        record.state = state;
        let key = record.key.clone();
        lock(&self.inner.state).tasks.push(TaskSlot {
            record,
            display_name: "back-probe.txt".to_owned(),
            progress_bytes: 0,
            running: false,
            resume_queued: false,
            attempt: 1,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            cancel: None,
        });
        key
    }

    #[cfg(test)]
    pub(crate) fn disable_supervisor_for_test(&self) {
        self.inner.started.store(true, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn set_test_task_state_for_back(&self, key: &str, state: TaskState) {
        if let Some(slot) = lock(&self.inner.state)
            .tasks
            .iter_mut()
            .find(|s| s.record.key == key)
        {
            slot.record.state = state;
            slot.running = false;
            if state != TaskState::Failed {
                slot.record.error = None;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn set_test_remote_entries(&self, entries: Vec<FileEntry>, remote_path: String) {
        let mut guard = lock(&self.inner.state);
        guard.remote_entries = entries;
        guard.remote_path = remote_path;
        guard.remote_busy = false;
        guard.remote_error = None;
    }

    #[cfg(test)]
    pub(crate) fn test_task_state_for_back(&self, key: &str) -> Option<TaskState> {
        lock(&self.inner.state)
            .tasks
            .iter()
            .find(|s| s.record.key == key)
            .map(|s| s.record.state)
    }

    /// Structured task counts by `TaskState` (`active` = Queued/Running/Paused,
    /// `done` = Done, `failed` = Failed, `total` = all rows).
    pub fn task_summary(&self) -> FileTaskSummary {
        let guard = lock(&self.inner.state);
        let mut s = FileTaskSummary {
            total: guard.tasks.len(),
            ..FileTaskSummary::default()
        };
        for slot in &guard.tasks {
            match slot.record.state {
                TaskState::Done => s.done += 1,
                TaskState::Failed => s.failed += 1,
                _ => {}
            }
            if !is_finished_state(slot.record.state) {
                s.active += 1;
            }
        }
        s
    }

    /// Drain terminal transitions (`Done`, `Failed`, `Skipped`, `Cancelled`)
    /// whose worker has stopped, each emitted exactly once per run. Also
    /// cleans staged batch dirs that no longer have live/retryable tasks.
    pub fn drain_finished_events(&self) -> Vec<FinishedTaskEvent> {
        let mut events = Vec::new();
        {
            let mut guard = lock(&self.inner.state);
            let state = &mut *guard;
            for slot in &state.tasks {
                if slot.running || !is_finished_state(slot.record.state) {
                    continue;
                }
                if state.terminal_emitted.insert(slot.record.key.clone()) {
                    events.push(FinishedTaskEvent {
                        key: slot.record.key.clone(),
                        name: slot.display_name.clone(),
                        state: slot.record.state,
                        error: slot.record.error.clone(),
                    });
                }
            }
        }
        self.sweep_cleanable_staging();
        events
    }

    pub fn clear_finished(&self) {
        {
            let mut guard = lock(&self.inner.state);
            guard
                .tasks
                .retain(|s| s.running || !is_finished_state(s.record.state));
            let live_keys: std::collections::BTreeSet<String> =
                guard.tasks.iter().map(|s| s.record.key.clone()).collect();
            guard
                .terminal_emitted
                .retain(|k| live_keys.contains(k.as_str()));
        }
        self.sweep_cleanable_staging();
    }

    pub fn set_notice(&self, text: String) {
        lock(&self.inner.state).notice = text;
    }

    pub fn export_local_to_downloads(&self, path: PathBuf) {
        if !path.is_file() {
            self.set_notice(
                crate::i18n::files::t(crate::i18n::lang())
                    .notice_select_export_file
                    .to_owned(),
            );
            return;
        }
        self.set_notice(
            crate::i18n::files::t(crate::i18n::lang())
                .notice_exporting
                .to_owned(),
        );
        let manager = self.clone();
        if std::thread::Builder::new()
            .name("yonder-export".to_owned())
            .spawn(move || match crate::file_saf::export_to_downloads(&path) {
                Ok(dest) => manager.set_notice(crate::i18n::files::fmt_exported_to_downloads(
                    crate::i18n::lang(),
                    dest,
                )),
                Err(e) => manager.set_notice(e),
            })
            .is_err()
        {
            self.set_notice(
                crate::i18n::files::t(crate::i18n::lang())
                    .notice_export_thread_failed
                    .to_owned(),
            );
        }
    }

    pub fn shutdown(&self) {
        if self.inner.shutdown.swap(true, Ordering::AcqRel) {
            return;
        }
        self.inner.shutdown_token.cancel();
        lock(&self.inner.remote_query_stop).cancel();
        self.queue_notify_notify();
        let dirs: Vec<PathBuf> = {
            let mut guard = lock(&self.inner.state);
            let all: Vec<PathBuf> = guard.staging_batches.iter().cloned().collect();
            untrack_staging_dirs(&mut guard, &all);
            all
        };
        remove_staging_dirs_on_disk(&self.inner.local_root, dirs);
    }

    fn queue_notify_notify(&self) {
        self.inner.queue_notify.notify_waiters();
        self.inner.queue_notify.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fw-ft-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        canonical_clean(&dir).unwrap()
    }

    fn local_test_manager(root: &Path) -> FileManager {
        FileManager::new(Arc::new(Transport::default()), root.to_path_buf(), false)
    }

    #[test]
    fn remote_parent_handles_roots_drives_and_posix() {
        assert_eq!(remote_parent(""), "");
        assert_eq!(remote_parent(":/"), "");
        assert_eq!(remote_parent("/"), "");
        assert_eq!(remote_parent("/a"), "/");
        assert_eq!(remote_parent("/a/b"), "/a");
        assert_eq!(remote_parent("/a/b/"), "/a");
        assert_eq!(remote_parent("foo"), "");
        let bs = backslash();
        let win_root = format!("C:{bs}");
        let win_a = format!("C:{bs}a");
        let win_ab = format!("C:{bs}a{bs}b");
        assert_eq!(remote_parent(&win_root), "");
        assert_eq!(remote_parent("C:"), "");
        assert_eq!(remote_parent(&win_a), win_root);
        assert_eq!(remote_parent(&win_ab), win_a);
    }

    #[test]
    fn safe_names_and_relative_paths_reject_escapes() {
        assert!(is_safe_name("a.txt"));
        assert!(is_safe_name("中文 文件.mp4"));
        assert!(!is_safe_name(""));
        assert!(!is_safe_name("."));
        assert!(!is_safe_name(".."));
        assert!(!is_safe_name("a/b"));
        assert!(!is_safe_name(&format!("a{bs}b", bs = backslash())));
        assert!(!is_safe_name(&format!("a{}b", char::from(0))));

        assert!(safe_relative("a/b/c.txt").is_ok());
        for bad in ["", ".", "..", "../x", "a/../b", "a//b"] {
            assert!(safe_relative(bad).is_err(), "{bad}");
        }
        assert!(safe_relative(&format!("a{}b", char::from(0))).is_err());
        assert!(safe_relative(&format!("a{bs}b/c", bs = backslash())).is_err());
        #[cfg(windows)]
        {
            assert!(safe_relative("C:/x").is_err());
            assert!(safe_relative("dot.").is_err());
        }
    }

    #[test]
    fn listing_conversion_maps_kinds_sorts_and_validates() {
        let roots_listing = wire::Listing {
            path: String::new(),
            entries: vec![wire::Entry {
                name: "C:".into(),
                kind: wire::kind::DRIVE,
                size: 0,
                mtime_ns: 0,
                hidden: false,
                path: "C:\\".into(),
                icon: "disk".into(),
            }],
        };
        let (resolved, entries) = convert_listing(roots_listing, "").unwrap();
        assert_eq!(resolved, "");
        assert_eq!(entries[0].entry_type, entry::DRIVE);
        assert_eq!(entries[0].icon_type, "disk");

        let listing = wire::Listing {
            path: "/home/u".into(),
            entries: vec![
                wire::Entry {
                    name: "a.txt".into(),
                    kind: wire::kind::FILE,
                    size: 10,
                    mtime_ns: 42,
                    hidden: false,
                    path: String::new(),
                    icon: String::new(),
                },
                wire::Entry {
                    name: "zdir".into(),
                    kind: wire::kind::DIR,
                    size: 0,
                    mtime_ns: 7,
                    hidden: false,
                    path: String::new(),
                    icon: String::new(),
                },
                wire::Entry {
                    name: "ln".into(),
                    kind: wire::kind::SHORTCUT,
                    size: 0,
                    mtime_ns: 0,
                    hidden: false,
                    path: String::new(),
                    icon: String::new(),
                },
            ],
        };
        let (resolved, entries) = convert_listing(listing, "/home/u").unwrap();
        assert_eq!(resolved, "/home/u");
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].entry_type, entry::DIRECTORY);
        assert_eq!(entries[0].full_path, "/home/u/zdir");
        assert_eq!(entries[1].entry_type, entry::FILE);
        assert_eq!(entries[1].icon_type, ".txt");
        assert_eq!(entries[1].full_path, "/home/u/a.txt");
        assert_eq!(entries[2].entry_type, entry::FILE_LINK);

        for bad_name in ["..", "a/b", ""] {
            let bad = wire::Listing {
                path: "/home/u".into(),
                entries: vec![wire::Entry {
                    name: bad_name.into(),
                    kind: wire::kind::FILE,
                    size: 1,
                    mtime_ns: 0,
                    hidden: false,
                    path: String::new(),
                    icon: String::new(),
                }],
            };
            assert!(convert_listing(bad, "/home/u").is_err(), "{bad_name}");
        }
    }

    #[test]
    fn local_containment_blocks_parent_escapes_and_links() {
        let base = scratch("contain");
        let root = base.join("root");
        let sub = root.join("sub");
        let outside = base.join("outside");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let root_c = canonical_clean(&root).unwrap();
        let sub_c = canonical_clean(&sub).unwrap();

        assert!(is_local_path_allowed(&root, &root, false));
        assert!(is_local_path_allowed(&sub, &root, false));
        assert!(!is_local_path_allowed(&outside, &root, false));
        assert!(is_local_path_allowed(&outside, &root, true));
        assert!(!is_local_path_allowed(
            &root.join("..").join("outside"),
            &root,
            false
        ));
        assert!(resolve_local_dir(&root.join("sub/.."), &root, false).is_ok());
        assert!(resolve_local_dir(&root.join("../outside"), &root, false).is_err());
        assert!(resolve_local_dir(&root.join("sub/../../outside"), &root, false).is_err());
        assert!(resolve_local_dir(&root.join("nonexistent"), &root, true).is_err());

        assert!(is_path_under(&root_c.join("a/b"), &root_c));
        assert!(!is_path_under(&root_c.parent().unwrap(), &root_c));

        #[cfg(unix)]
        {
            let link = root.join("link_out");
            if std::os::unix::fs::symlink(&outside, &link).is_ok() {
                assert!(!is_local_path_allowed(&link, &root, false));
                assert!(is_local_path_allowed(&link, &root, true));
                assert!(scan_local(&root, &CancellationToken::new()).is_err());
            }
        }
        #[cfg(windows)]
        {
            let link = root.join("link_out");
            if std::os::windows::fs::symlink_dir(&outside, &link).is_ok() {
                assert!(!is_local_path_allowed(&link, &root, false));
                assert!(is_local_path_allowed(&link, &root, true));
            }
        }

        let _ = sub_c;
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn manager_local_browse_and_up_dir_follow_containment() {
        let base = scratch("browse");
        let root = base.join("root");
        let sub = root.join("sub");
        let outside = base.join("outside");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(sub.join("inner.txt"), b"hello").unwrap();
        std::fs::write(outside.join("secret.txt"), b"secret").unwrap();
        std::fs::write(root.join("b.txt"), b"b").unwrap();
        std::fs::create_dir(root.join("adir")).unwrap();

        let mgr = local_test_manager(&root);
        let snap = mgr.snapshot();
        assert_eq!(snap.local_entries.len(), 3);
        assert!(snap.local_entries[0].entry_type < entry::FILE);
        assert_eq!(snap.local_entries[0].name, "adir");
        assert!(mgr.local_up_dir().is_none());

        mgr.open_local(sub.clone());
        let snap = mgr.snapshot();
        assert_eq!(snap.local_entries.len(), 1);
        assert_eq!(snap.local_entries[0].name, "inner.txt");
        assert_eq!(snap.local_entries[0].icon_type, ".txt");
        assert_eq!(mgr.local_up_dir(), Some(canonical_clean(&root).unwrap()));

        mgr.open_local(outside.clone());
        assert_ne!(
            mgr.snapshot().local_path,
            canonical_clean(&outside)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        );
        assert!(!mgr.snapshot().notice.is_empty());
        assert!(mgr.local_listing_at(&outside).is_err());

        mgr.set_allow_all_storage(true);
        assert!(mgr.allow_all_storage());
        mgr.open_local(outside.clone());
        assert_eq!(mgr.snapshot().local_entries.len(), 1);
        mgr.set_allow_all_storage(false);
        assert!(!mgr.allow_all_storage());
        assert_eq!(
            mgr.snapshot().local_path,
            canonical_clean(&root)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        );
        mgr.shutdown();
        mgr.shutdown();
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn snapshot_reads_live_transport_supported_and_allowed() {
        let base = scratch("liveflags");
        let wire = Arc::new(Transport::default());
        let mgr = FileManager::new(wire.clone(), base.clone(), false);
        assert!(!mgr.snapshot().supported);
        assert!(mgr.snapshot().allowed);
        wire.capabilities(true);
        wire.permit(false);
        assert!(mgr.snapshot().supported);
        assert!(!mgr.snapshot().allowed);
        wire.permit(true);
        assert!(mgr.snapshot().allowed);
        wire.close();
        assert!(!mgr.snapshot().supported);
        mgr.shutdown();
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn local_backend_scan_resume_finish_conflicts_and_cleanup() {
        let base = scratch("backend");
        let pkg = base.join("pkg");
        let sub_dir = pkg.join("sub");
        let empty_dir = pkg.join("empty");
        std::fs::create_dir_all(&sub_dir).unwrap();
        std::fs::create_dir_all(&empty_dir).unwrap();
        let data: Vec<u8> = (0..300_000usize).map(|i| (i % 251) as u8).collect();
        std::fs::write(pkg.join("doc.txt"), &data).unwrap();
        let b_data: Vec<u8> = vec![7u8; 50_000];
        std::fs::write(sub_dir.join("b.bin"), &b_data).unwrap();
        let solo = base.join("solo.bin");
        std::fs::write(&solo, b"solo-data").unwrap();

        crate::runtime().block_on(async {
            let stop = CancellationToken::new();
            let (scan_root, folder, files) = LocalBackend::scan(&pkg, &stop).unwrap();
            assert_eq!(folder, "pkg");
            assert!(
                files
                    .iter()
                    .any(|f| f.rel_path == "doc.txt" && !f.directory)
            );
            assert!(files.iter().any(|f| f.rel_path == "sub/b.bin"));
            assert!(files.iter().any(|f| f.rel_path == "empty" && f.directory));

            let (solo_root, solo_folder, solo_files) = LocalBackend::scan(&solo, &stop).unwrap();
            assert!(solo_folder.is_empty());
            assert_eq!(solo_files.len(), 1);
            assert_eq!(solo_files[0].rel_path, "solo.bin");
            assert_eq!(solo_root, canonical_clean(&base).unwrap());

            let doc_info = FileInfo::file(
                "doc.txt".into(),
                data.len() as u64,
                files
                    .iter()
                    .find(|f| f.rel_path == "doc.txt")
                    .unwrap()
                    .modified_ns,
            );
            let dest = base.join("dest");
            std::fs::create_dir_all(&dest).unwrap();
            let key = uuid::Uuid::new_v4().to_string();
            let h1 = LocalBackend::plan(&dest, &key, &doc_info, conflict::RENAME, None).unwrap();
            assert_eq!(h1.plan.offset, 0);
            assert!(!h1.plan.skip);

            let mut r1 = LocalBackend::open(&dest, &key, &h1.partial, 0).unwrap();
            let prefix = 123_456usize;
            r1.file.write_all(&data[..prefix]).await.unwrap();
            r1.file.flush().await.unwrap();
            drop(r1.file.into_std().await);

            let h2 =
                LocalBackend::plan(&dest, &key, &doc_info, conflict::RENAME, Some(&h1.partial))
                    .unwrap();
            assert_eq!(h2.plan.offset, prefix as u64);
            assert!(!h2.plan.skip);

            let confirmed = plan::confirm(&doc_info, &h2.plan, || {
                LocalBackend::open_source(&scan_root, &doc_info)
            })
            .unwrap();
            assert_eq!(confirmed, prefix as u64);
            let mut bad_tail = h2.plan.clone();
            bad_tail.tail_sha256 = vec![0u8; 32];
            assert_eq!(
                plan::confirm(&doc_info, &bad_tail, || LocalBackend::open_source(
                    &scan_root, &doc_info
                ))
                .unwrap(),
                0
            );

            let mut r2 = LocalBackend::open(&dest, &key, &h2.partial, prefix as u64).unwrap();
            r2.file.write_all(&data[prefix..]).await.unwrap();
            {
                let (_, pos) = LocalBackend::output(&mut r2);
                *pos = doc_info.size;
            }
            let finished = LocalBackend::finish(r2, &dest, &key, conflict::RENAME)
                .await
                .unwrap();
            assert!(finished.done && !finished.skipped);
            assert_eq!(std::fs::read(dest.join("doc.txt")).unwrap(), data);
            assert!(!temp_path(&dest, Path::new("doc.txt"), &key).exists());

            // Conflict RENAME keeps the existing file and picks a free name.
            let dest2 = base.join("dest2");
            std::fs::create_dir_all(&dest2).unwrap();
            std::fs::write(dest2.join("doc.txt"), b"original").unwrap();
            let key2 = uuid::Uuid::new_v4().to_string();
            let hc = LocalBackend::plan(&dest2, &key2, &doc_info, conflict::RENAME, None).unwrap();
            let mut rc = LocalBackend::open(&dest2, &key2, &hc.partial, 0).unwrap();
            rc.file.write_all(&data).await.unwrap();
            {
                let (_, pos) = LocalBackend::output(&mut rc);
                *pos = doc_info.size;
            }
            let pc = LocalBackend::finish(rc, &dest2, &key2, conflict::RENAME)
                .await
                .unwrap();
            assert!(pc.done);
            assert_ne!(pc.target, "doc.txt");
            assert_eq!(std::fs::read(dest2.join("doc.txt")).unwrap(), b"original");
            assert_eq!(std::fs::read(dest2.join(&pc.target)).unwrap(), data);

            // Conflict SKIP removes partial and marks skipped.
            let key3 = uuid::Uuid::new_v4().to_string();
            let mut rs = LocalBackend::open(&dest2, &key3, &hc.partial, 0).unwrap();
            rs.file.write_all(&data).await.unwrap();
            {
                let (_, pos) = LocalBackend::output(&mut rs);
                *pos = doc_info.size;
            }
            let ps = LocalBackend::finish(rs, &dest2, &key3, conflict::SKIP)
                .await
                .unwrap();
            assert!(ps.skipped && !ps.done);
            assert!(!temp_path(&dest2, Path::new("doc.txt"), &key3).exists());

            // cleanup removes leftover partial files for unfinished items.
            let key4 = uuid::Uuid::new_v4().to_string();
            let mut r4 = LocalBackend::open(&dest2, &key4, &hc.partial, 0).unwrap();
            r4.file.write_all(&data[..100]).await.unwrap();
            drop(r4.file.into_std().await);
            let temp4 = temp_path(&dest2, Path::new("doc.txt"), &key4);
            assert!(temp4.exists());
            LocalBackend::cleanup(&dest2, &key4, &[hc.partial.clone()]).unwrap();
            assert!(!temp4.exists());
        });

        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn has_active_tasks_and_cancel_active_tasks_classify_states() {
        use TaskState::{Cancelled, Done, Failed, Paused, Queued, Running, Skipped};
        let base = scratch("active-tasks");
        let mgr = local_test_manager(&base);
        assert!(!mgr.has_active_tasks());

        let finished = [Done, Failed, Skipped, Cancelled];
        let finished_keys: Vec<String> = finished
            .iter()
            .map(|s| mgr.insert_test_task_for_back(*s))
            .collect();
        assert!(
            !mgr.has_active_tasks(),
            "Done/Failed/Skipped/Cancelled are all finished"
        );
        mgr.cancel_active_tasks();
        assert!(!mgr.has_active_tasks());
        for (key, expected) in finished_keys.iter().zip(finished) {
            assert!(
                mgr.test_task_state_for_back(key) == Some(expected),
                "task state assertion failed"
            );
        }

        for active in [Queued, Running, Paused] {
            let mgr2 = local_test_manager(&base);
            let key = mgr2.insert_test_task_for_back(active);
            assert!(mgr2.has_active_tasks(), "active state counts as active");
            assert!(
                mgr2.test_task_state_for_back(&key) == Some(active),
                "task state assertion failed"
            );
            mgr2.cancel_active_tasks();
            assert!(!mgr2.has_active_tasks());
            assert!(
                mgr2.test_task_state_for_back(&key) == Some(Cancelled),
                "task state assertion failed"
            );
        }

        // Mixed list: active tasks cancelled, finished ones preserved, all in one pass.
        let mixed = local_test_manager(&base);
        let q = mixed.insert_test_task_for_back(Queued);
        let d = mixed.insert_test_task_for_back(Done);
        let p = mixed.insert_test_task_for_back(Paused);
        assert!(mixed.has_active_tasks());
        mixed.cancel_active_tasks();
        assert!(!mixed.has_active_tasks());
        assert!(
            mixed.test_task_state_for_back(&q) == Some(Cancelled),
            "task state assertion failed"
        );
        assert!(
            mixed.test_task_state_for_back(&p) == Some(Cancelled),
            "task state assertion failed"
        );
        assert!(
            mixed.test_task_state_for_back(&d) == Some(Done),
            "task state assertion failed"
        );

        mgr.shutdown();
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn task_controls_are_deterministic_without_workers() {
        let base = scratch("controls");
        let mgr = local_test_manager(&base);
        mgr.inner.started.store(true, Ordering::Release);
        let rec = Record::new(
            Direction::Upload,
            "a.txt".into(),
            "/remote".into(),
            conflict::RENAME,
        );
        let key = rec.key.clone();
        lock(&mgr.inner.state).tasks.push(TaskSlot {
            record: rec,
            display_name: "a.txt".into(),
            progress_bytes: 5,
            running: false,
            resume_queued: false,
            attempt: 1,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            cancel: None,
        });

        mgr.pause(&key);
        let row = &mgr.snapshot().tasks[0];
        assert!(row.paused && !row.running && !row.finished);
        assert_eq!(row.state_text, "已暂停");

        mgr.resume(&key);
        let row = &mgr.snapshot().tasks[0];
        assert_eq!(row.state_text, "排队中");
        assert!(!row.paused);

        mgr.pause(&key);
        mgr.cancel(&key);
        let row = &mgr.snapshot().tasks[0];
        assert!(row.finished);
        assert_eq!(row.state_text, "已取消");

        let rec2 = Record::new(
            Direction::Download,
            "/r/b".into(),
            "/local".into(),
            conflict::RENAME,
        );
        let key2 = rec2.key.clone();
        lock(&mgr.inner.state).tasks.push(TaskSlot {
            record: rec2,
            display_name: "b".into(),
            progress_bytes: 0,
            running: false,
            resume_queued: false,
            attempt: 0,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            cancel: None,
        });
        mgr.clear_finished();
        let rows = mgr.snapshot().tasks;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key, key2);
        mgr.remove_task(&key2);
        assert!(mgr.snapshot().tasks.is_empty());
        mgr.remove_task("missing");
        mgr.shutdown();
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn workers_fail_cleanly_on_unsupported_transport_and_clear_finished() {
        let base = scratch("workers");
        let file_path = base.join("up.txt");
        std::fs::write(&file_path, b"payload").unwrap();
        let mgr = local_test_manager(&base);
        assert!(!mgr.allow_all_storage());

        mgr.upload(file_path.clone(), "/remote/dir".into());
        mgr.upload(file_path, ":/".into());
        assert!(mgr.snapshot().notice.contains("远端具体目录"));

        mgr.download(
            vec![FileEntry {
                entry_type: entry::FILE,
                name: "x.txt".into(),
                full_path: "/x.txt".into(),
                size: 3,
                ..Default::default()
            }],
            base.clone(),
        );
        mgr.start();
        mgr.start();

        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            let tasks = mgr.snapshot().tasks;
            if tasks.len() == 2 && tasks.iter().all(|t| t.finished && !t.running) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "tasks did not finish: {tasks:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        for row in &mgr.snapshot().tasks {
            assert!(row.error.is_some(), "expected error for {row:?}");
            assert_eq!(row.state_text, "失败");
        }
        mgr.set_notice("自定义提示".into());
        assert_eq!(mgr.snapshot().notice, "自定义提示");
        mgr.export_local_to_downloads(base.clone());
        assert_eq!(mgr.snapshot().notice, "请选择要导出的本地文件");

        mgr.export_local_to_downloads(
            mgr.snapshot()
                .local_entries
                .iter()
                .find(|e| e.name == "up.txt")
                .map(|e| PathBuf::from(&e.full_path))
                .unwrap_or_else(|| base.join("up.txt")),
        );
        let notice_deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let n = mgr.snapshot().notice;
            if n.contains("仅支持 Android") {
                break;
            }
            assert!(std::time::Instant::now() < notice_deadline, "notice: {n}");
            std::thread::sleep(Duration::from_millis(25));
        }

        mgr.clear_finished();
        assert!(mgr.snapshot().tasks.is_empty());
        mgr.shutdown();
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn staging_root_hidden_and_safe_cleanup_rejects_escapes() {
        let base = scratch("staging-hide");
        let mgr = FileManager::new(Arc::new(Transport::default()), base.clone(), true);
        assert!(mgr.allow_all_storage());
        let staging = mgr.staging_root();
        assert_eq!(staging, base.join(".saf-staging"));
        let batch = staging.join("req-1");
        let item_dir = batch.join("item0");
        std::fs::create_dir_all(&item_dir).unwrap();
        let staged = item_dir.join("a.txt");
        std::fs::write(&staged, b"hi").unwrap();
        std::fs::write(base.join(".saf-staging-like"), b"keep").unwrap();

        let listed = mgr.local_listing_at(&base).unwrap();
        assert!(listed.iter().all(|e| e.name != ".saf-staging"));
        assert!(listed.iter().any(|e| e.name == ".saf-staging-like"));
        assert!(is_local_path_allowed(&staged, &base, false));

        assert!(is_safe_batch_cleanup_dir(&staging, &batch));
        assert!(!is_safe_batch_cleanup_dir(&staging, &staging));
        assert!(!is_safe_batch_cleanup_dir(&staging, &base));
        assert!(!is_safe_batch_cleanup_dir(&staging, &item_dir));
        assert!(!is_safe_batch_cleanup_dir(
            &staging,
            &staging.join("..").join("req-1")
        ));
        let outside = base.join("outside-dir");
        std::fs::create_dir_all(&outside).unwrap();
        assert!(!is_safe_batch_cleanup_dir(&staging, &outside));
        assert!(!is_safe_batch_cleanup_dir(
            &staging,
            &staging.join("missing-batch")
        ));

        #[cfg(unix)]
        {
            let link = staging.join("link-batch");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(!is_safe_batch_cleanup_dir(&staging, &link));
            std::fs::remove_file(&link).unwrap();
        }

        // remove_task must NEVER delete outside/symlink-like candidate even if tricked.
        {
            let mut guard = lock(&mgr.inner.state);
            guard.staging_batches.insert(base.clone());
            guard.staging_batches.insert(staging.clone());
            guard.staging_batches.insert(item_dir.clone());
        }
        mgr.sweep_cleanable_staging();
        assert!(base.exists() && staging.exists() && item_dir.exists());
        mgr.shutdown();
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn upload_and_upload_many_return_enqueued_keys_only() {
        let base = scratch("upload-ret");
        let mgr = local_test_manager(&base);
        mgr.inner.started.store(true, Ordering::Release);
        let f1 = base.join("one.txt");
        let f2 = base.join("two.txt");
        std::fs::write(&f1, b"1").unwrap();
        std::fs::write(&f2, b"22").unwrap();

        let k1 = mgr
            .upload(f1.clone(), "/remote/dir".into())
            .expect("k1 enqueued");
        assert_eq!(
            mgr.upload(f1.clone(), "/remote/dir".into()),
            None,
            "duplicate active upload refused"
        );
        assert_eq!(mgr.upload(f1.clone(), ":/".into()), None);
        assert_eq!(mgr.upload(f1.clone(), "".into()), None);
        assert_eq!(
            mgr.upload(PathBuf::from("../outside.txt"), "/remote/dir".into()),
            None
        );
        let many = mgr.upload_many(vec![f2.clone(), f2.clone()], "/remote/dir".into());
        assert_eq!(many.len(), 1);
        assert_ne!(many[0], k1);
        assert!(mgr.upload_many(Vec::new(), "/remote/dir".into()).is_empty());
        let summary = mgr.task_summary();
        assert_eq!(summary.total, 2);
        assert_eq!(summary.active, 2);
        assert_eq!(summary.done, 0);
        assert_eq!(summary.failed, 0);
        let rows = mgr.snapshot().tasks;
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.state == TaskState::Queued));
        mgr.shutdown();
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn upload_staged_files_containment_and_shared_batch_lifecycle() {
        let base = scratch("staged-life");
        let mgr = local_test_manager(&base);
        mgr.inner.started.store(true, Ordering::Release);
        let batch = mgr.staging_root().join("batch-abc");
        let item_a = batch.join("uuidA");
        let item_b = batch.join("uuidB");
        std::fs::create_dir_all(&item_a).unwrap();
        std::fs::create_dir_all(&item_b).unwrap();
        let fa = item_a.join("a.bin");
        let fb = item_b.join("b.bin");
        std::fs::write(&fa, b"aaa").unwrap();
        std::fs::write(&fb, b"bbb").unwrap();
        let outsider = base.join("outsider.txt");
        std::fs::write(&outsider, b"out").unwrap();
        let other_batch_file = mgr.staging_root().join("batch-other").join("x.txt");
        std::fs::create_dir_all(other_batch_file.parent().unwrap()).unwrap();
        std::fs::write(&other_batch_file, b"x").unwrap();

        let traversal = batch.join("..").join("batch-other").join("x.txt");
        let (keys, rejected) = mgr.upload_staged_files(
            &batch,
            "/remote/dir",
            &[
                fa.clone(),
                outsider.clone(),
                traversal.clone(),
                other_batch_file.clone(),
            ],
        );
        assert_eq!(
            keys.len(),
            1,
            "only the in-batch file is enqueued: {rejected:?}"
        );
        assert_eq!(rejected.len(), 3);
        assert_eq!(keys.len() + rejected.len(), 4);

        // batch_dir == staging_root is refused outright.
        let (root_keys, root_rej) = mgr.upload_staged_files(
            &mgr.staging_root(),
            "/remote/dir",
            std::slice::from_ref(&fa),
        );
        assert!(root_keys.is_empty() && root_rej.len() == 1);

        // Bad remote dir refuses all.
        let (bad_keys, bad_rej) = mgr.upload_staged_files(&batch, ":/", std::slice::from_ref(&fb));
        assert!(bad_keys.is_empty() && bad_rej.len() == 1);

        let k1 = keys[0].clone();
        // Second valid file in the SAME batch (uploaded via fb inside batch).
        let (keys2, rej2) =
            mgr.upload_staged_files(&batch, "/remote/dir", std::slice::from_ref(&fb));
        assert!(rej2.is_empty());
        let k2 = keys2[0].clone();

        // Mark k1 Done while k2 is still active: batch dir MUST survive.
        {
            let mut guard = lock(&mgr.inner.state);
            let slot = guard.tasks.iter_mut().find(|s| s.record.key == k1).unwrap();
            slot.record.state = TaskState::Done;
            slot.running = false;
        }
        let ev1 = mgr.drain_finished_events();
        assert_eq!(ev1.len(), 1);
        assert_eq!(ev1[0].key, k1);
        assert!(ev1[0].state == TaskState::Done);
        assert!(batch.exists(), "k2 still queued so batch dir kept");
        assert!(
            mgr.drain_finished_events().is_empty(),
            "exactly-once terminal event"
        );

        // Cancel k2 (not running): drain emits Cancelled once and cleans batch dir.
        mgr.cancel(&k2);
        let ev2 = mgr.drain_finished_events();
        assert_eq!(ev2.len(), 1);
        assert_eq!(ev2[0].key, k2);
        assert!(ev2[0].state == TaskState::Cancelled);
        assert!(
            !batch.exists(),
            "all batch tasks terminal non-retryable -> cleaned"
        );
        assert!(mgr.drain_finished_events().is_empty());
        assert!(fa.exists() == false && fb.exists() == false);

        mgr.shutdown();
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn staged_failed_kept_for_retry_until_remove_or_shutdown_and_clear_finished() {
        let base = scratch("staged-fail");
        let mgr = local_test_manager(&base);
        mgr.inner.started.store(true, Ordering::Release);
        let batch = mgr.staging_root().join("batch-fail");
        std::fs::create_dir_all(&batch).unwrap();
        let f = batch.join("f.bin");
        std::fs::write(&f, b"data").unwrap();
        let (keys, _) = mgr.upload_staged_files(&batch, "/r", std::slice::from_ref(&f));
        assert_eq!(keys.len(), 1);
        let key = keys[0].clone();
        {
            let mut guard = lock(&mgr.inner.state);
            let slot = guard
                .tasks
                .iter_mut()
                .find(|s| s.record.key == key)
                .unwrap();
            slot.record.state = TaskState::Failed;
            slot.record.error = Some("network down".to_owned());
            slot.running = false;
        }
        let ev = mgr.drain_finished_events();
        assert_eq!(ev.len(), 1);
        assert!(ev[0].state == TaskState::Failed);
        assert_eq!(ev[0].error.as_deref(), Some("network down"));
        assert!(
            batch.exists(),
            "Failed task is retryable -> keep staged file"
        );

        // Retry resets terminal_emitted so second failure is reported once.
        mgr.resume(&key);
        {
            let mut guard = lock(&mgr.inner.state);
            let slot = guard
                .tasks
                .iter_mut()
                .find(|s| s.record.key == key)
                .unwrap();
            slot.record.state = TaskState::Failed;
            slot.running = false;
        }
        assert_eq!(mgr.drain_finished_events().len(), 1);
        assert!(mgr.drain_finished_events().is_empty());

        // remove_task drops retry ref -> batch cleaned.
        mgr.remove_task(&key);
        assert!(
            !batch.exists(),
            "remove_task cleans unreferenced failed batch"
        );

        // Second batch cleaned by clear_finished after failure, or shutdown while active.
        let batch2 = mgr.staging_root().join("batch-fail-2");
        std::fs::create_dir_all(&batch2).unwrap();
        let f2 = batch2.join("f2.bin");
        std::fs::write(&f2, b"data2").unwrap();
        let (keys2, _) = mgr.upload_staged_files(&batch2, "/r", std::slice::from_ref(&f2));
        assert_eq!(keys2.len(), 1);
        {
            let mut guard = lock(&mgr.inner.state);
            let slot = guard
                .tasks
                .iter_mut()
                .find(|s| s.record.key == keys2[0])
                .unwrap();
            slot.record.state = TaskState::Failed;
            slot.running = false;
        }
        mgr.clear_finished();
        assert!(
            !batch2.exists(),
            "clear_finished removes failed retry ref -> cleaned"
        );

        let batch3 = mgr.staging_root().join("batch-active-3");
        std::fs::create_dir_all(&batch3).unwrap();
        let f3 = batch3.join("f3.bin");
        std::fs::write(&f3, b"data3").unwrap();
        let (_k3, _) = mgr.upload_staged_files(&batch3, "/r", std::slice::from_ref(&f3));
        assert!(batch3.exists());
        mgr.shutdown();
        assert!(!batch3.exists(), "shutdown cleans remaining staged batches");
        assert!(base.exists(), "local_root itself never deleted");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn cleanup_stale_staging_injected_now_preserves_fresh_and_sibling_dirs() {
        let base = scratch("staged-stale");
        let mgr = local_test_manager(&base);
        let root = mgr.staging_root();
        let old_dir = root.join("old-batch");
        std::fs::create_dir_all(&old_dir).unwrap();
        std::fs::write(old_dir.join("x"), b"1").unwrap();
        let decoy = base.join("user-folder");
        std::fs::create_dir_all(&decoy).unwrap();

        let t0 = std::time::SystemTime::now();
        // 12h later: nothing stale yet.
        mgr.cleanup_stale_staging_at(t0 + Duration::from_secs(12 * 3600));
        assert!(old_dir.exists());
        // 25h later: old_dir is stale and removed.
        mgr.cleanup_stale_staging_at(t0 + Duration::from_secs(25 * 3600));
        assert!(!old_dir.exists());
        assert!(decoy.exists() && base.exists());

        // Fresh batch created now is NOT deleted at t0+20h (<24h since creation).
        let fresh = root.join("fresh-batch");
        std::fs::create_dir_all(&fresh).unwrap();
        mgr.cleanup_stale_staging_at(std::time::SystemTime::now() + Duration::from_secs(20 * 3600));
        assert!(fresh.exists());

        mgr.shutdown();
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn discard_staging_batch_never_deletes_referenced_or_escape_dirs() {
        let base = scratch("discard-guard");
        let mgr = local_test_manager(&base);
        mgr.inner.started.store(true, Ordering::Release);
        let root = mgr.staging_root();
        let b1 = root.join("b1");
        std::fs::create_dir_all(&b1).unwrap();
        let f1 = b1.join("a.bin");
        std::fs::write(&f1, b"a").unwrap();
        let b2 = root.join("b2");
        std::fs::create_dir_all(&b2).unwrap();
        std::fs::write(b2.join("b.bin"), b"b").unwrap();

        // Untracked direct child -> removable.
        assert!(mgr.discard_staging_batch(&b2));
        assert!(!b2.exists());
        // Outside / local_root / staging_root / non-direct-child -> never removed.
        assert!(!mgr.discard_staging_batch(&base));
        assert!(!mgr.discard_staging_batch(&root));
        assert!(!mgr.discard_staging_batch(&root.join("..")));

        // Referenced by active task -> refuse until task removed.
        let (keys, rej) = mgr.upload_staged_files(&b1, "/r", std::slice::from_ref(&f1));
        assert!(rej.is_empty() && keys.len() == 1);
        assert!(!mgr.discard_staging_batch(&b1));
        assert!(f1.exists());
        mgr.remove_task(&keys[0]);
        assert!(mgr.discard_staging_batch(&b1) || !b1.exists());
        assert!(!b1.exists());
        mgr.shutdown();
        std::fs::remove_dir_all(&base).unwrap();
    }
}
