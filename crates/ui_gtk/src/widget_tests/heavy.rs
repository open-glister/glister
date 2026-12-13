// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Heavy pictures and Heavy videos: each in the sidebar only while it
//! holds any, they list the items worth shrinking largest first, and
//! shrink only those selected, once confirmed in the window's card, which
//! says the saving expected, the rescaling and where the originals go;
//! the job, one at a time, shows its progress and stops when asked.
//! Settings → Rescaling stores how.

use std::{rc::Rc, time::Duration};

use gtk::prelude::*;

use super::{
    CTRL, NONE, SHRUNK_FILES, SmallLibrary, button_labelled, choose_in_sidebar, click,
    click_button, descendants, generate_items, header_button, header_title, ids_of, label_shown,
    open_settings, pill_button, pill_says, press_shortcut, run_for, shown_timeline, sidebar_count,
    size_bar, small_window, window_card,
};
use crate::settings_window::Tab;
use crate::source::{
    HeavyItem, ItemId, LibraryChange, MediaKind, PhotoEncoding, PhotoRescaling, TimelineItem,
    VideoCodec, VideoRescaling,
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

/// Asks to shrink the selection, with the header's button: the card that
/// asks first.
fn ask_to_shrink(window: &gtk::ApplicationWindow, root: &gtk::Widget) -> gtk::Widget {
    header_button(root, "Shrink…")
        .expect("Shrink")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    window_card(window).expect("the card")
}

/// What the card's badge says.
fn badge(card: &gtk::Widget) -> String {
    descendants::<gtk::Label>(card)
        .into_iter()
        .find(|label| label.has_css_class("outline-badge") && label.is_drawable())
        .expect("the badge")
        .label()
        .to_string()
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
            .map(|(&id, size)| HeavyItem {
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

    // The header offers Shrink in Heavy pictures only; elsewhere the
    // context menu does, for a heavy picture selected.
    assert!(press_shortcut(&window, "<Control>a"));
    assert!(header_button(&root, "Shrink…").is_none());

    choose_in_sidebar(&root, "Heavy pictures");
    assert_eq!(header_title(&root), "Heavy pictures");
    let view = shown_timeline(&root);
    assert_eq!(ids_of(&view), heavy, "largest first");

    // The two largest are selected; the card says their size and, in the
    // same bar, about what they will take, that lossless keeps their
    // size, and where the originals go. No window opens for it.
    click(&view, 0, NONE);
    click(&view, 1, CTRL);
    let windows = gtk::Window::list_toplevels().len();
    let card = ask_to_shrink(&window, &root);
    assert_eq!(gtk::Window::list_toplevels().len(), windows);
    let size = crate::format::file_size;
    assert!(label_shown(&card, &format!("Now {}", size(50_000_000))));
    // The size expected is written alone; the tooltip says it is a guess.
    assert_eq!(
        size_bar(&card),
        (
            size(25_000_000),
            0.5,
            crate::main_window::shrink_estimate(&size(50_000_000), &size(25_000_000))
        )
    );
    assert_eq!(badge(&card), "no rescaling");
    assert!(label_shown(
        &card,
        "The originals go to the Trash and can be restored for 30 days."
    ));
    // Cancel has the focus, and shrinks none.
    let cancel = button_labelled(&card, "Cancel").expect("Cancel");
    assert!(cancel.has_focus());
    assert!(button_labelled(&card, "Shrink 2 Photos").is_some());
    // A screen reader hears a dialog, named by that button.
    assert!(gtk::test_accessible_has_role(
        &card,
        gtk::AccessibleRole::Dialog
    ));
    assert!(gtk::test_accessible_has_relation(
        &card,
        gtk::AccessibleRelation::LabelledBy
    ));
    cancel.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(window_card(&window).is_none());
    assert!(library.shrinks.borrow().is_empty());

    // Esc closes it too, and nothing under it takes the keys meanwhile.
    ask_to_shrink(&window, &root);
    assert!(!press_shortcut(&window, "Delete"));
    assert!(press_shortcut(&window, "Escape"));
    assert!(window_card(&window).is_none());
    assert_eq!(view.selected_items().len(), 2, "the selection is kept");
    assert!(library.shrinks.borrow().is_empty());

    // Under a mode that downscales, the badge says the long edge, as
    // Settings do: the photos are larger.
    library.photo_rescaling.set(PhotoRescaling {
        encoding: PhotoEncoding::Jpeg,
        long_edge: 3072,
        quality: 90,
    });
    let card = ask_to_shrink(&window, &root);
    assert_eq!(badge(&card), "3,072 px");
    click_button(&card, "Cancel");

    // Confirmed, it runs in the background, its progress in the header,
    // and cannot be asked for twice.
    let (open_gate, gate) = async_channel::bounded(1);
    library.shrink_gate.replace(Some(gate));
    let card = ask_to_shrink(&window, &root);
    click_button(&card, "Shrink 2 Photos");
    assert!(window_card(&window).is_none());
    assert_eq!(*library.shrinks.borrow(), [vec![heavy[0], heavy[1]]]);
    assert!(pill_says(&root, "Shrinking photos: 0 of 2"));
    assert!(header_button(&root, "Shrink…").is_none_or(|button| !button.is_sensitive()));

    open_gate.send_blocking(()).expect("gate");
    run_for(Duration::from_millis(200));
    assert!(!pill_says(&root, "Shrinking videos: 0 of 2"));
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
    let card = ask_to_shrink(&window, &root);
    click_button(&card, "Shrink 1 Photo");

    pill_button(&root, "Cancel").expect("Cancel").emit_clicked();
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
        quality: 90,
    });
    let (window, _) = small_window(Rc::clone(&library));
    let root = open_settings(&window, Tab::HeavyFiles);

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
            quality: 90,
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

/// 20 items, of which three, out of the timeline's order, are videos.
fn with_videos() -> (Vec<TimelineItem>, Vec<ItemId>) {
    let mut items = generate_items(20, 7);
    let visible: Vec<usize> = (0..items.len()).filter(|&at| !items[at].hidden).collect();
    let chosen = [visible[5], visible[2], visible[8]];
    for at in chosen {
        items[at].kind = MediaKind::Video {
            duration: Duration::from_mins(5),
        };
    }
    let ids = chosen.iter().map(|&at| items[at].id).collect();
    (items, ids)
}

/// Makes `videos` heavy in `library`, with 900, 600 and 300 MB files:
/// largest first.
fn heavy_videos(library: &SmallLibrary, videos: &[ItemId]) {
    library.heavy_videos.replace(
        videos
            .iter()
            .zip([900_000_000, 600_000_000, 300_000_000])
            .map(|(&id, size)| HeavyItem {
                id,
                size,
                saving: size / 2,
            })
            .collect(),
    );
}

#[gtk::test]
fn heavy_videos_is_in_the_sidebar_only_while_it_holds_any() {
    let (items, videos) = with_videos();
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) = small_window(Rc::clone(&library));
    run_for(Duration::from_millis(100));
    assert!(!sidebar_row_shown(&root, "Heavy videos"));
    window.close();
    run_for(Duration::from_millis(50));

    let library = Rc::new(SmallLibrary::new(items));
    heavy_videos(&library, &videos);
    let (window, root) = small_window(Rc::clone(&library));
    run_for(Duration::from_millis(100));
    assert!(sidebar_row_shown(&root, "Heavy videos"));
    assert!(!sidebar_row_shown(&root, "Heavy pictures"));
    assert_eq!(sidebar_count(&root, "Heavy videos"), "3");
    choose_in_sidebar(&root, "Heavy videos");
    assert_eq!(header_title(&root), "Heavy videos");
    assert_eq!(ids_of(&shown_timeline(&root)), videos, "largest first");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn heavy_videos_shrinks_only_those_selected_one_job_at_a_time() {
    let (items, videos) = with_videos();
    let library = Rc::new(SmallLibrary::new(items));
    heavy_videos(&library, &videos);
    let pictures = three_heavy(&library);
    let (window, root) = small_window(Rc::clone(&library));
    run_for(Duration::from_millis(100));
    choose_in_sidebar(&root, "Heavy videos");
    let view = shown_timeline(&root);

    // The card says their size and about what they will take, the
    // resolution Settings bring them down to, that the sound is kept, and
    // where the originals go.
    library.video_rescaling.set(VideoRescaling {
        max_short_side: Some(720),
        ..VideoRescaling::default()
    });
    click(&view, 0, NONE);
    click(&view, 2, CTRL);
    let card = ask_to_shrink(&window, &root);
    let size = crate::format::file_size;
    assert!(label_shown(&card, &format!("Now {}", size(1_200_000_000))));
    let (after, fraction, tooltip) = size_bar(&card);
    assert_eq!((after, fraction), (size(600_000_000), 0.5));
    assert!(tooltip.contains("an estimate: each file's real size is known only once it is made"));
    assert_eq!(badge(&card), "720p");
    assert!(label_shown(
        &card,
        "Their picture is re-encoded; their sound is kept as it is. The originals go to the \
         Trash and can be restored for 30 days."
    ));
    click_button(&card, "Cancel");
    assert!(library.video_shrinks.borrow().is_empty());

    // Videos within the resolution keep their size, and so do all when
    // Settings keep it.
    for cap in [Some(1080), None] {
        library.video_rescaling.set(VideoRescaling {
            max_short_side: cap,
            ..VideoRescaling::default()
        });
        let card = ask_to_shrink(&window, &root);
        assert_eq!(badge(&card), "no rescaling", "{cap:?}");
        click_button(&card, "Cancel");
    }

    let (open_gate, gate) = async_channel::bounded(1);
    library.shrink_gate.replace(Some(gate));
    let card = ask_to_shrink(&window, &root);
    click_button(&card, "Shrink 2 Videos");
    assert_eq!(
        *library.video_shrinks.borrow(),
        [vec![videos[0], videos[2]]]
    );
    assert!(library.shrinks.borrow().is_empty(), "no photo asked");
    assert!(pill_says(&root, "Shrinking videos: 0 of 2"));

    // Heavy pictures shows the same job, and offers no second one.
    choose_in_sidebar(&root, "Heavy pictures");
    let view = shown_timeline(&root);
    assert_eq!(ids_of(&view), pictures);
    assert!(press_shortcut(&window, "<Control>a"));
    assert!(header_button(&root, "Shrink…").is_none_or(|button| !button.is_sensitive()));
    assert!(pill_says(&root, "Shrinking videos: 0 of 2"));

    open_gate.send_blocking(()).expect("gate");
    run_for(Duration::from_millis(200));
    assert!(!pill_says(&root, "Shrinking videos: 0 of 2"));
    assert!(label_shown(
        &root,
        &format!(
            "Shrank 2 videos, saving {}.",
            crate::format::file_size(600_000_000)
        )
    ));
    assert_eq!(sidebar_count(&root, "Heavy videos"), "1");
    assert_eq!(sidebar_count(&root, "Heavy pictures"), "3");

    // Undo puts the originals back.
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::PutBack(vec![
            ItemId(SHRUNK_FILES + videos[0].0),
            ItemId(SHRUNK_FILES + videos[2].0),
        ]))
    );
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn video_rescaling_settings_are_stored_and_shown() {
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    library.video_rescaling.set(VideoRescaling {
        codec: VideoCodec::Av1,
        quality: 5,
        max_short_side: Some(1080),
    });
    let (window, _) = small_window(Rc::clone(&library));
    let root = open_settings(&window, Tab::HeavyFiles);

    // What was stored shows.
    let toggle = |text: &str| {
        descendants::<gtk::ToggleButton>(&root)
            .into_iter()
            .find(|toggle| toggle.is_drawable() && toggle.label().as_deref() == Some(text))
            .expect(text)
    };
    assert!(toggle("AV1").is_active());
    assert!(!toggle("HEVC").is_active());
    let scale = descendants::<gtk::Scale>(&root)
        .into_iter()
        .find(|scale| scale.is_drawable() && scale.adjustment().upper() == 9.0)
        .expect("the quality");
    assert_eq!(scale.value(), 5.0);
    assert!(label_shown(&root, "5 of 9"));
    let caps = descendants::<gtk::DropDown>(&root)
        .into_iter()
        .find(|caps| caps.is_drawable() && caps.model().is_some_and(|model| model.n_items() == 5))
        .expect("the resolution");
    assert_eq!(caps.selected(), 2);

    // A codec and a cap are stored at once; the quality once it rests.
    toggle("HEVC").set_active(true);
    run_for(Duration::from_millis(50));
    assert_eq!(library.video_rescaling.get().codec, VideoCodec::Hevc);
    caps.set_selected(0);
    run_for(Duration::from_millis(50));
    assert_eq!(library.video_rescaling.get().max_short_side, None);
    scale.set_value(7.4);
    assert_eq!(scale.value(), 7.0);
    assert_eq!(library.video_rescaling.get().quality, 5, "not yet");
    run_for(Duration::from_millis(500));
    assert_eq!(
        library.video_rescaling.get(),
        VideoRescaling {
            codec: VideoCodec::Hevc,
            quality: 7,
            max_short_side: None,
        }
    );
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_card_takes_the_size_of_what_it_shows_each_time() {
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    three_heavy(&library);
    let (window, root) = small_window(Rc::clone(&library));
    run_for(Duration::from_millis(100));
    choose_in_sidebar(&root, "Heavy pictures");
    click(&shown_timeline(&root), 0, NONE);
    // How high the card's content is, and how high it would be.
    let heights = |card: &gtk::Widget| {
        let content = descendants::<gtk::ScrolledWindow>(card)
            .into_iter()
            .next()
            .and_then(|scroller| scroller.child())
            .expect("the content");
        let (_, natural, _, _) = content.measure(gtk::Orientation::Vertical, content.width());
        (content.height(), natural)
    };
    let card = ask_to_shrink(&window, &root);
    let (shrink, natural) = heights(&card);
    assert_eq!(shrink, natural);
    assert!(press_shortcut(&window, "Escape"));

    // "Export…" holds more: the card grows to it, nothing scrolls.
    assert!(press_shortcut(&window, "<Shift><Control>e"));
    run_for(Duration::from_millis(200));
    let (export, natural) = heights(&window_card(&window).expect("Export"));
    assert_eq!(export, natural);
    assert!(export > shrink);
    assert!(press_shortcut(&window, "Escape"));

    let (again, _) = heights(&ask_to_shrink(&window, &root));
    assert_eq!(again, shrink);
    window.close();
    run_for(Duration::from_millis(50));
}
