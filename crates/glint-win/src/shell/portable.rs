//! Portable devices under This PC: phones and cameras that Windows lists as WPD items with no path on a disk.
//!
//! Listing stays on the calling thread, which must be in a single-threaded apartment. MTP can take seconds, and a
//! device that is unplugged while it is read fails the call rather than panicking.

use super::item::{display_name, items_in};
use crate::error::{CallError, Named};
use crate::time::unix_ms_saturating;
use std::ffi::{OsStr, OsString};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::IBindCtx;
use windows::Win32::System::SystemServices::{SFGAO_FOLDER, SFGAO_STREAM};
use windows::Win32::UI::Shell::{
    FOLDERID_ComputerFolder, IShellItem, IShellItem2, KF_FLAG_DEFAULT, SHCreateItemFromParsingName,
    SHGetKnownFolderItem, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY,
};
use windows::core::{GUID, HSTRING, Interface as _};

/// `System.Size`.
const SIZE: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xb725_f130_47ef_101a_a5f1_0260_8c9e_ebac),
    pid: 12,
};

/// `System.DateModified`.
const DATE_MODIFIED: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xb725_f130_47ef_101a_a5f1_0260_8c9e_ebac),
    pid: 14,
};

/// `System.Capacity`.
const CAPACITY: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x49cd_1f76_5626_4b17_a4e8_18b4_aa1a_2213),
    pid: 3,
};

/// `System.FreeSpace`.
const FREE_SPACE: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x49cd_1f76_5626_4b17_a4e8_18b4_aa1a_2213),
    pid: 4,
};

/// WPD's class, which a phone's parsing name carries.
const WPD: &str = "6ac27878-a6fa-4155-ba85-f98f491d4f33";

/// A portable device as This PC lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableDevice {
    /// The shell parsing name Windows gives the device.
    pub parsing_name: String,
    /// The name File Explorer shows.
    pub name: String,
    /// Bytes on the device, 0 when it does not say.
    pub total: u64,
    /// Bytes free, 0 when it does not say.
    pub free: u64,
}

/// One item in a folder of a portable device, or the device's storage roots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableEntry {
    /// The display name.
    pub name: OsString,
    /// Whether it is a folder.
    pub dir: bool,
    /// Bytes. 0 for a folder, or when the device does not say.
    pub size: u64,
    /// Last write, milliseconds since 1970, or 0.
    pub modified: i64,
}

/// What a stored path names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableItem {
    /// The display name.
    pub name: String,
    /// Whether it is a folder.
    pub dir: bool,
}

/// The portable devices under This PC. Media servers (`uuid:`) and items that have a path on a disk are left out.
///
/// # Errors
///
/// When the shell cannot list This PC, as on a thread without COM.
pub fn devices() -> Result<Vec<PortableDevice>, CallError> {
    let computer = computer()?;
    let mut found = Vec::new();
    for item in items_in(&computer)? {
        if let Some(device) = device_of(&item) {
            found.push(device);
        }
    }
    Ok(found)
}

/// The name Windows gives This PC, such as "Dieser PC".
#[must_use]
pub fn this_pc_name() -> Option<String> {
    let computer = computer().ok()?;
    display_name(&computer, SIGDN_NORMALDISPLAY).map(|name| shown_text(&name))
}

/// The items in the folder that `device` and `names` name. `names` starts with the device's display name.
///
/// # Errors
///
/// When the shell cannot find or list the folder.
pub fn list(device: &str, names: &[String]) -> Result<Vec<PortableEntry>, CallError> {
    let folder = item(device, names)?;
    let mut entries = Vec::new();
    for child in items_in(folder.get())? {
        let Some(name) = display_name(&child, SIGDN_NORMALDISPLAY) else {
            continue;
        };
        entries.push(PortableEntry {
            name,
            dir: is_folder(&child),
            size: size_of(&child),
            modified: modified_of(&child),
        });
    }
    Ok(entries)
}

/// Whether `device` and `names` name a folder or a file, and what it is called.
///
/// # Errors
///
/// When the shell cannot find the item.
pub fn resolve(device: &str, names: &[String]) -> Result<PortableItem, CallError> {
    let found = item(device, names)?;
    let name = names
        .last()
        .cloned()
        .or_else(|| display_name(found.get(), SIGDN_NORMALDISPLAY).map(|name| shown_text(&name)))
        .unwrap_or_default();
    Ok(PortableItem {
        name,
        dir: is_folder(found.get()),
    })
}

