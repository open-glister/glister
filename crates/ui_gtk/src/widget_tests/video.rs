// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Videos playing in the viewer, from synthetic clips encoded at test
//! time with GStreamer. A test whose encoder or player element is missing
//! says so and passes.

use std::{path::Path, rc::Rc, time::Duration, time::Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use gtk::{glib, prelude::*};

use super::{
    NONE, SmallLibrary, click, controller, descendants, dialog_button, press_escape,
    press_in_viewer, press_shortcut, run_for, shown_timeline, small_window, tile_centre,
    viewer_shown,
};
use crate::{
    demo::generate_items,
    hover_preview::DWELL,
    picture_view::PictureView,
    source::{ItemId, MediaKind, TimelineItem, VideoEdit},
    tile::Tile,
    trim_strip::{self, TrimStrip},
    video_player,
};

mod motion;

/// What playing the clips takes, beyond GStreamer's core.
const PLAYING: &[&str] = &["playbin", "gtk4paintablesink"];

/// What encoding an H.264 clip takes.
const H264: &[&str] = &[
    "videotestsrc",
    "x264enc",
    "h264parse",
    "mp4mux",
    "audiotestsrc",
    "opusenc",
];

/// `None` when every element of `needed` is installed, else why the test
/// is skipped.
fn missing(needed: &[&[&str]]) -> Option<String> {
    gst::init().expect("GStreamer");
    let absent: Vec<&str> = needed
        .iter()
        .flat_map(|elements| elements.iter())
        .filter(|name| gst::ElementFactory::find(name).is_none())
        .copied()
        .collect();
    (!absent.is_empty()).then(|| format!("skipped: GStreamer lacks {}", absent.join(", ")))
}

/// Encodes `seconds` of test pattern at `width` × `height` with
/// `encoder` (then its parser), and silence, into the MP4 `path`;
/// `rotation`, an `image-orientation` tag, as phones record.
fn encode(path: &Path, (width, height): (u32, u32), seconds: u32, encoder: &str, rotation: &str) {
    let tag = if rotation.is_empty() {
        String::new()
    } else {
        format!("taginject tags=\"image-orientation=(string){rotation}\" ! ")
    };
    let pipeline = gst::parse::launch(&format!(
        "videotestsrc num-buffers={frames} ! \
         video/x-raw,format=I420,width={width},height={height},framerate=30/1 ! \
         {tag}{encoder} ! mp4mux name=mux ! filesink location=\"{location}\" \
         audiotestsrc wave=silence samplesperbuffer=480 num-buffers={buffers} ! \
         audio/x-raw,rate=48000 ! audioconvert ! opusenc ! mux.",
        frames = seconds * 30,
        buffers = seconds * 100,
        location = path.display(),
    ))
    .expect("an encoding pipeline");
    pipeline.set_state(gst::State::Playing).expect("encode");
    let message = pipeline
        .bus()
        .expect("a bus")
        .timed_pop_filtered(
            gst::ClockTime::from_seconds(60),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        )
        .expect("encoded in time");
    assert!(
        matches!(message.view(), gst::MessageView::Eos(_)),
        "{message:?}"
    );
    pipeline.set_state(gst::State::Null).expect("stop");
}

const X264: &str = "x264enc speed-preset=ultrafast key-int-max=30 ! \
                    video/x-h264,profile=high ! h264parse";

/// Runs the main loop until `done`, failing after `timeout`.
fn wait_until(what: &str, timeout: Duration, done: impl Fn() -> bool) {
    let context = glib::MainContext::default();
    let deadline = Instant::now() + timeout;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        context.iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Six photos and a video, `seconds` long and `aspect` wide over high,
/// the second item.
fn items_with_a_video(seconds: u64, aspect: f32) -> (Vec<TimelineItem>, ItemId) {
    let mut items = generate_items(7, 7);
    for item in &mut items {
        item.kind = MediaKind::Photo;
    }
    items[1].kind = MediaKind::Video {
        duration: Duration::from_secs(seconds),
    };
    items[1].aspect_ratio = aspect;
    let id = items[1].id;
    (items, id)
}

/// Opens the viewer on `id` in the window's timeline.
fn open(root: &gtk::Widget, id: ItemId) {
    let view = shown_timeline(root);
    let index = view
        .items()
        .iter()
        .position(|item| item.id == id)
        .expect("the item");
    view.emit_by_name::<()>("item-activated", &[&(index as u32)]);
}

fn viewer_picture(root: &gtk::Widget) -> PictureView {
    descendants::<PictureView>(root)
        .into_iter()
        .find(WidgetExt::is_drawable)
        .expect("the viewer's picture")
}

fn video_controls(root: &gtk::Widget) -> gtk::Box {
    descendants::<gtk::Box>(root)
        .into_iter()
        .find(|widget| widget.has_css_class("video-controls"))
        .expect("the video's controls")
}

/// The pipeline started after the first `before`.
fn pipeline_after(before: usize) -> gst::Element {
    video_player::pipelines()
        .get(before)
        .and_then(glib::WeakRef::upgrade)
        .expect("a pipeline")
}

/// `pipeline` reaches `NULL` and, once the caller's reference is gone,
/// nothing holds it. Only its state is read here: a query from the GTK
/// thread could wait on a state change that waits on this thread.
fn assert_torn_down(pipeline: gst::Element) {
    wait_until("the pipeline to stop", Duration::from_secs(5), || {
        pipeline.current_state() == gst::State::Null
    });
    let weak = pipeline.downgrade();
    drop(pipeline);
    wait_until(
        "the pipeline to be let go of",
        Duration::from_secs(5),
        || weak.upgrade().is_none(),
    );
}

#[gtk::test]
fn a_video_plays_pauses_seeks_and_stops_once_left() {
    if let Some(reason) = missing(&[PLAYING, H264]) {
        eprintln!("{reason}");
        return;
    }
    let dir = tempfile::tempdir().expect("a temporary folder");
    let clip = dir.path().join("clip.mp4");
    encode(&clip, (320, 240), 4, X264, "");
    let (items, id) = items_with_a_video(4, 4.0 / 3.0);
    let library = Rc::new(SmallLibrary::new(items));
    library.video_files.borrow_mut().insert(id, clip);
    let (window, root) = small_window(Rc::clone(&library));
    let before = video_player::pipelines().len();

    // It plays as it opens, under its controls, and its first frame
    // replaces the poster.
    open(&root, id);
    let picture = viewer_picture(&root);
    wait_until("the first frame", Duration::from_secs(10), || {
        picture.has_video()
    });
    let pipeline = pipeline_after(before);
    wait_until("playing", Duration::from_secs(5), || {
        pipeline.current_state() == gst::State::Playing
    });
    let controls = video_controls(&root);
    assert!(controls.is_visible());
    assert!(!pipeline.property::<bool>("mute"), "sound on by default");
    let button = |tooltip: &str| {
        descendants::<gtk::Button>(controls.upcast_ref())
            .into_iter()
            .any(|button| button.tooltip_text().as_deref() == Some(tooltip))
    };
    assert!(button("Pause (Space)"));

    // The seek bar follows it.
    let seek = descendants::<gtk::Scale>(controls.upcast_ref())
        .pop()
        .expect("the seek bar");
    wait_until("the seek bar to move", Duration::from_secs(5), || {
        seek.value() > 0.3
    });

    // Space pauses it where it is.
    assert!(press_in_viewer(&root, "space"));
    assert!(button("Play (Space)"));
    wait_until("paused", Duration::from_secs(5), || {
        pipeline.current_state() == gst::State::Paused
    });
    run_for(Duration::from_millis(300));
    let paused_at = seek.value();
    run_for(Duration::from_millis(500));
    assert_eq!(seek.value(), paused_at);

    // The seek bar moves it, and it stays there while paused.
    seek.emit_by_name::<bool>("change-value", &[&gtk::ScrollType::Jump, &2.5f64]);
    run_for(Duration::from_millis(600));
    assert!((seek.value() - 2.5).abs() < 0.1, "at {}", seek.value());
    assert!(
        descendants::<gtk::Label>(controls.upcast_ref())
            .iter()
            .any(|label| label.label() == "0:02")
    );

    // Space plays it again, from there; the mute button silences it.
    assert!(press_in_viewer(&root, "space"));
    wait_until("playing again", Duration::from_secs(5), || {
        pipeline.current_state() == gst::State::Playing
    });
    wait_until("it to play on from there", Duration::from_secs(5), || {
        seek.value() > 2.7
    });
    let mute = descendants::<gtk::ToggleButton>(controls.upcast_ref())
        .pop()
        .expect("the mute button");
    mute.set_active(true);
    wait_until("muted", Duration::from_secs(5), || {
        pipeline.property::<bool>("mute")
    });

    // Leaving it stops its pipeline: the next item is a photo, without
    // controls.
    assert!(press_in_viewer(&root, "Right|Page_Down"));
    assert!(!picture.has_video());
    assert!(!controls.is_visible());
    assert_torn_down(pipeline);

    // Back to it, it plays again, still muted; Esc closes the viewer and
    // stops it.
    assert!(press_in_viewer(&root, "Left|Page_Up"));
    wait_until("the first frame again", Duration::from_secs(10), || {
        picture.has_video()
    });
    let pipeline = pipeline_after(before + 1);
    assert!(pipeline.property::<bool>("mute"));
    press_escape(&window);
    assert_torn_down(pipeline);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn ctrl_e_opens_the_trim_row_under_the_video_selected() {
    if let Some(reason) = missing(&[PLAYING, H264]) {
        eprintln!("{reason}");
        return;
    }
    let dir = tempfile::tempdir().expect("a temporary folder");
    let clip = dir.path().join("clip.mp4");
    encode(&clip, (320, 240), 2, X264, "");
    let (items, id) = items_with_a_video(2, 4.0 / 3.0);
    let library = Rc::new(SmallLibrary::new(items));
    library.video_files.borrow_mut().insert(id, clip);
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let index = view
        .items()
        .iter()
        .position(|item| item.id == id)
        .expect("the video");
    let trim = || {
        descendants::<gtk::Button>(&root).into_iter().any(|button| {
            button.is_drawable()
                && button.tooltip_text().as_deref() == Some("Trim the video to what is kept")
        })
    };

    // From the timeline: the viewer opens on it, its trim row shown.
    click(&view, index, NONE);
    assert!(press_shortcut(&window, "<Control>e"));
    assert!(viewer_shown(&root));
    wait_until("the first frame", Duration::from_secs(10), || {
        viewer_picture(&root).has_video()
    });
    assert!(trim());
    // In the viewer, as its Edit button: it closes the row, and opens it.
    assert!(press_shortcut(&window, "<Control>e"));
    assert!(!trim());
    assert!(press_shortcut(&window, "<Control>e"));
    assert!(trim());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn edit_trims_a_video_from_where_it_shows_once_agreed() {
    if let Some(reason) = missing(&[PLAYING, H264]) {
        eprintln!("{reason}");
        return;
    }
    let dir = tempfile::tempdir().expect("a temporary folder");
    let clip = dir.path().join("clip.mp4");
    encode(&clip, (320, 240), 4, X264, "");
    let (items, id) = items_with_a_video(4, 4.0 / 3.0);
    let library = Rc::new(SmallLibrary::new(items));
    library.video_files.borrow_mut().insert(id, clip.clone());
    let (window, root) = small_window(Rc::clone(&library));
    open(&root, id);
    let picture = viewer_picture(&root);
    wait_until("the first frame", Duration::from_secs(10), || {
        picture.has_video()
    });
    assert!(press_in_viewer(&root, "space"));
    let controls = video_controls(&root);
    let seek = descendants::<gtk::Scale>(controls.upcast_ref())
        .pop()
        .expect("the seek bar");
    let seek_to = |seconds: f64| {
        seek.emit_by_name::<bool>("change-value", &[&gtk::ScrollType::Jump, &seconds]);
        run_for(Duration::from_millis(300));
    };
    let button = |root: &gtk::Widget, tooltip: &str| {
        descendants::<gtk::Button>(root).into_iter().find(|button| {
            button.is_drawable() && button.tooltip_text().as_deref() == Some(tooltip)
        })
    };
    let label_of = |tooltip: &str| {
        button(controls.upcast_ref(), tooltip)
            .and_then(|button| button.label())
            .map(|label| label.to_string())
    };

    // Edit shows the trim row under the controls, keeping the whole.
    let edit = descendants::<gtk::Label>(&root)
        .into_iter()
        .find(|label| label.label() == "Edit")
        .and_then(|label| label.ancestor(gtk::Button::static_type()))
        .and_downcast::<gtk::Button>()
        .expect("Edit");
    assert!(edit.is_sensitive());
    edit.emit_clicked();
    let trim = button(controls.upcast_ref(), "Trim the video to what is kept").expect("Trim…");
    assert!(!trim.is_sensitive());
    assert_eq!(label_of("Start here").as_deref(), Some("Start 0:00"));
    assert_eq!(label_of("End here").as_deref(), Some("End 0:04"));
    // Over it, the strip of the video's frames: a stretch without a
    // frame of its own repeats the one before it.
    let strip = descendants::<TrimStrip>(controls.upcast_ref())
        .pop()
        .expect("the strip");
    assert!(strip.is_drawable());
    assert!((0..trim_strip::FRAMES).all(|index| strip.has_frame(index)));

    // A handle dragged sets its end, and takes the video there.
    strip.drag(trim_strip::End::End, 0.5);
    assert_eq!(label_of("End here").as_deref(), Some("End 0:02"));
    assert!(trim.is_sensitive());
    run_for(Duration::from_millis(300));
    assert_eq!(seek.value(), 2.0);
    strip.drag(trim_strip::End::Start, 0.75);
    assert_eq!(label_of("Start here").as_deref(), Some("Start 0:02"));
    strip.drag(trim_strip::End::Start, 0.0);
    strip.drag(trim_strip::End::End, 1.0);
    assert!(!trim.is_sensitive());

    // Each end is set where the video is; Esc closes the row only.
    seek_to(1.2);
    button(controls.upcast_ref(), "Start here")
        .expect("start")
        .emit_clicked();
    assert_eq!(label_of("Start here").as_deref(), Some("Start 0:01"));
    assert!(trim.is_sensitive());
    press_escape(&window);
    assert!(!trim.is_drawable());
    assert!(controls.is_visible(), "still in the viewer");
    edit.emit_clicked();
    assert_eq!(label_of("Start here").as_deref(), Some("Start 0:00"));
    button(controls.upcast_ref(), "Start here")
        .expect("start")
        .emit_clicked();
    seek_to(2.6);
    button(controls.upcast_ref(), "End here")
        .expect("end")
        .emit_clicked();
    assert_eq!(label_of("End here").as_deref(), Some("End 0:02"));

    // Trim… asks, then hands the video and what it keeps over.
    trim.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(!trim.is_drawable());
    dialog_button("Trim 1 video to 0:01–0:02?", "Trim")
        .1
        .emit_clicked();
    run_for(Duration::from_millis(100));
    let near = |at: Duration, seconds: f64| (at.as_secs_f64() - seconds).abs() < 0.15;
    let edits = library.video_edits.borrow();
    assert!(
        matches!(
            &edits[..],
            [(ids, VideoEdit::Trim { file, kept })]
                if ids == &[id]
                    && *file == clip
                    && near(kept.start, 1.2)
                    && near(kept.end, 2.6)
        ),
        "{edits:?}"
    );
    drop(edits);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_video_turned_a_quarter_plays_upright() {
    if let Some(reason) = missing(&[PLAYING, H264, &["taginject"]]) {
        eprintln!("{reason}");
        return;
    }
    let dir = tempfile::tempdir().expect("a temporary folder");
    let clip = dir.path().join("portrait.mp4");
    // Stored 320 × 240, as phones store portrait clips.
    encode(&clip, (320, 240), 1, X264, "rotate-90");
    let (items, id) = items_with_a_video(1, 0.75);
    let library = Rc::new(SmallLibrary::new(items));
    library.video_files.borrow_mut().insert(id, clip);
    let (window, root) = small_window(Rc::clone(&library));
    let before = video_player::pipelines().len();

    open(&root, id);
    let picture = viewer_picture(&root);
    wait_until("the first frame", Duration::from_secs(10), || {
        picture.has_video()
    });
    run_for(Duration::from_millis(100));
    let shown = picture.picture_rect();
    let aspect = shown.width() / shown.height();
    assert!(
        (aspect - 0.75).abs() < 0.02,
        "shown {aspect} wide over high"
    );

    let pipeline = pipeline_after(before);
    press_escape(&window);
    assert_torn_down(pipeline);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_video_plays_in_its_tile_without_sound_and_loops() {
    if let Some(reason) = missing(&[PLAYING, H264]) {
        eprintln!("{reason}");
        return;
    }
    let dir = tempfile::tempdir().expect("a temporary folder");
    let clip = dir.path().join("clip.mp4");
    encode(&clip, (320, 240), 1, X264, "");
    let (items, id) = items_with_a_video(1, 4.0 / 3.0);
    let library = Rc::new(SmallLibrary::new(items));
    library.video_files.borrow_mut().insert(id, clip);
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let before = video_player::pipelines().len();
    let index = view
        .items()
        .iter()
        .position(|item| item.id == id)
        .expect("the item");
    let tile = descendants::<Tile>(view.upcast_ref())
        .into_iter()
        .find(|tile| tile.is_child_visible() && tile.id() == Some(id))
        .expect("its tile");
    let motion = controller::<gtk::EventControllerMotion>(&view, |_| true);
    let (x, y) = tile_centre(&view, index);
    motion.emit_by_name::<()>("motion", &[&f64::from(x), &f64::from(y)]);

    run_for(DWELL / 2);
    assert_eq!(video_player::pipelines().len(), before, "not yet");
    wait_until("the first frame", Duration::from_secs(10), || {
        tile.has_video()
    });
    let pipeline = pipeline_after(before);
    wait_until("playing", Duration::from_secs(5), || {
        pipeline.current_state() == gst::State::Playing
    });
    // Without sound: no audio sink.
    let audio = pipeline
        .downcast_ref::<gst::Bin>()
        .expect("a bin")
        .iterate_recurse()
        .into_iter()
        .flatten()
        .filter_map(|element| element.factory())
        .filter(|factory| {
            factory
                .metadata(gst::ELEMENT_METADATA_KLASS)
                .is_some_and(|klass| klass.contains("Sink") && klass.contains("Audio"))
        })
        .count();
    assert_eq!(audio, 0, "no audio sink");

    // Past its end, it starts over.
    run_for(Duration::from_millis(2500));
    assert_eq!(pipeline.current_state(), gst::State::Playing);
    assert!(tile.has_video());
    assert_eq!(video_player::pipelines().len(), before + 1);

    // Leaving its tile stops it.
    motion.emit_by_name::<()>("leave", &[]);
    assert!(!tile.has_video());
    assert_torn_down(pipeline);
    window.close();
    run_for(Duration::from_millis(50));
}

/// Time to the first frame of 1080p H.264 and HEVC clips, opened twice
/// each, with the decoder playbin picked: the `--profile` landmarks.
/// Run alone, on an idle machine:
/// `tools/isolated cargo test --release -p glister-ui-gtk -- --ignored
/// --nocapture video_time_to_first_frame`.
#[gtk::test]
#[ignore = "a measurement; run alone with --nocapture"]
fn video_time_to_first_frame() {
    if let Some(reason) = missing(&[PLAYING, H264]) {
        eprintln!("{reason}");
        return;
    }
    glister_profiler::enable();
    let dir = tempfile::tempdir().expect("a temporary folder");
    let mut clips = vec![("H.264", dir.path().join("h264.mp4"))];
    encode(&clips[0].1, (1920, 1080), 5, X264, "");
    if missing(&[&["x265enc", "h265parse"]]).is_none() {
        let hevc = dir.path().join("hevc.mp4");
        encode(
            &hevc,
            (1920, 1080),
            5,
            "x265enc speed-preset=ultrafast key-int-max=30 ! h265parse",
            "",
        );
        clips.push(("HEVC", hevc));
    }
    for (codec, clip) in clips {
        let (items, id) = items_with_a_video(5, 16.0 / 9.0);
        let library = Rc::new(SmallLibrary::new(items));
        library.video_files.borrow_mut().insert(id, clip);
        let (window, root) = small_window(Rc::clone(&library));
        for attempt in 1..=2 {
            let before = video_player::pipelines().len();
            let started = Instant::now();
            open(&root, id);
            let picture = viewer_picture(&root);
            wait_until("the first frame", Duration::from_secs(10), || {
                picture.has_video()
            });
            eprintln!(
                "{codec} 1080p, open {attempt}: first frame handed to the view after {:.1} ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
            run_for(Duration::from_millis(500));
            let pipeline = pipeline_after(before);
            press_escape(&window);
            assert_torn_down(pipeline);
        }
        window.close();
        run_for(Duration::from_millis(50));
    }
}
