//! Headless tests of a phone under This PC: the fake disk holds the phone's folders, and nothing asks Windows.

use super::fake::*;
use super::*;
use crate::testing;
use glint_model::entries::FileEntry;
use glint_model::location::Location;
use glint_model::paths::into_text;
use glint_model::shell_path;
use gpui_kit::{Entity, TestAppContext};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

const DEVICE_NAME: &str = "POCO X8 Pro Max";
const STORAGE_NAME: &str = "Interner gemeinsamer Speicher";
const PARSING: &str = r"\\?\usb#vid_2717&pid_ff48#serial#{6ac27878-a6fa-4155-ba85-f98f491d4f33}";

struct Harness {
    explorer: Entity<Explorer>,
    disk: FakeDisk,
    events: Rc<RefCell<Vec<ExplorerEvent>>>,
}

impl ExplorerRig for Harness {
    fn explorer(&self) -> &Entity<Explorer> {
        &self.explorer
    }
}

impl GoSettles for Harness {}

impl EventRig for Harness {
    fn event_log(&self) -> &Rc<RefCell<Vec<ExplorerEvent>>> {
        &self.events
    }
}

fn harness(cx: &mut TestAppContext) -> Harness {
    let (explorer, disk, events) = explorer_on_disk(cx);
    Harness { explorer, disk, events }
}

/// A folder or a file on the phone, with the stored path a listing gives it.
fn item(parent: &str, name: &str, dir: bool) -> FileEntry {
    let path = shell_path::join(parent, name).expect("a name in a phone folder");
    let mut entry = if dir {
        folder(parent, name)
    } else {
        file(parent, name, 12, 3)
    };
    entry.path = path.into();
    entry
}

/// The POCO with its storage and Pictures, and `C:\a` with a file to copy onto the phone.
fn phone_disk(disk: &FakeDisk) -> (String, String, String) {
    let device = shell_path::identity(PARSING, &[DEVICE_NAME]);
    let storage = shell_path::join(&device, STORAGE_NAME).expect("storage");
    let pictures = shell_path::join(&storage, "Pictures").expect("pictures");
    disk.set_phones(vec![Phone {
        path: device.clone(),
        name: DEVICE_NAME.into(),
        total: 64,
        free: 32,
    }]);
    disk.folder(&device, vec![item(&device, STORAGE_NAME, true)]);
    disk.folder(
        &storage,
        vec![item(&storage, "Pictures", true), item(&storage, "note.txt", false)],
    );
    disk.folder(&pictures, vec![item(&pictures, "photo.jpg", false)]);
    disk.folder("C:\\", vec![folder("C:\\", "a")]);
    disk.folder("C:\\a", vec![file("C:\\a", "from-pc.txt", 4, 1)]);
    (device, storage, pictures)
}

/// Types `text` in the address bar and waits for the folder it names. Whether it opened.
fn typed(cx: &mut TestAppContext, h: &Harness, text: &str) -> bool {
    let task = h.explorer.update(cx, |e, cx| e.go_to(text, cx));
    let opened = cx.foreground_executor().block_test(task);
    cx.run_until_parked();
    opened
}

#[gpui_kit::test]
fn a_phone_under_this_pc_lists_its_folders_and_files(cx: &mut TestAppContext) {
    let _guard = testing::lock();
    let h = harness(cx);
    let (device, storage, _) = phone_disk(&h.disk);
    h.run(cx, |e, cx| e.refresh_drives(cx).detach());
    assert_eq!(h.read(cx, |e| e.phones().len()), 1);
    assert_eq!(h.read(cx, |e| e.phones()[0].name.clone()), DEVICE_NAME);

    assert!(h.go(cx, &device));
    assert_eq!(h.path(cx), device);
    assert_eq!(h.names(cx), [STORAGE_NAME]);

    assert!(h.go(cx, &storage));
    assert_eq!(h.names(cx), ["Pictures", "note.txt"]);
    assert!(
        h.disk
            .listed()
            .iter()
            .all(|path| shell_path::is_shell_path(path) || path.starts_with("C:")),
        "listing a phone folder does not ask for a disk path of the phone: {:?}",
        h.disk.listed()
    );
}