/// The shell item that `device` and `names` name, for a copy, a delete or an icon.
///
/// # Errors
///
/// When the shell cannot find the item. A raw parsing name is tried first; when that fails, the names are walked from
/// the device.
pub fn item(device: &str, names: &[String]) -> Result<super::ShellItem, CallError> {
    if names.len() <= 1
        && let Ok(found) = super::ShellItem::from_path(std::path::Path::new(device))
    {
        return Ok(found);
    }
    let mut parsing = device.to_string();
    for name in names.iter().skip(1) {
        parsing.push('\\');
        parsing.push_str(name);
    }
    if let Ok(found) = from_parsing(&parsing) {
        return Ok(found);
    }
    walk(device, names)
}

/// The items This PC shows under the names in `names`, starting with a device. Gives the device's parsing name, the
/// names as found, and whether the last one is a folder.
///
/// # Errors
///
/// When This PC has no such device, or a name under it is missing.
pub fn walk_names(names: &[String]) -> Result<(String, Vec<String>, bool), CallError> {
    let Some(device_name) = names.first() else {
        return Err(CallError::last("portable walk"));
    };
    let device = devices()?
        .into_iter()
        .find(|device| device.name.eq_ignore_ascii_case(device_name))
        .ok_or_else(|| CallError::last("portable device"))?;
    let mut found_names = vec![device.name.clone()];
    let mut current = item(&device.parsing_name, &found_names)?;
    for name in names.iter().skip(1) {
        let mut found = None;
        for child in items_in(current.get())? {
            if display_name(&child, SIGDN_NORMALDISPLAY)
                .is_some_and(|shown| shown_text(&shown).eq_ignore_ascii_case(name))
            {
                let shown =
                    display_name(&child, SIGDN_NORMALDISPLAY).map_or_else(|| name.clone(), |shown| shown_text(&shown));
                found = Some((super::ShellItem::from_com(child), shown));
                break;
            }
        }
        let (next, shown) = found.ok_or_else(|| CallError::last("portable walk"))?;
        found_names.push(shown);
        current = next;
    }
    Ok((device.parsing_name, found_names, is_folder(current.get())))
}

/// This PC.
///
/// # Errors
///
/// When the shell cannot open This PC.
fn computer() -> Result<IShellItem, CallError> {
    // SAFETY: the folder's ID goes by reference and lives through the call, and no access token is passed.
    unsafe { SHGetKnownFolderItem(&FOLDERID_ComputerFolder, KF_FLAG_DEFAULT, None) }.named("SHGetKnownFolderItem")
}

/// The device `item` is, when it is a portable device.
fn device_of(item: &IShellItem) -> Option<PortableDevice> {
    if path_on_disk(item) || !is_folder(item) {
        return None;
    }
    let parsing = shown_text(&display_name(item, SIGDN_DESKTOPABSOLUTEPARSING)?);
    if !is_portable(&parsing) {
        return None;
    }
    let name = shown_text(&display_name(item, SIGDN_NORMALDISPLAY)?);
    Some(PortableDevice {
        parsing_name: parsing,
        name,
        total: uint_of(item, &CAPACITY).max(uint_of(item, &SIZE)),
        free: uint_of(item, &FREE_SPACE),
    })
}

/// A display name or parsing name as text. Shell names are text to show and to walk by.
#[expect(clippy::disallowed_methods, reason = "a shell display name is text to show")]
fn shown_text(name: &OsStr) -> String {
    name.to_string_lossy().into_owned()
}

/// A WPD device, and not a media server or a shell folder under This PC.
///
/// This PC's absolute parsing names start with `::{20D04FE0-…}\`, so a leading `::` is not a reason to leave the item out.
fn is_portable(parsing: &str) -> bool {
    let lower = parsing.to_ascii_lowercase();
    if lower.starts_with("uuid:") || lower.contains("\\uuid:") {
        return false;
    }
    lower.contains(WPD) || lower.contains("usb#") || lower.contains("wpdbusenum") || lower.contains("swd#wpdbusenum")
}

fn path_on_disk(item: &IShellItem) -> bool {
    display_name(item, SIGDN_FILESYSPATH).is_some()
}

fn is_folder(item: &IShellItem) -> bool {
    let asked = SFGAO_FOLDER | SFGAO_STREAM;
    // SAFETY: a method of a live item, with flags by value.
    unsafe { item.GetAttributes(asked) }.is_ok_and(|has| has & asked == SFGAO_FOLDER)
}

