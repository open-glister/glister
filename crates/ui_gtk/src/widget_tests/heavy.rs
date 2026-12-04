// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Heavy pictures: in the sidebar only while it holds any, it lists the
//! photos worth shrinking largest first, and shrinks only those selected,
//! once confirmed, saying where the originals go; the job shows its
//! progress and stops when asked. Settings → Rescaling stores how.

use std::{rc::Rc, time::Duration};

use gtk::prelude::*;

use super::{
    CTRL, NONE, SHRUNK_FILES, SmallLibrary, choose_in_sidebar, click, descendants, dialog_button,
    generate_items, header_button, header_title, ids_of, label_shown, press_shortcut, run_for,
    shown_timeline, sidebar_count, small_window,
};
use crate::source::{
    HeavyPicture, ItemId, LibraryChange, MediaKind, PhotoEncoding, PhotoRescaling,
};

/// Whether the sidebar shows a row named `name`.
fn sidebar_row_shown(root: &gtk::Widget, name: &str) -> bool {
    descendants::<gtk::ListBoxRow>(root).into_iter().any(|row| {
        row.has_css_class("sidebar-row")
            && row.is_visible()
            && descendants::<gtk::Label>(row.upcast_ref())
                .iter()
                .any(|label| label.label() == name)
    })
}

/// The Rescaling card's toggle labelled `text`: Export has toggles of
/// the same names.
fn mode_toggle(root: &gtk::Widget, text: &str) -> gtk::ToggleButton {
    descendants::<gtk::ToggleButton>(root)
        .into_iter()
        .find(|toggle| {
            toggle.is_drawable()
                && toggle.label().as_deref() == Some(text)
                && toggle.parent().is_some_and(|modes| {
                    descendants::<gtk::ToggleButton>(&modes)
                        .iter()
                        .any(|other| other.label().as_deref() == Some("JPEG XL lossless"))
                })
        })
        .expect(text)
}

/// Three photos of `library`, out of the timeline's order, made heavy
/// with 30, 20 and 10 MB files: largest first.
fn three_heavy(library: &SmallLibrary) -> Vec<ItemId> {
    let photos: Vec<ItemId> = library
        .items
        .iter()
        .filter(|item| item.kind == MediaKind::Photo && !item.hidden)
        .map(|item| item.id)
        .collect();
    let chosen = vec![photos[6], photos[1], photos[4]];
    library.heavy.replace(
        chosen
            .iter()
            .zip([30_000_000, 20_000_000, 10_000_000])
            .map(|(&id, size)| HeavyPicture {
                id,
                size,
                saving: size / 2,
            })
            .collect(),
    );
    chosen
}

