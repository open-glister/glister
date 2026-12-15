// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A device import as the window runs it, over the library store, from
//! devices a fake list gives: no real device is ever listed or read here.
//! Their rows come and go in the sidebar; one opens the import of the
//! device's DCIM folder, read through its URI as a phone's is; with the
//! deletion asked for and confirmed, only the files copied and verified
//! leave the device.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use glister_app::source::StoreSource;
use glister_library_store::LibraryStore;
use glister_media::{
    ThumbnailCache,
    metadata::{CaptureModes, ImageFormat, Orientation, PhotoMetadata},
    synthetic,
};
use glister_ui_gtk::{
    device_source::{Device, DeviceId, DeviceKind, DeviceSource},
    source::{LibrarySource, LocalFuture},
};
use gtk::{gio, glib, prelude::*};

/// Runs the main loop until `done` holds, or panics after `limit`.
fn run_until(limit: Duration, what: &str, mut done: impl FnMut() -> bool) {
    let context = glib::MainContext::default();
    let deadline = Instant::now() + limit;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        context.iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn descendants<T: IsA<gtk::Widget>>(root: &gtk::Widget) -> Vec<T> {
    let mut found = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(widget) = stack.pop() {
        if let Ok(widget) = widget.clone().downcast::<T>() {
            found.push(widget);
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            child = current.next_sibling();
            stack.push(current);
        }
    }
    found
}

/// The shown label that starts with `start`.
fn label_starting(root: &gtk::Widget, start: &str) -> Option<gtk::Label> {
    descendants::<gtk::Label>(root)
        .into_iter()
        .find(|label| label.is_drawable() && label.label().starts_with(start))
}

fn button(root: &gtk::Widget, text: &str) -> Option<gtk::Button> {
    descendants::<gtk::Button>(root)
        .into_iter()
        .find(|button| button.is_drawable() && button.label().as_deref() == Some(text))
}

/// The button that imports both new photos, all of them, if shown.
fn import_all(root: &gtk::Widget) -> Option<gtk::Button> {
    descendants::<gtk::Button>(root).into_iter().find(|button| {
        button.is_drawable()
            && button
                .label()
                .is_some_and(|label| label.starts_with("Import All (2 photos, "))
    })
}

/// The header's title.
fn title(root: &gtk::Widget) -> String {
    descendants::<gtk::Label>(root)
        .into_iter()
        .find(|label| label.has_css_class("header-title"))
        .expect("the header's title")
        .label()
        .to_string()
}

/// The sidebar row named `name`, if shown.
fn sidebar_row(root: &gtk::Widget, name: &str) -> Option<gtk::ListBoxRow> {
    descendants::<gtk::ListBoxRow>(root)
        .into_iter()
        .find(|row| {
            row.is_drawable()
                && descendants::<gtk::Label>(row.upcast_ref())
                    .iter()
                    .any(|label| label.label() == name)
        })
}

/// Activates the sidebar row named `name`, as a click does.
fn choose(root: &gtk::Widget, name: &str) {
    let row = sidebar_row(root, name).expect("the row");
    let list = row.parent().and_downcast::<gtk::ListBox>().expect("list");
    list.emit_by_name::<()>("row-activated", &[&row]);
}

/// The dialog showing `message`, and its button `answer`.
fn dialog_button(message: &str, answer: &str) -> gtk::Button {
    let dialog = gtk::Window::list_toplevels()
        .into_iter()
        .find(|window| label_starting(window, message).is_some())
        .expect("the dialog");
    button(&dialog, answer).expect("the answer")
}

/// A small JPEG of one grey `shade`, without a capture time.
fn write_photo(path: &Path, shade: u8) {
    let metadata = PhotoMetadata {
        format: ImageFormat::Jpeg,
        width: 64,
        height: 48,
        orientation: Orientation::Normal,
        captured: None,
        camera_make: None,
        camera_model: None,
        lens: None,
        f_number: None,
        exposure_time: None,
        iso: None,
        focal_length_mm: None,
        focal_length_35mm: None,
        gps: None,
        title: None,
        comment: None,
        image_description: None,
        capture_modes: CaptureModes::default(),
    };
    let jpeg = synthetic::jpeg(&vec![shade; 64 * 48 * 3], 64, 48, &metadata, None).expect("jpeg");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("folders");
    std::fs::write(path, jpeg).expect("write the photo");
}

/// Every file under `folder`, by its path in it.
fn files(folder: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(current) = folders.pop() {
        for entry in std::fs::read_dir(current).expect("read the folder") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let relative = path.strip_prefix(folder).expect("inside");
                files.push(relative.to_string_lossy().into_owned());
            }
        }
    }
    files.sort();
    files
}