fn size_of(item: &IShellItem) -> u64 {
    uint_of(item, &SIZE)
}

fn modified_of(item: &IShellItem) -> i64 {
    let Ok(item) = item.cast::<IShellItem2>() else {
        return 0;
    };
    // SAFETY: a method of a live item, with the key by reference.
    let Ok(time) = (unsafe { item.GetFileTime(&DATE_MODIFIED) }) else {
        return 0;
    };
    let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    unix_ms_saturating(ticks)
}

fn uint_of(item: &IShellItem, key: &PROPERTYKEY) -> u64 {
    let Ok(item) = item.cast::<IShellItem2>() else {
        return 0;
    };
    // SAFETY: a method of a live item, with the key by reference.
    unsafe { item.GetUInt64(key) }.unwrap_or(0)
}

/// The shell item a stored path names (`shell:mtp:…`), for a copy, an icon or a drag.
///
/// # Errors
///
/// When `stored` is not a stored path, or the shell cannot find the item.
pub fn item_stored(stored: &str) -> Result<super::ShellItem, CallError> {
    let Some((device, names)) = stored_parts(stored) else {
        return Err(CallError::last("portable item"));
    };
    item(&device, &names)
}

/// The device and display names of a stored path. `None` when it is not one.
fn stored_parts(stored: &str) -> Option<(String, Vec<String>)> {
    let rest = stored.get("shell:mtp:".len()..).filter(|_| {
        stored
            .get(.."shell:mtp:".len())
            .is_some_and(|start| start.eq_ignore_ascii_case("shell:mtp:"))
    })?;
    let mut pieces = rest.split('/');
    let device = decode_piece(pieces.next()?)?;
    if device.is_empty() {
        return None;
    }
    let mut names = Vec::new();
    for piece in pieces {
        names.push(decode_piece(piece)?);
    }
    Some((device, names))
}

fn decode_piece(piece: &str) -> Option<String> {
    if piece.is_empty() {
        return None;
    }
    let mut bytes = Vec::with_capacity(piece.len());
    let raw = piece.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' {
            let hi = *raw.get(i + 1)?;
            let lo = *raw.get(i + 2)?;
            bytes.push((from_hex(hi)? << 4) | from_hex(lo)?);
            i += 3;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8(bytes).ok()
}

fn from_hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The shell item a parsing name names.
///
/// # Errors
///
/// When the shell cannot make an item of `parsing`.
fn from_parsing(parsing: &str) -> Result<super::ShellItem, CallError> {
    // SAFETY: the name lives until the call returns, and no bind context is passed.
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(parsing), None::<&IBindCtx>) }
        .map(super::ShellItem::from_com)
        .named("SHCreateItemFromParsingName")
}