#[gtk::test]
fn heavy_pictures_is_in_the_sidebar_only_while_it_holds_any() {
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    let (window, root) = small_window(Rc::clone(&library));
    run_for(Duration::from_millis(100));
    assert!(!sidebar_row_shown(&root, "Heavy pictures"));
    assert!(sidebar_row_shown(&root, "Photos"));
    window.close();
    run_for(Duration::from_millis(50));

    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    three_heavy(&library);
    let (window, root) = small_window(Rc::clone(&library));
    run_for(Duration::from_millis(100));
    assert!(sidebar_row_shown(&root, "Heavy pictures"));
    assert_eq!(sidebar_count(&root, "Heavy pictures"), "3");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn heavy_pictures_shrinks_only_those_selected_once_confirmed() {
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    let heavy = three_heavy(&library);
    let (window, root) = small_window(Rc::clone(&library));
    run_for(Duration::from_millis(100));

    // Shrink is offered in Heavy pictures only.
    assert!(press_shortcut(&window, "<Control>a"));
    assert!(header_button(&root, "Shrink…").is_none());

    choose_in_sidebar(&root, "Heavy pictures");
    assert_eq!(header_title(&root), "Heavy pictures");
    let view = shown_timeline(&root);
    assert_eq!(ids_of(&view), heavy, "largest first");

    // The two largest are selected; the confirmation says how many, the
    // saving expected, and where the originals go. Cancel shrinks none.
    click(&view, 0, NONE);
    click(&view, 1, CTRL);
    let selected = view.selected_items();
    let (message, detail) = crate::main_window::shrink_confirmation(&selected, 25_000_000);
    assert_eq!(message, "Shrink 2 photos?");
    assert!(detail.contains("The originals go to the Trash and can be restored for 30 days."));
    assert!(detail.contains(&crate::format::file_size(25_000_000)));
    header_button(&root, "Shrink…")
        .expect("Shrink")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    let (dialog, cancel) = dialog_button(&message, "Cancel");
    assert!(label_shown(dialog.upcast_ref(), &detail));
    cancel.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(library.shrinks.borrow().is_empty());

    // Confirmed, it runs in the background, its progress in the header,
    // and cannot be asked for twice.
    let (open_gate, gate) = async_channel::bounded(1);
    library.shrink_gate.replace(Some(gate));
    header_button(&root, "Shrink…")
        .expect("Shrink")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    dialog_button(&message, "Shrink").1.emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(*library.shrinks.borrow(), [vec![heavy[0], heavy[1]]]);
    let bar = descendants::<gtk::ProgressBar>(&root)
        .into_iter()
        .find(|bar| bar.is_drawable())
        .expect("the progress");
    assert_eq!(bar.text().as_deref(), Some("0 of 2"));
    assert!(header_button(&root, "Shrink…").is_none_or(|button| !button.is_sensitive()));

    open_gate.send_blocking(()).expect("gate");
    run_for(Duration::from_millis(200));
    assert!(!bar.is_drawable());
    assert_eq!(ids_of(&shown_timeline(&root)), [heavy[2]]);
    assert_eq!(sidebar_count(&root, "Heavy pictures"), "1");
    assert!(label_shown(
        &root,
        &format!(
            "Shrank 2 photos, saving {}.",
            crate::format::file_size(25_000_000)
        )
    ));

    // Undo puts the originals back.
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    let files = vec![
        ItemId(SHRUNK_FILES + heavy[0].0),
        ItemId(SHRUNK_FILES + heavy[1].0),
    ];
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::PutBack(files))
    );
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn stopped_shrinking_keeps_the_photos_and_says_so() {
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    let heavy = three_heavy(&library);
    let (window, root) = small_window(Rc::clone(&library));
    run_for(Duration::from_millis(100));
    choose_in_sidebar(&root, "Heavy pictures");
    let view = shown_timeline(&root);
    click(&view, 2, NONE);
    let (open_gate, gate) = async_channel::bounded(1);
    library.shrink_gate.replace(Some(gate));
    header_button(&root, "Shrink…")
        .expect("Shrink")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    dialog_button("Shrink 1 photo?", "Shrink").1.emit_clicked();
    run_for(Duration::from_millis(100));

    let stop = header_button(&root, "Stop").expect("Stop");
    assert!(stop.is_drawable());
    stop.emit_clicked();
    open_gate.send_blocking(()).expect("gate");
    run_for(Duration::from_millis(200));
    assert!(label_shown(
        &root,
        "No photo was shrunk. Stopped before the rest."
    ));
    assert_eq!(ids_of(&shown_timeline(&root)), heavy);
    assert_eq!(*library.shrinks.borrow(), [vec![heavy[2]]]);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn rescaling_settings_are_stored_and_shown() {
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    library.photo_rescaling.set(PhotoRescaling {
        encoding: PhotoEncoding::Jpeg,
        long_edge: 3072,
    });
    let (window, root) = small_window(Rc::clone(&library));
    WidgetExt::activate_action(&window, "win.settings", None).expect("settings");
    run_for(Duration::from_millis(100));

    // What was stored shows.
    let jpeg = mode_toggle(&root, "JPEG");
    assert!(jpeg.is_active());
    let scale = descendants::<gtk::Scale>(&root)
        .into_iter()
        .find(|scale| scale.is_drawable() && scale.adjustment().upper() == 8192.0)
        .expect("the long edge");
    assert_eq!(scale.value(), 3072.0);
    assert!(scale.is_sensitive());
    assert!(label_shown(&root, "3,072 px"));

    // A mode is stored at once; the slider by 256 pixels, once it rests.
    mode_toggle(&root, "JPEG XL").set_active(true);
    run_for(Duration::from_millis(50));
    assert_eq!(
        library.photo_rescaling.get().encoding,
        PhotoEncoding::JpegXl
    );
    assert!(!jpeg.is_active());
    scale.set_value(5000.0);
    assert_eq!(scale.value(), 5120.0);
    assert_eq!(library.photo_rescaling.get().long_edge, 3072, "not yet");
    run_for(Duration::from_millis(500));
    assert_eq!(
        library.photo_rescaling.get(),
        PhotoRescaling {
            encoding: PhotoEncoding::JpegXl,
            long_edge: 5120,
        }
    );

    // Lossless never downscales: the slider does not apply.
    mode_toggle(&root, "JPEG XL lossless").set_active(true);
    run_for(Duration::from_millis(50));
    assert_eq!(
        library.photo_rescaling.get().encoding,
        PhotoEncoding::JpegXlLossless
    );
    assert!(!scale.is_sensitive());
    window.close();
    run_for(Duration::from_millis(50));
}
