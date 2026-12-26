//! The stored name of a portable device, or of a folder or file on one: a shell path, not a path on a disk.
//!
//! Windows gives a phone a parsing name that holds backslashes (`\\?\usb#…`), and the folders in it have display names
//! only. Glint stores `shell:mtp:` followed by that parsing name percent-encoded, then the display names joined by `/`,
//! each percent-encoded, so a parent and a breadcrumb can be read without asking Windows. `SID-{…}` names are not stored:
//! the shell does not parse them.

use crate::paths::percent_decode;

/// What every stored portable-device path starts with, as Glint writes it.
pub const PREFIX: &str = "shell:mtp:";

/// Whether `path` is a stored portable-device path, in any ASCII case of the prefix.
#[must_use]
pub fn is_shell_path(path: &str) -> bool {
    path.get(..PREFIX.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(PREFIX))
}

/// The device and the display names of a stored path. `None` when `path` is not one, or names no device.
#[must_use]
pub fn parts(path: &str) -> Option<(String, Vec<String>)> {
    let rest = path.get(PREFIX.len()..).filter(|_| is_shell_path(path))?;
    let mut pieces = rest.split('/');
    let device = decode(pieces.next()?)?;
    if device.is_empty() {
        return None;
    }
    let mut names = Vec::new();
    for piece in pieces {
        names.push(decode(piece)?);
    }
    Some((device, names))
}

/// The stored path of `device`, the phone's parsing name, and then of each folder or file named in `names`.
#[must_use]
pub fn identity(device: &str, names: &[impl AsRef<str>]) -> String {
    let mut path = String::from(PREFIX);
    path.push_str(&encode(device));
    for name in names {
        path.push('/');
        path.push_str(&encode(name.as_ref()));
    }
    path
}

/// The stored path of `name` in the folder `parent`, which is a stored path. `None` when `parent` is not one.
#[must_use]
pub fn join(parent: &str, name: &str) -> Option<String> {
    let (device, mut names) = parts(parent)?;
    if name.is_empty() {
        return None;
    }
    names.push(name.to_string());
    Some(identity(&device, &names))
}

/// The folder above `path`: This PC (the empty text) for the device, and the stored parent for anything in it.
#[must_use]
pub fn parent(path: &str) -> Option<String> {
    let (device, mut names) = parts(path)?;
    if names.len() <= 1 {
        return Some(String::new());
    }
    names.pop();
    Some(identity(&device, &names))
}

/// The last display name: the device's own name, or the folder's or file's.
#[must_use]
pub fn base_name(path: &str) -> Option<String> {
    let (_, names) = parts(path)?;
    names.last().cloned()
}

/// Whether `path` is the device itself: the stored path holds the device's display name and nothing below it.
#[must_use]
pub fn is_device(path: &str) -> bool {
    parts(path).is_some_and(|(_, names)| names.len() == 1)
}

/// Each stored path from the device down to `path`, with the display name of that step.
#[must_use]
pub fn trail(path: &str) -> Option<Vec<(String, String)>> {
    let (device, names) = parts(path)?;
    let mut steps = Vec::new();
    let mut so_far = Vec::new();
    for name in names {
        so_far.push(name.clone());
        steps.push((identity(&device, &so_far), name));
    }
    Some(steps)
}

/// The path File Explorer shows: `this_pc`, then each display name, with `\` between them.
#[must_use]
pub fn display_path(path: &str, this_pc: &str) -> Option<String> {
    let (_, names) = parts(path)?;
    if names.is_empty() {
        return None;
    }
    let mut shown = String::from(this_pc);
    for name in names {
        shown.push('\\');
        shown.push_str(&name);
    }
    Some(shown)
}

/// `text` with every byte outside the unreserved set as `%XX`.
fn encode(text: &str) -> String {
    let mut out = String::new();
    for &byte in text.as_bytes() {
        if unreserved(byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(hex(byte >> 4));
            out.push(hex(byte & 0x0f));
        }
    }
    out
}

/// The text `%XX` stands for. `None` when the bytes are not UTF-8, or the piece is empty.
fn decode(piece: &str) -> Option<String> {
    if piece.is_empty() {
        return None;
    }
    String::from_utf8(percent_decode(piece)).ok()
}

fn unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~')
}

fn hex(nibble: u8) -> char {
    char::from(if nibble < 10 {
        b'0' + nibble
    } else {
        b'A' + (nibble - 10)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_and_the_folders_in_it_round_trip_without_backslashes_splitting_the_name() {
        let device = r"\\?\usb#vid_2717&pid_ff48#serial#{6ac27878-a6fa-4155-ba85-f98f491d4f33}";
        let path = identity(
            device,
            &["POCO X8 Pro Max", "Interner gemeinsamer Speicher", "Pictures"],
        );
        assert!(is_shell_path(&path));
        assert!(!path.contains('\\'));
        let (got, names) = parts(&path).expect("a stored path");
        assert_eq!(got, device);
        assert_eq!(names, ["POCO X8 Pro Max", "Interner gemeinsamer Speicher", "Pictures"]);
        assert_eq!(
            parent(&path).as_deref(),
            Some(identity(device, &["POCO X8 Pro Max", "Interner gemeinsamer Speicher"]).as_str())
        );
        assert_eq!(parent(&identity(device, &["POCO X8 Pro Max"])).as_deref(), Some(""));
        assert!(is_device(&identity(device, &["POCO X8 Pro Max"])));
        assert_eq!(base_name(&path).as_deref(), Some("Pictures"));
        assert_eq!(
            join(&identity(device, &["POCO X8 Pro Max"]), "Interner gemeinsamer Speicher").as_deref(),
            Some(identity(device, &["POCO X8 Pro Max", "Interner gemeinsamer Speicher"]).as_str())
        );
        assert_eq!(
            display_path(&path, "Dieser PC").as_deref(),
            Some(r"Dieser PC\POCO X8 Pro Max\Interner gemeinsamer Speicher\Pictures")
        );
    }

    #[test]
    fn a_slash_in_a_name_stays_in_that_name() {
        let path = identity("device", &["a/b"]);
        assert_eq!(parts(&path).map(|(_, names)| names), Some(vec!["a/b".into()]));
    }

    #[test]
    fn other_text_is_no_shell_path() {
        assert!(!is_shell_path(r"C:\Users"));
        assert!(!is_shell_path("shell:RecycleBinFolder"));
        assert!(parts("shell:mtp:").is_none());
        assert!(parts("shell:mtp:/Pictures").is_none());
    }
}