/// Walks from the device by display name, which is how a child is found when its parsing name does not parse.
///
/// # Errors
///
/// When the device or a name under it cannot be found.
fn walk(device: &str, names: &[String]) -> Result<super::ShellItem, CallError> {
    let mut current = from_parsing(device)?;
    for name in names.iter().skip(1) {
        let mut found = None;
        for child in items_in(current.get())? {
            if display_name(&child, SIGDN_NORMALDISPLAY).is_some_and(|shown| shown.eq_ignore_ascii_case(name)) {
                found = Some(super::ShellItem::from_com(child));
                break;
            }
        }
        current = found.ok_or_else(|| CallError::last("portable walk"))?;
    }
    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::com::Sta;
    use crate::shell::ShellItem;
    use crate::shell::copy_engine::{CopyEngine, Flags};

    #[test]
    fn a_phone_under_this_pc_is_portable_when_its_parsing_name_starts_with_the_folder() {
        let phone = r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\\?\usb#vid_2717&pid_ff48&mi_00#7&224c061d&0&0000#{6ac27878-a6fa-4155-ba85-f98f491d4f33}";
        assert!(is_portable(phone), "{phone}");
        assert!(is_portable(
            r"\\?\usb#vid_2717&pid_ff48#serial#{6ac27878-a6fa-4155-ba85-f98f491d4f33}"
        ));
        assert!(!is_portable(
            r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\uuid:fa095ecc-e13e-40e7-8e6c-3C3712CE5A07"
        ));
        assert!(!is_portable(r"C:\"));
    }

    #[test]
    fn this_pc_lists_without_a_disk_path_for_a_phone() {
        let _apartment = Sta::enter().expect("the test thread enters an apartment");
        let computer = computer().expect("This PC opens");
        let listed = devices().expect("This PC is listed");
        for item in items_in(&computer).expect("This PC lists") {
            let Some(parsing) = display_name(&item, SIGDN_DESKTOPABSOLUTEPARSING).map(|name| shown_text(&name)) else {
                continue;
            };
            if !is_portable(&parsing) || path_on_disk(&item) || !is_folder(&item) {
                continue;
            }
            assert!(
                listed.iter().any(|device| device.parsing_name == parsing),
                "This PC shows a portable device that Glint left out: {parsing}"
            );
        }
        for device in &listed {
            assert_ne!(device.name, "");
            assert!(is_portable(&device.parsing_name), "{}", device.parsing_name);
        }
        assert!(this_pc_name().is_some_and(|name| !name.is_empty()));
    }

    #[test]
    fn a_connected_phone_lists_the_folders_under_its_storage() {
        let _apartment = Sta::enter().expect("the test thread enters an apartment");
        let listed = devices().expect("This PC is listed");
        let Some(phone) = listed.iter().find(|device| device.name.contains("POCO")) else {
            return;
        };
        let roots = list(&phone.parsing_name, std::slice::from_ref(&phone.name)).expect("the phone lists its storage");
        assert!(!roots.is_empty(), "the phone shows at least one storage");
        let storage = roots.iter().find(|item| item.dir).expect("a storage folder");
        let storage_name = shown_text(&storage.name);
        let inside = list(&phone.parsing_name, &[phone.name.clone(), storage_name.clone()]).expect("the storage lists");
        assert!(
            inside.iter().any(|item| item.dir),
            "the storage has folders: {:?}",
            inside.iter().map(|item| item.name.clone()).collect::<Vec<_>>()
        );
        let walked = walk_names(&[phone.name.clone(), storage_name]).expect("the display path walks from This PC");
        assert!(walked.2, "the storage is a folder");
    }

    #[test]
    fn a_file_copies_onto_the_phone_and_back_and_the_copy_deletes() {
        let _apartment = Sta::enter().expect("the test thread enters an apartment");
        let listed = devices().expect("This PC is listed");
        let Some(phone) = listed.iter().find(|device| device.name.contains("POCO")) else {
            return;
        };
        let roots = list(&phone.parsing_name, std::slice::from_ref(&phone.name)).expect("the phone lists its storage");
        let storage = roots.iter().find(|item| item.dir).expect("a storage folder");
        let storage_name = shown_text(&storage.name);
        let folder = item(&phone.parsing_name, &[phone.name.clone(), storage_name.clone()]).expect("the storage opens");
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let name = format!("glint-phone-check-{stamp}.txt");
        let local = std::env::temp_dir().join(&name);
        std::fs::write(&local, b"glint phone check").expect("the test file is written");
        let back = std::env::temp_dir().join(format!("glint-phone-back-{stamp}.txt"));
        let on_phone = {
            let engine = CopyEngine::new(None).expect("the copy engine starts");
            engine.set_flags(Flags::NO_CONFIRMATION).expect("the flags");
            let source = ShellItem::from_path(&local).expect("the test file is a shell item");
            engine
                .copy_item(&source, &folder, Some(OsStr::new(&name)))
                .expect("the copy onto the phone is queued");
            engine.perform().expect("the copy onto the phone runs");
            item(
                &phone.parsing_name,
                &[phone.name.clone(), storage_name.clone(), name.clone()],
            )
            .expect("the copy is on the phone")
        };
        {
            let engine = CopyEngine::new(None).expect("the copy engine starts");
            engine.set_flags(Flags::NO_CONFIRMATION).expect("the flags");
            let dest = ShellItem::from_path(std::env::temp_dir().as_path()).expect("temp is a folder");
            engine
                .copy_item(&on_phone, &dest, Some(back.file_name().expect("a file name")))
                .expect("the copy off the phone is queued");
            engine.perform().expect("the copy off the phone runs");
        }
        assert_eq!(std::fs::read(&back).expect("the file came back"), b"glint phone check");
        {
            let engine = CopyEngine::new(None).expect("the copy engine starts");
            engine.set_flags(Flags::NO_CONFIRMATION).expect("the flags");
            engine.delete_item(&on_phone).expect("the delete is queued");
            engine.perform().expect("the delete runs");
        }
        assert!(
            item(&phone.parsing_name, &[phone.name.clone(), storage_name, name],).is_err(),
            "the test file is gone from the phone"
        );
        let _ = std::fs::remove_file(&local);
        let _ = std::fs::remove_file(&back);
    }
}
