//! Portable devices Windows lists under This PC: phones and cameras with no path on a disk.
//!
//! Identity is the stored shell path ([`glint_model::shell_path`]). Listing, resolving and file operations ask the
//! shell on an STA thread. Disk calls must not be given these paths.

use crate::fsx::{self, Entry, ListError, ListKind, Listing, Resolved};
use crate::shell::{self, FileOp, Mover};
use glint_model::aware::path::this_pc_name;
use glint_model::english;
use glint_model::paths::into_text;
use glint_model::shell_path;
use glint_win::shell::{self as win, PortableDevice};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// A portable device as This PC and the sidebar show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Phone {
    /// The stored shell path of the device.
    pub path: String,
    /// The name File Explorer shows.
    pub name: String,
    /// Bytes on the device, 0 when it does not say.
    pub total: u64,
    /// Bytes free, 0 when it does not say.
    pub free: u64,
}

/// Whether `path` is a stored portable-device path.
#[must_use]
pub fn is_phone(path: &str) -> bool {
    shell_path::is_shell_path(path) && shell_path::parts(path).is_some()
}

/// Whether any of `paths` is a stored portable-device path.
#[must_use]
pub fn any_phone(paths: impl IntoIterator<Item = impl AsRef<Path>>) -> bool {
    paths.into_iter().any(|path| is_phone(&into_text(path.as_ref())))
}

/// The portable devices under This PC. An empty list when the shell cannot list them.
#[must_use]
pub fn devices() -> Vec<Phone> {
    shell::in_sta(win::devices)
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
        .into_iter()
        .map(phone_of)
        .collect()
}

fn phone_of(device: PortableDevice) -> Phone {
    Phone {
        path: shell_path::identity(&device.parsing_name, &[device.name.as_str()]),
        name: device.name,
        total: device.total,
        free: device.free,
    }
}

/// The folder or file a stored path or a This PC display path names.
///
/// # Errors
///
/// When the path is not a phone path, or the shell cannot find it.
pub fn resolve(text: &str) -> Result<Resolved, fsx::Error> {
    let text = text.trim().trim_matches('"').trim();
    if is_phone(text) {
        return resolve_stored(text);
    }
    let Some(names) = display_names(text) else {
        return Err(fsx::Error::NotFound(text.to_string()));
    };
    let walked = shell::in_sta(move || win::walk_names(&names))
        .map_err(|e| fsx::Error::NotFound(e.to_string()))?
        .map_err(|_| fsx::Error::NotFound(text.to_string()))?;
    let (device, names, dir) = walked;
    Ok(Resolved {
        path: shell_path::identity(&device, &names),
        dir,
    })
}

/// The stored phone path, when the shell can still open it.
///
/// # Errors
///
/// When the path is not a phone path, or the shell cannot find it.
fn resolve_stored(path: &str) -> Result<Resolved, fsx::Error> {
    let Some((device, names)) = shell_path::parts(path) else {
        return Err(fsx::Error::NotFound(path.to_string()));
    };
    let found = shell::in_sta(move || win::portable_resolve(&device, &names))
        .map_err(|e| fsx::Error::NotFound(e.to_string()))?
        .map_err(|_| fsx::Error::NotFound(path.to_string()))?;
    Ok(Resolved {
        path: path.to_string(),
        dir: found.dir,
    })
}

/// Whether `text` is a File Explorer path under This PC, such as `Dieser PC\POCO…`.
#[must_use]
pub fn is_display_path(text: &str) -> bool {
    display_names(text).is_some()
}

fn display_names(text: &str) -> Option<Vec<String>> {
    let text = text.trim().trim_matches('"').trim();
    let (first, rest) = text.split_once(['\\', '/'])?;
    let windows = shell::in_sta(win::this_pc_name).ok().flatten();
    let known = this_pc_name(first) || windows.as_deref().is_some_and(|name| first.eq_ignore_ascii_case(name));
    if !known || rest.is_empty() {
        return None;
    }
    let names: Vec<String> = rest
        .split(['\\', '/'])
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect();
    (!names.is_empty()).then_some(names)
}