/// Devices a test connects and removes, each a folder.
#[derive(Default)]
struct FakeDevices {
    connected: RefCell<Vec<(Device, PathBuf)>>,
    changed: RefCell<Vec<Box<dyn Fn()>>>,
    opened: Cell<usize>,
    ejected: RefCell<Vec<DeviceId>>,
}

impl FakeDevices {
    fn set(&self, devices: Vec<(Device, PathBuf)>) {
        self.connected.replace(devices);
        for changed in self.changed.borrow().iter() {
            changed();
        }
    }
}

impl DeviceSource for FakeDevices {
    fn devices(&self) -> Vec<Device> {
        self.connected
            .borrow()
            .iter()
            .map(|(device, _)| device.clone())
            .collect()
    }

    fn connect_changed(&self, changed: Box<dyn Fn()>) {
        self.changed.borrow_mut().push(changed);
    }

    fn open(&self, device: DeviceId) -> LocalFuture<Result<String, String>> {
        self.opened.set(self.opened.get() + 1);
        let folder = self
            .connected
            .borrow()
            .iter()
            .find(|(connected, _)| connected.id == device)
            .map(|(_, folder)| folder.clone());
        Box::pin(async move {
            let folder = folder.ok_or("gone")?;
            Ok(gio::File::for_path(folder).uri().into())
        })
    }

    /// As a device ejected goes away.
    fn eject(&self, device: DeviceId) -> LocalFuture<Result<(), String>> {
        self.ejected.borrow_mut().push(device);
        let left = self
            .connected
            .borrow()
            .iter()
            .filter(|(connected, _)| connected.id != device)
            .cloned()
            .collect();
        self.set(left);
        Box::pin(std::future::ready(Ok(())))
    }
}

fn device(id: u64, name: &str, kind: DeviceKind) -> Device {
    Device {
        id: DeviceId(id),
        name: name.to_owned(),
        kind,
    }
}