#[gpui_kit::test]
fn a_this_pc_path_opens_the_phone_in_english_and_in_german(cx: &mut TestAppContext) {
    let _guard = testing::lock();
    let h = harness(cx);
    let (_, storage, _) = phone_disk(&h.disk);
    assert!(typed(cx, &h, "This PC"));
    assert!(typed(cx, &h, &format!(r"Dieser PC\{DEVICE_NAME}\{STORAGE_NAME}")));
    assert_eq!(h.path(cx), storage);
    assert!(typed(cx, &h, &format!(r"This PC\{DEVICE_NAME}")));
    assert_eq!(
        h.read(cx, |e| e.current_location().base_name().into_owned()),
        DEVICE_NAME
    );
    assert!(typed(
        cx,
        &h,
        &format!(r"This PC\{DEVICE_NAME}\{STORAGE_NAME}\note.txt")
    ));
    assert_eq!(h.path(cx), storage);
    assert_eq!(h.selected(cx), ["note.txt"]);
}

#[gpui_kit::test]
fn files_copy_off_the_phone_and_onto_it_and_a_delete_goes_for_good(cx: &mut TestAppContext) {
    let _guard = testing::lock();
    let h = harness(cx);
    let (_, storage, _) = phone_disk(&h.disk);
    assert!(h.go(cx, &storage));

    let note = shell_path::join(&storage, "note.txt").expect("note");
    h.disk.set_clipboard(&[note.as_str()], ClipboardMode::Copy);
    assert!(h.go(cx, "C:\\a"));
    h.task(cx, |e, cx| e.paste(None, cx));
    assert!(h.disk.exists("C:\\a\\note.txt"), "a file copies off the phone");
    assert!(matches!(
        h.disk.ops().last(),
        Some(FileOp::Copy { dest, .. }) if dest == Path::new("C:\\a")
    ));

    h.disk.set_clipboard(&["C:\\a\\from-pc.txt"], ClipboardMode::Copy);
    assert!(h.go(cx, &storage));
    h.task(cx, |e, cx| e.paste(None, cx));
    let copied = shell_path::join(&storage, "from-pc.txt").expect("copy");
    assert!(h.disk.exists(&copied), "a file copies onto the phone");
    assert!(h.disk.queued().is_empty(), "the copy queue needs a path on a disk");

    h.task(cx, |e, cx| {
        e.delete_paths(vec![copied.clone().into()], Deleting::ToRecycleBin, None, cx)
    });
    assert!(!h.disk.exists(&copied));
    assert!(
        h.disk.bin_names().is_empty(),
        "a phone has no Recycle Bin: {:?}",
        h.disk.bin_names()
    );
    assert!(matches!(
        h.disk.ops().last(),
        Some(FileOp::Delete {
            how: Deleting::ForGood,
            ..
        })
    ));
}

#[gpui_kit::test]
fn a_folder_can_be_made_and_renamed_on_the_phone(cx: &mut TestAppContext) {
    let _guard = testing::lock();
    let h = harness(cx);
    let (_, storage, _) = phone_disk(&h.disk);
    assert!(h.go(cx, &storage));
    h.task(cx, |e, cx| e.new_item(NewItem::Folder, cx));
    assert!(h.disk.names(&storage).iter().any(|name| name == "New folder"));
    let made = shell_path::join(&storage, "New folder").expect("new folder");
    assert!(h.disk.exists(&made), "a new folder keeps the stored phone path");
    assert!(h.task(cx, |e, cx| e.commit_rename("Shots", cx)));
    assert!(h.disk.names(&storage).iter().any(|name| name == "Shots"));
    let shots = shell_path::join(&storage, "Shots").expect("shots");
    assert!(h.disk.exists(&shots));
}

#[gpui_kit::test]
fn a_phone_that_goes_leaves_the_tab_on_this_pc(cx: &mut TestAppContext) {
    let _guard = testing::lock();
    let h = harness(cx);
    let (device, storage, _) = phone_disk(&h.disk);
    h.run(cx, |e, cx| e.refresh_drives(cx).detach());
    assert!(h.go(cx, &storage));
    h.disk.set_phones(Vec::new());
    h.run(cx, |e, cx| e.refresh_drives(cx).detach());
    assert_eq!(h.path(cx), "");
    assert!(h.read(cx, |e| e.phones().is_empty()));
    let _ = device;
}

#[gpui_kit::test]
fn a_phone_folder_is_not_watched_or_flattened(cx: &mut TestAppContext) {
    let _guard = testing::lock();
    let h = harness(cx);
    let (_, storage, _) = phone_disk(&h.disk);
    assert!(h.go(cx, &storage));
    assert!(
        h.disk
            .watched()
            .iter()
            .all(|path| !shell_path::is_shell_path(&into_text(path)))
    );
    let tab = h.read(cx, Explorer::active_tab_id);
    assert!(!h.read(cx, |e| e.can_flatten(tab)));
    assert!(h.read(cx, |e| e.current_location().is_shell()));
    assert!(matches!(Location::parse(&storage), Location::Shell(_)));
}