/// A phone folder as a listing: each item with its stored path.
///
/// # Errors
///
/// When the shell cannot list the folder.
pub fn listing(path: &str, started: Instant) -> Result<Listing, ListError> {
    let Some((device, names)) = shell_path::parts(path) else {
        return Err(ListError::other(
            path,
            crate::said(english!("Can't find that folder on the phone."), &[]),
        ));
    };
    let listed = shell::in_sta({
        let device = device.clone();
        let names = names.clone();
        move || win::portable_list(&device, &names)
    })
    .map_err(|e| ListError::other(path, e.to_string()))?
    .map_err(|e| ListError {
        kind: ListKind::Other,
        message: format!(
            "{} ({})",
            crate::said(
                english!("Can't list that folder on the phone. Unlock it and choose File transfer."),
                &[]
            ),
            e
        ),
        path: path.to_string(),
        remote: false,
    })?;
    let mut entries = Vec::new();
    for item in listed {
        let name = into_text(&item.name);
        let Some(child) = shell_path::join(path, &name) else {
            continue;
        };
        entries.push(Entry {
            name: item.name,
            path: Some(PathBuf::from(child)),
            dir: item.dir,
            size: if item.dir { 0 } else { item.size },
            modified: item.modified,
            attrs: if item.dir { 0x10 } else { 0 },
        });
    }
    fsx::sort_entries(&mut entries);
    Ok(Listing::Items {
        location: path.to_string(),
        entries,
        origins: Vec::new(),
        elapsed: fsx::ms_since(started),
    })
}

/// The row of a phone item, from the shell.
#[must_use]
pub fn entry(path: &Path) -> Entry {
    let text = into_text(path);
    let name = shell_path::base_name(&text).unwrap_or_default();
    let found = shell_path::parts(&text)
        .and_then(|(device, names)| shell::in_sta(move || win::portable_resolve(&device, &names)).ok()?.ok());
    let dir = found.as_ref().is_some_and(|item| item.dir);
    Entry {
        name: OsString::from(name),
        path: Some(path.to_path_buf()),
        dir,
        size: 0,
        modified: 0,
        attrs: if dir { 0x10 } else { 0 },
    }
}

/// A new folder on the phone. Gives the stored path of the folder made.
///
/// # Errors
///
/// When the phone refuses the folder, or the shell cannot make it.
pub fn new_folder(parent: &str, name: &str) -> Result<String, fsx::Error> {
    let Some((device, names)) = shell_path::parts(parent) else {
        return Err(fsx::Error::NotFound(parent.to_string()));
    };
    let folder_name = name.to_string();
    shell::in_sta(move || {
        let folder = win::portable_item(&device, &names)?;
        let engine = win::copy_engine::CopyEngine::new(None)?;
        engine.set_flags(win::copy_engine::Flags::NO_CONFIRMATION)?;
        engine.new_folder(&folder, std::ffi::OsStr::new(&folder_name))?;
        engine.perform()?;
        Ok::<_, glint_win::CallError>(())
    })
    .map_err(|e| fsx::Error::NotFound(e.to_string()))?
    .map_err(|e| fsx::Error::NotFound(e.to_string()))?;
    shell_path::join(parent, name).ok_or(fsx::Error::BadName)
}

/// Copies a phone file to a temp folder and gives that copy, for opening it as a disk file.
///
/// # Errors
///
/// When the shell cannot copy the file.
pub fn copy_to_temp(path: &Path) -> Result<PathBuf, shell::Error> {
    let text = into_text(path);
    let Some((device, names)) = shell_path::parts(&text) else {
        return Err(shell::Error::NotFound);
    };
    let name = names.last().cloned().unwrap_or_else(|| "file".into());
    let temp = crate::host::PathResolver.temp_dir().join("phone");
    let _ = std::fs::create_dir_all(&temp);
    let dest = temp.clone();
    let copied = name.clone();
    shell::in_sta(move || {
        let item = win::portable_item(&device, &names).map_err(|e| shell::Error::Item {
            path: text.clone(),
            error: e.into(),
        })?;
        let folder = win::ShellItem::from_path(&dest).map_err(|e| shell::Error::Item {
            path: into_text(&dest),
            error: e.into(),
        })?;
        let engine = win::copy_engine::CopyEngine::new(None).map_err(shell::Error::from)?;
        engine
            .set_flags(win::copy_engine::Flags::NO_CONFIRMATION | win::copy_engine::Flags::RENAME_ON_COLLISION)
            .map_err(shell::Error::from)?;
        engine
            .copy_item(&item, &folder, Some(std::ffi::OsStr::new(&copied)))
            .map_err(shell::Error::from)?;
        engine.perform().map_err(shell::Error::from)?;
        Ok::<_, shell::Error>(())
    })??;
    Ok(temp.join(name))
}

