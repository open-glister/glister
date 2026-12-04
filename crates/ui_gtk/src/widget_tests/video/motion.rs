// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Motion Photos in the viewer: synthetic ones, a JPEG with an MP4 after
//! it, both encoded at test time with GStreamer, their clip played from
//! its bytes inside the photo. Where the clip lies is the library's to
//! find (`glister_media::metadata::read_motion_video`, tested there):
//! here the library says it.

use std::{
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use gstreamer as gst;
use gstreamer::prelude::*;
use gtk::{gdk, glib, prelude::*};

use super::{
    H264, PLAYING, X264, assert_torn_down, encode, missing, open, pipeline_after, viewer_picture,
    wait_until,
};
use crate::{
    demo::generate_items,
    picture_view::PictureView,
    source::{EmbeddedVideo, ItemId, MediaKind},
    video_player,
    widget_tests::{
        SmallLibrary, descendants, press_in_viewer, run_for, small_window, viewer_widget,
    },
};

/// What the photo and its clip take, beyond playing and H.264.
const MOTION: &[&str] = &["appsrc", "jpegenc", "taginject"];

/// A 240 × 320 JPEG, as GStreamer's `jpegenc` writes it.
fn still() -> Vec<u8> {
    gst::init().expect("GStreamer");
    let pipeline = gst::parse::launch(
        "videotestsrc num-buffers=1 pattern=ball ! video/x-raw,width=240,height=320 ! \
         jpegenc ! appsink name=sink",
    )
    .expect("a pipeline")
    .downcast::<gst::Bin>()
    .expect("a bin");
    let sink = pipeline
        .by_name("sink")
        .expect("the sink")
        .downcast::<gstreamer_app::AppSink>()
        .expect("an appsink");
    pipeline.set_state(gst::State::Playing).expect("encode");
    let sample = sink
        .try_pull_sample(gst::ClockTime::from_seconds(30))
        .expect("a frame");
    let bytes = sample
        .buffer()
        .expect("a buffer")
        .map_readable()
        .expect("readable")
        .to_vec();
    pipeline.set_state(gst::State::Null).expect("stop");
    bytes
}

/// A portrait Motion Photo in `dir`: a JPEG, then `clip` and some
/// padding, as a phone writes it; and where its clip is.
fn motion_photo(dir: &Path, clip: &[u8]) -> (PathBuf, EmbeddedVideo) {
    let still = still();
    let path = dir.join("PXL_motion.jpg");
    std::fs::write(&path, [still.as_slice(), clip, &[0; 16]].concat()).expect("the photo");
    let video = EmbeddedVideo {
        file: path.clone(),
        offset: still.len() as u64,
        length: clip.len() as u64,
    };
    (path, video)
}

/// One second of a portrait clip, stored 320 × 240 and turned a quarter,
/// as phones record it, with sound.
fn portrait_clip(dir: &Path) -> Vec<u8> {
    let path = dir.join("clip.mp4");
    encode(&path, (320, 240), 1, X264, "rotate-90");
    std::fs::read(&path).expect("the clip")
}

/// Seven portrait photos; the second, the returned id, is the Motion
/// Photo `video`.
fn library_with(video: EmbeddedVideo) -> (Rc<SmallLibrary>, ItemId) {
    let mut items = generate_items(7, 7);
    for item in &mut items {
        item.kind = MediaKind::Photo;
        item.aspect_ratio = 0.75;
    }
    let id = items[1].id;
    let library = Rc::new(SmallLibrary::new(items));
    library.motion_videos.borrow_mut().insert(id, video);
    (library, id)
}

fn badge(root: &gtk::Widget) -> gtk::Button {
    descendants::<gtk::Button>(root)
        .into_iter()
        .find(|button| button.has_css_class("motion-badge"))
        .expect("the Motion badge")
}

fn long_press(picture: &PictureView) -> gtk::GestureLongPress {
    picture
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::GestureLongPress>().ok())
        .expect("the long press")
}

/// The viewer's picture, drawn or not.
fn any_viewer_picture(root: &gtk::Widget) -> PictureView {
    descendants::<PictureView>(&viewer_widget(root))
        .pop()
        .expect("the viewer's picture")
}