#[gtk::test]
fn a_device_row_imports_its_dcim_and_deletes_only_what_was_verified() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pictures = dir.path().join("Pictures");
    let phone = dir.path().join("phone");
    let card = dir.path().join("card");
    std::fs::create_dir_all(&pictures).expect("library folder");
    std::fs::create_dir_all(&card).expect("card");
    let camera = phone.join("Internal shared storage/DCIM/Camera");
    write_photo(&camera.join("PXL_1.jpg"), 60);
    write_photo(&camera.join("PXL_2.jpg"), 120);
    std::fs::copy(camera.join("PXL_1.jpg"), camera.join("PXL_1 copy.jpg")).expect("a repeat");
    write_photo(
        &phone.join("Internal shared storage/Pictures/meme.jpg"),
        180,
    );

    let database = dir.path().join("library.db");
    let source = Rc::new(StoreSource::open(
        database.clone(),
        ThumbnailCache::new(dir.path().join("cache")),
        Vec::new(),
    ));
    let context = glib::MainContext::default();
    context
        .block_on(source.set_library_folder(pictures.clone()))
        .expect("the library folder");
    let devices = Rc::new(FakeDevices::default());
    devices.set(vec![
        (device(1, "Pixel 9 Pro", DeviceKind::Phone), phone.clone()),
        (device(2, "EOS_DIGITAL", DeviceKind::Drive), card.clone()),
    ]);
    let app = gtk::Application::builder().build();
    app.register(None::<&gio::Cancellable>)
        .expect("register the application");
    let window = glister_ui_gtk::build_window(&app, source.clone(), None, Some(devices.clone()));
    window.set_default_size(1000, 700);
    window.present();
    let root = window.clone().upcast::<gtk::Widget>();

    // Listed once the window is up, then as they come and go.
    run_until(Duration::from_secs(5), "the devices listed", || {
        sidebar_row(&root, "Pixel 9 Pro").is_some()
    });
    assert!(sidebar_row(&root, "EOS_DIGITAL").is_some());
    assert!(sidebar_row(&root, "No device connected").is_none());
    devices.set(vec![(
        device(1, "Pixel 9 Pro", DeviceKind::Phone),
        phone.clone(),
    )]);
    assert!(sidebar_row(&root, "EOS_DIGITAL").is_none());

    // The phone's row reads its DCIM folder.
    choose(&root, "Pixel 9 Pro");
    run_until(Duration::from_secs(10), "the phone read", || {
        import_all(&root).is_some()
    });
    assert_eq!(title(&root), "Pixel 9 Pro (3 photos and videos)");
    let row = sidebar_row(&root, "Pixel 9 Pro").expect("the row");
    assert!(row.is_selected());
    assert_eq!(devices.opened.get(), 1);

    // Left and chosen again, it shows as it was, not read again.
    choose(&root, "Photos");
    run_until(Duration::from_secs(5), "the photos", || !row.is_selected());
    choose(&root, "Pixel 9 Pro");
    assert!(row.is_selected());
    assert_eq!(title(&root), "Pixel 9 Pro (3 photos and videos)");
    run_until(Duration::from_secs(5), "the page shown", || {
        import_all(&root).is_some()
    });
    let settle = Instant::now() + Duration::from_millis(200);
    run_until(Duration::from_secs(5), "a while", || {
        Instant::now() > settle
    });
    assert_eq!(devices.opened.get(), 1, "the phone was read again");
    let delete = descendants::<gtk::CheckButton>(&root)
        .into_iter()
        .find(|check| check.is_drawable())
        .expect("the deletion option");
    assert!(!delete.is_active(), "off by default");
    delete.set_active(true);

    // Cancelled at its confirmation, nothing starts.
    import_all(&root).expect("Import All").emit_clicked();
    run_until(Duration::from_secs(5), "the confirmation", || {
        gtk::Window::list_toplevels()
            .iter()
            .any(|window| label_starting(window, "Delete 2 Files from Pixel 9 Pro?").is_some())
    });
    dialog_button("Delete 2 Files from Pixel 9 Pro?", "Cancel").emit_clicked();
    run_until(Duration::from_secs(5), "the dialog closed", || {
        !gtk::Window::list_toplevels()
            .iter()
            .any(|window| label_starting(window, "Delete 2 Files").is_some())
    });
    assert!(import_all(&root).is_some());
    assert_eq!(files(&pictures), Vec::<String>::new());

    // Confirmed: the two files copied go, every other one stays.
    import_all(&root).expect("Import All").emit_clicked();
    run_until(Duration::from_secs(5), "the confirmation", || {
        gtk::Window::list_toplevels()
            .iter()
            .any(|window| label_starting(window, "Delete 2 Files from Pixel 9 Pro?").is_some())
    });
    dialog_button("Delete 2 Files from Pixel 9 Pro?", "Import and Delete").emit_clicked();
    run_until(Duration::from_secs(30), "the import", || {
        button(&root, "Show Imported").is_some()
    });
    // What it did, in one sentence of the notifications.
    let report = label_starting(&root, "2 photos and videos imported")
        .expect("the report")
        .label();
    for part in ["repeated on the device", "deleted from the device"] {
        assert!(report.contains(part), "{part}: {report}");
    }
    // Of two identical files, the first in the order of names was copied.
    assert_eq!(
        files(&phone),
        [
            "Internal shared storage/DCIM/Camera/PXL_1.jpg",
            "Internal shared storage/Pictures/meme.jpg",
        ]
    );
    assert_eq!(files(&pictures).len(), 2);
    let store = LibraryStore::open(&database).expect("library");
    assert_eq!(store.timeline().expect("the timeline").len(), 2);

    // Its row ejects it, which takes the row away.
    let eject = descendants::<gtk::Button>(row.upcast_ref())
        .into_iter()
        .find(|button| button.tooltip_text().as_deref() == Some("Eject Pixel 9 Pro"))
        .expect("the eject button");
    eject.emit_clicked();
    run_until(Duration::from_secs(5), "the phone ejected", || {
        sidebar_row(&root, "Pixel 9 Pro").is_none()
    });
    assert_eq!(*devices.ejected.borrow(), [DeviceId(1)]);
    assert!(sidebar_row(&root, "No device connected").is_some());
    window.close();
}
