// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A video rotated, then trimmed, in the viewer of the real window over
//! a real library, as the user does it: Rotate right, then Edit, Start,
//! End and Trim…; each asked, each done.

use std::{
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

use glister_app::source::StoreSource;
use glister_library_store::LibraryStore;
use glister_media::{
    ThumbnailCache,
    metadata::Orientation,
    read_video_metadata,
    synthetic::{Clip, video_clip},
};
use glister_ui_gtk::source::LibrarySource;
use gtk::{glib, prelude::*};

fn run_until(limit: Duration, what: &str, mut done: impl FnMut() -> bool) {
    let context = glib::MainContext::default();
    let deadline = Instant::now() + limit;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        context.iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn run_for(time: Duration) {
    let context = glib::MainContext::default();
    let deadline = Instant::now() + time;
    while Instant::now() < deadline {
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

fn shown_label(root: &gtk::Widget, start: &str) -> Option<String> {
    descendants::<gtk::Label>(root)
        .into_iter()
        .find(|label| label.is_drawable() && label.label().starts_with(start))
        .map(|label| label.label().to_string())
}

/// The shown button whose tooltip starts with `tooltip`.
fn tooltip_button(root: &gtk::Widget, tooltip: &str) -> Option<gtk::Button> {
    descendants::<gtk::Button>(root).into_iter().find(|button| {
        button.is_drawable()
            && button
                .tooltip_text()
                .is_some_and(|text| text.starts_with(tooltip))
    })
}

/// The shown button labelled `label`, its text in a child label or its own.
fn labelled_button(root: &gtk::Widget, label: &str) -> Option<gtk::Button> {
    descendants::<gtk::Label>(root)
        .into_iter()
        .filter(|shown| shown.is_drawable() && shown.label() == label)
        .find_map(|shown| shown.ancestor(gtk::Button::static_type()))
        .and_downcast::<gtk::Button>()
}

/// Moves the pointer over the viewer, which shows its header.
fn wake(root: &gtk::Widget) {
    for viewer in descendants::<gtk::Widget>(root)
        .into_iter()
        .filter(|widget| widget.has_css_class("viewer"))
    {
        let controllers = viewer.observe_controllers();
        for index in 0..controllers.n_items() {
            if let Some(motion) = controllers
                .item(index)
                .and_downcast::<gtk::EventControllerMotion>()
            {
                motion.emit_by_name::<()>("motion", &[&100.0f64, &100.0f64]);
                motion.emit_by_name::<()>("motion", &[&120.0f64, &110.0f64]);
            }
        }
    }
    run_for(Duration::from_millis(100));
}

/// Answers `answer` in the dialog asking `message`.
fn answer(message: &str, answer: &str) {
    run_until(Duration::from_secs(5), message, || {
        gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|window| window.downcast::<gtk::Window>().ok())
            .any(|window| shown_label(window.upcast_ref(), message).is_some())
    });
    let dialog = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|window| window.downcast::<gtk::Window>().ok())
        .find(|window| shown_label(window.upcast_ref(), message).is_some())
        .expect("the dialog");
    descendants::<gtk::Button>(dialog.upcast_ref())
        .into_iter()
        .find(|button| button.label().as_deref() == Some(answer))
        .expect("the answer")
        .emit_clicked();
}

#[gtk::test]
fn a_video_rotated_then_trimmed_in_the_viewer_is_both() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pictures = dir.path().join("Pictures");
    std::fs::create_dir_all(pictures.join("2019/02/14")).expect("library folder");
    let clip = pictures.join("2019/02/14/clip.mp4");
    video_clip(
        &clip,
        &Clip {
            frames: 150,
            ..Clip::default()
        },
    )
    .expect("clip");
    let source = Rc::new(StoreSource::open(
        dir.path().join("library.db"),
        ThumbnailCache::new(dir.path().join("cache")),
        Vec::new(),
    ));
    let context = glib::MainContext::default();
    context
        .block_on(source.set_library_folder(pictures.clone()))
        .expect("the library folder");
    context
        .block_on(source.add_found_files(Box::new(|_| {}), Arc::new(AtomicBool::new(false))))
        .expect("the search")
        .expect("not cancelled");
    let app = gtk::Application::builder().build();
    app.register(None::<&gtk::gio::Cancellable>)
        .expect("register the application");
    let window = glister_ui_gtk::build_window(&app, source.clone(), None, None);
    window.set_default_size(1000, 700);
    window.present();
    let root = window.clone().upcast::<gtk::Widget>();

    // The video, opened from the grid.
    run_for(Duration::from_secs(2));
    let timeline = descendants::<gtk::Widget>(&root)
        .into_iter()
        .find(|widget| widget.is_drawable() && widget.type_().name() == "GlisterTimelineView")
        .expect("the timeline");
    run_until(Duration::from_secs(20), "the viewer", || {
        timeline.emit_by_name::<()>("item-activated", &[&0u32]);
        run_for(Duration::from_millis(300));
        wake(&root);
        tooltip_button(&root, "Rotate right").is_some() && labelled_button(&root, "Edit").is_some()
    });
    run_for(Duration::from_millis(1500));

    // Rotated right, once agreed.
    wake(&root);
    tooltip_button(&root, "Rotate right")
        .expect("Rotate right")
        .emit_clicked();
    answer("Rotate 1 video right?", "Rotate");
    run_until(Duration::from_mins(1), "the rotation", || {
        shown_label(&root, "Rotated 1 video right").is_some()
            || shown_label(&root, "No video was").is_some()
    });
    assert!(
        shown_label(&root, "No video was").is_none(),
        "{:?}",
        shown_label(&root, "No video was")
    );
    run_for(Duration::from_millis(1500));

    // Then trimmed from 1 s to 3 s.
    wake(&root);
    labelled_button(&root, "Edit").expect("Edit").emit_clicked();
    run_for(Duration::from_millis(200));
    let seek = descendants::<gtk::Scale>(&root)
        .into_iter()
        .filter(|scale| scale.is_drawable())
        .last()
        .expect("the seek bar");
    let seek_to = |seconds: f64| {
        seek.emit_by_name::<bool>("change-value", &[&gtk::ScrollType::Jump, &seconds]);
        run_for(Duration::from_millis(400));
    };
    seek_to(1.0);
    tooltip_button(&root, "Start here")
        .expect("Start")
        .emit_clicked();
    seek_to(3.0);
    tooltip_button(&root, "End here")
        .expect("End")
        .emit_clicked();
    tooltip_button(&root, "Trim the video")
        .expect("Trim…")
        .emit_clicked();
    answer("Trim 1 video to ", "Trim");
    run_until(Duration::from_mins(1), "the trim", || {
        shown_label(&root, "Trimmed 1 video").is_some()
            || shown_label(&root, "No video was").is_some()
    });
    assert!(
        shown_label(&root, "No video was").is_none(),
        "{:?}",
        shown_label(&root, "No video was")
    );
    window.close();

    // The library's video is the stretch kept, turned: both edits, one
    // made on the other's result.
    let store = LibraryStore::open(dir.path().join("library.db")).expect("library");
    let videos = store.timeline().expect("the timeline");
    assert_eq!(videos.len(), 1);
    let video = read_video_metadata(&videos[0].path.resolve(&pictures)).expect("the video");
    assert_eq!(video.orientation, Orientation::Rotate90);
    // Copied from the keyframe at or before the start to the one at or
    // after the end: the 2 s chosen, and at most a second more at each
    // end (the video plays on while the test picks them), of 5.
    let seconds = video.duration.expect("its duration").as_secs_f64();
    assert!((1.95..4.05).contains(&seconds), "{seconds} s");
}