/// Moves the pointer over the viewer, which brings back its header and,
/// with it, the badge.
fn wake(root: &gtk::Widget, x: f64) {
    let viewer = viewer_widget(root);
    let motion = viewer
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::EventControllerMotion>().ok())
        .expect("the viewer's pointer");
    motion.emit_by_name::<()>("motion", &[&x, &200.0f64]);
    run_for(Duration::from_millis(50));
}

const PLAY_TOOLTIP: &str = "Play the motion (Space), or press and hold the photo";

#[gtk::test]
fn a_motion_photo_plays_its_clip_in_the_photos_place_then_shows_the_photo_again() {
    if let Some(reason) = missing(&[PLAYING, H264, MOTION]) {
        eprintln!("{reason}");
        return;
    }
    let dir = tempfile::tempdir().expect("a temporary folder");
    let (photo, video) = motion_photo(dir.path(), &portrait_clip(dir.path()));
    let original = std::fs::read(&photo).expect("the photo");
    let (library, _) = library_with(video);
    let first = library.items[0].id;
    let (window, root) = small_window(Rc::clone(&library));
    let before = video_player::pipelines().len();

    // A photo without a clip has no badge.
    open(&root, first);
    let picture = viewer_picture(&root);
    let badge = badge(&root);
    run_for(Duration::from_millis(100));
    wake(&root, 100.0);
    assert!(!badge.is_visible());
    assert!(!press_in_viewer(&root, "space"), "nothing to play");

    // The Motion Photo has one.
    assert!(press_in_viewer(&root, "Right|Page_Down"));
    wake(&root, 110.0);
    wait_until("the badge", Duration::from_secs(5), || badge.is_visible());
    assert_eq!(badge.tooltip_text().as_deref(), Some(PLAY_TOOLTIP));
    let place = picture.picture_rect();

    // The badge plays it once, with its sound, upright, in the photo's
    // place.
    badge.emit_clicked();
    assert_eq!(badge.tooltip_text().as_deref(), Some("Stop (Space)"));
    wait_until("the first frame", Duration::from_secs(10), || {
        picture.has_video()
    });
    let pipeline = pipeline_after(before);
    assert!(!pipeline.property::<bool>("mute"), "with its sound");
    let frames = pipeline
        .property::<gst::Element>("video-sink")
        .property::<gdk::Paintable>("paintable");
    let aspect = frames.intrinsic_aspect_ratio();
    assert!((aspect - 0.75).abs() < 0.02, "upright: {aspect}");
    run_for(Duration::from_millis(200));
    assert_eq!(picture.picture_rect(), place, "nothing moved");

    // At its end, the photo shows again.
    wait_until("its end", Duration::from_secs(10), || !picture.has_video());
    assert_eq!(picture.picture_rect(), place);
    assert_eq!(badge.tooltip_text().as_deref(), Some(PLAY_TOOLTIP));
    assert_torn_down(pipeline);

    // Space plays it, and stops it.
    assert!(press_in_viewer(&root, "space"));
    wait_until("the first frame", Duration::from_secs(10), || {
        picture.has_video()
    });
    let pipeline = pipeline_after(before + 1);
    assert!(press_in_viewer(&root, "space"));
    assert!(!picture.has_video());
    assert_torn_down(pipeline);

    // Pressed and held, the photo plays it until released.
    let hold = long_press(&picture);
    hold.emit_by_name::<()>("pressed", &[&100.0f64, &100.0f64]);
    wait_until("the first frame", Duration::from_secs(10), || {
        picture.has_video()
    });
    let pipeline = pipeline_after(before + 2);
    hold.emit_by_name::<()>("end", &[&None::<gdk::EventSequence>]);
    assert!(!picture.has_video());
    assert_torn_down(pipeline);

    // Leaving it while it plays stops it; the photo was only read.
    assert!(press_in_viewer(&root, "space"));
    wait_until("the first frame", Duration::from_secs(10), || {
        picture.has_video()
    });
    let pipeline = pipeline_after(before + 3);
    assert!(press_in_viewer(&root, "Right|Page_Down"));
    assert!(!picture.has_video());
    assert!(!press_in_viewer(&root, "space"), "no clip there");
    assert_torn_down(pipeline);
    assert_eq!(std::fs::read(&photo).expect("the photo"), original);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_broken_or_cut_clip_leaves_the_photo_and_says_so_quietly() {
    if let Some(reason) = missing(&[PLAYING, H264, MOTION]) {
        eprintln!("{reason}");
        return;
    }
    let dir = tempfile::tempdir().expect("a temporary folder");
    let clip = portrait_clip(dir.path());
    // An MP4's first box, then nothing an MP4 holds.
    let broken = [
        b"\0\0\0\x18ftypmp42\0\0\0\0isommp42".as_slice(),
        &[0x5A; 4096],
    ]
    .concat();
    let (_, broken) = motion_photo(dir.path(), &broken);
    // The real clip, cut short: the file ends before it does.
    let cut_dir = dir.path().join("cut");
    std::fs::create_dir(&cut_dir).expect("a folder");
    let (cut_path, cut) = motion_photo(&cut_dir, &clip);
    let bytes = std::fs::read(&cut_path).expect("the photo");
    std::fs::write(&cut_path, &bytes[..bytes.len() - 16 - clip.len() / 2]).expect("cut it");

    for (case, video) in [("broken", broken), ("cut", cut)] {
        let (library, id) = library_with(video);
        let (window, root) = small_window(Rc::clone(&library));
        let before = video_player::pipelines().len();
        open(&root, id);
        let picture = viewer_picture(&root);
        let badge = badge(&root);
        wait_until("the badge", Duration::from_secs(5), || badge.is_visible());

        badge.emit_clicked();
        wait_until(case, Duration::from_secs(10), || {
            badge.tooltip_text().as_deref() == Some(PLAY_TOOLTIP)
        });
        assert!(!picture.has_video(), "{case}: the photo");
        if case == "broken" {
            let note = descendants::<gtk::Label>(&root)
                .into_iter()
                .find(|label| label.label().starts_with("Cannot play this Motion Photo"));
            assert!(note.is_some_and(|note| note.is_drawable()), "the note");
        }
        assert_torn_down(pipeline_after(before));
        window.close();
        run_for(Duration::from_millis(50));
    }
}

#[gtk::test]
fn a_missing_original_offers_no_clip() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let gone = dir.path().join("PXL_gone.jpg");
    let (library, id) = library_with(EmbeddedVideo {
        file: gone.clone(),
        offset: 1000,
        length: 1000,
    });
    library.missing.borrow_mut().insert(id, gone);
    let (window, root) = small_window(Rc::clone(&library));
    let before = video_player::pipelines().len();

    open(&root, id);
    run_for(Duration::from_millis(200));
    wake(&root, 100.0);
    assert!(!badge(&root).is_visible());
    assert!(!press_in_viewer(&root, "space"));
    let hold = long_press(&any_viewer_picture(&root));
    hold.emit_by_name::<()>("pressed", &[&100.0f64, &100.0f64]);
    run_for(Duration::from_millis(200));
    assert_eq!(video_player::pipelines().len(), before, "nothing played");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn drawing_faces_turns_the_clip_off() {
    // Face boxes belong to the photo, not to a frame of its clip.
    let video = EmbeddedVideo {
        file: PathBuf::from("/nonexistent/PXL_motion.jpg"),
        offset: 0,
        length: 1,
    };
    let (library, id) = library_with(video);
    let people = Rc::new(crate::widget_tests::FakePeople::new(&library.items));
    crate::style::install();
    let app = crate::widget_tests::test_application();
    let window = crate::main_window::build(&app, library, Some(people), None, None);
    window.present();
    run_for(Duration::from_millis(200));
    let root = window.clone().upcast::<gtk::Widget>();

    open(&root, id);
    let badge = badge(&root);
    wake(&root, 100.0);
    wait_until("the badge", Duration::from_secs(5), || badge.is_visible());
    let faces = descendants::<gtk::ToggleButton>(&root)
        .into_iter()
        .find(|button| button.tooltip_text().as_deref() == Some("Faces in this photo"))
        .expect("the faces toggle");

    faces.set_active(true);
    wake(&root, 110.0);
    assert!(!badge.is_visible());
    assert!(!press_in_viewer(&root, "space"), "no clip while drawing");
    assert!(!any_viewer_picture(&root).has_video());

    faces.set_active(false);
    wake(&root, 120.0);
    assert!(badge.is_visible());
    window.close();
    run_for(Duration::from_millis(50));
}