/// Whether `op` names a phone path.
#[must_use]
pub fn touches(op: &FileOp) -> bool {
    match op {
        FileOp::Copy { sources, dest } | FileOp::Move { sources, dest } => {
            any_phone(sources.iter().chain(std::iter::once(dest)))
        }
        FileOp::Delete { paths, .. } | FileOp::Purge { paths } => any_phone(paths),
        FileOp::Rename { path, .. } => is_phone(&into_text(path)),
        FileOp::MoveBack { items }
        | FileOp::Restore { items, .. }
        | FileOp::CopyInto { items }
        | FileOp::Sync { items } => items
            .iter()
            .any(|item| is_phone(&into_text(&item.path)) || is_phone(&into_text(&item.folder))),
    }
}

/// A delete on a phone is for good, and Windows warns first.
#[must_use]
pub fn delete_for_good(op: FileOp) -> FileOp {
    match op {
        FileOp::Delete { paths, confirm, .. } if any_phone(&paths) => FileOp::Delete {
            paths,
            how: shell::Deleting::ForGood,
            confirm,
        },
        op => op,
    }
}

/// Who copies: Windows' engine when a phone is named, since Glint's own copier needs a path on a disk.
#[must_use]
pub fn mover_for(op: &FileOp, mover: Mover) -> Mover {
    if touches(op) { Mover::Windows } else { mover }
}

/// The display name of `source`. A stored phone path percent-encodes that name, so `file_name` is not it.
fn transferred_name(source: &Path) -> String {
    let text = into_text(source);
    if is_phone(&text) {
        return shell_path::base_name(&text).unwrap_or_default();
    }
    source
        .file_name()
        .map(into_text)
        .or_else(|| shell_path::base_name(&text))
        .unwrap_or_default()
}

/// Puts stored phone paths back on what an operation reports, so undo and the list keep the same identity.
#[must_use]
pub fn settle(op: &FileOp, mut performed: shell::Performed) -> shell::Performed {
    match op {
        FileOp::Rename { path, name } if is_phone(&into_text(path)) => {
            let parent = shell_path::parent(&into_text(path)).unwrap_or_default();
            let to = shell_path::join(&parent, &into_text(name));
            for item in &mut performed.items {
                item.from.clone_from(path);
                item.to = to.as_ref().map(PathBuf::from);
            }
        }
        FileOp::Copy { sources, dest } | FileOp::Move { sources, dest } if is_phone(&into_text(dest)) => {
            for (source, item) in sources.iter().zip(performed.items.iter_mut()) {
                let name = transferred_name(source);
                item.to = shell_path::join(&into_text(dest), &name).map(PathBuf::from);
            }
        }
        _ => {}
    }
    performed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_display_path_starts_at_this_pc() {
        assert!(is_display_path(
            r"Dieser PC\POCO X8 Pro Max\Interner gemeinsamer Speicher"
        ));
        assert!(is_display_path(r"This PC\POCO X8 Pro Max"));
        assert!(!is_display_path(r"C:\Users"));
        assert!(!is_display_path("This PC"));
    }

    #[test]
    fn a_stored_phone_path_is_a_phone_path() {
        let path = shell_path::identity("device", &["POCO X8 Pro Max"]);
        assert!(is_phone(&path));
        assert!(!is_phone(r"C:\Users"));
    }

    #[test]
    fn a_connected_phone_lists_and_resolves_from_this_pc() {
        let found = devices();
        let Some(phone) = found.iter().find(|phone| phone.name.contains("POCO")) else {
            return;
        };
        let listed = listing(&phone.path, Instant::now()).expect("the device lists");
        let Listing::Items { entries, .. } = listed else {
            panic!("a phone lists as items");
        };
        assert!(
            entries.iter().any(|entry| entry.dir),
            "the phone shows storage: {:?}",
            entries.iter().map(|entry| entry.name.clone()).collect::<Vec<_>>()
        );
        let pc = shell::in_sta(win::this_pc_name)
            .ok()
            .flatten()
            .unwrap_or_else(|| "This PC".into());
        let display = format!(r"{pc}\{}", phone.name);
        let resolved = resolve(&display).expect("the display path opens the phone");
        assert!(resolved.dir);
        assert_eq!(resolved.path, phone.path);
        if let Some(path) = entries
            .iter()
            .find(|entry| !entry.dir)
            .and_then(|entry| entry.path.as_deref())
        {
            let temp = copy_to_temp(path).expect("a file copies to temp");
            assert!(temp.is_file());
            let _ = std::fs::remove_file(temp);
        }
    }
}
