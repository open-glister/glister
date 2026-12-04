// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Videos playing in their tile while the pointer rests on them, played
//! by a stand-in for the player: nothing is decoded, and each test gives
//! the first frame itself.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use gtk::{gdk, glib, prelude::*, subclass::prelude::*};

use super::{
    SmallLibrary, choose_in_sidebar, click, controller, descendants, label_shown, press_shortcut,
    run_for, shown_timeline, test_application, tile_centre,
};
use crate::{
    demo::generate_items,
    hover_preview::{DWELL, Play, Playing},
    source::{ItemId, MediaKind},
    tile::Tile,
    timeline_view::TimelineView,
};

mod frames {
    use super::*;

    /// A video's frames: none until [`super::Frames::first_frame`].
    #[derive(Default)]
    pub struct Frames {
        pub(super) width: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Frames {
        const NAME: &'static str = "GlisterTestFrames";
        type Type = super::Frames;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for Frames {}

    impl PaintableImpl for Frames {
        fn intrinsic_width(&self) -> i32 {
            self.width.get()
        }

        fn intrinsic_height(&self) -> i32 {
            self.width.get() * 3 / 4
        }

        fn snapshot(&self, _snapshot: &gdk::Snapshot, _width: f64, _height: f64) {}
    }
}

glib::wrapper! {
    pub struct Frames(ObjectSubclass<frames::Frames>) @implements gdk::Paintable;
}

impl Frames {
    /// The first frame is decoded.
    fn first_frame(&self) {
        self.imp().width.set(320);
        self.invalidate_contents();
        run_for(Duration::from_millis(20));
    }
}

/// Stands in for the player: plays nothing, and keeps what it was asked
/// for.
#[derive(Default)]
struct FakePlayer {
    /// Each file played, in order.
    played: RefCell<Vec<PathBuf>>,
    /// The frames of each, and whether its pipeline is still held.
    pipelines: RefCell<Vec<(Frames, Rc<Cell<bool>>)>>,
}

/// Stands for a pipeline: dropping it lets go of the pipeline.
struct Held(Rc<Cell<bool>>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

impl FakePlayer {
    fn play(self: &Rc<Self>) -> Play {
        let player = Rc::clone(self);
        Rc::new(move |file| {
            let frames: Frames = glib::Object::new();
            let held = Rc::new(Cell::new(true));
            player.played.borrow_mut().push(file);
            player
                .pipelines
                .borrow_mut()
                .push((frames.clone(), Rc::clone(&held)));
            Box::pin(std::future::ready(Ok(Playing {
                paintable: frames.upcast(),
                pipeline: Box::new(Held(held)),
            })))
        })
    }

    fn started(&self) -> usize {
        self.played.borrow().len()
    }

    /// How many pipelines are held.
    fn held(&self) -> usize {
        self.pipelines
            .borrow()
            .iter()
            .filter(|(_, held)| held.get())
            .count()
    }

    /// The frames of the last pipeline started.
    fn last(&self) -> Frames {
        self.pipelines
            .borrow()
            .last()
            .map(|(frames, _)| frames.clone())
            .expect("a pipeline")
    }
}

/// Two hundred photos, with videos at `videos`, each with a file, and
/// favourites at `favourites`.
fn library_with_videos(videos: &[usize], favourites: &[usize]) -> (Rc<SmallLibrary>, Vec<ItemId>) {
    let mut items = generate_items(200, 7);
    for item in &mut items {
        item.kind = MediaKind::Photo;
        item.favourite = false;
    }
    for &index in videos {
        items[index].kind = MediaKind::Video {
            duration: Duration::from_secs(4),
        };
    }
    for &index in favourites {
        items[index].favourite = true;
    }
    let ids: Vec<ItemId> = videos.iter().map(|&index| items[index].id).collect();
    let library = Rc::new(SmallLibrary::new(items));
    for id in &ids {
        library
            .video_files
            .borrow_mut()
            .insert(*id, PathBuf::from(format!("/synthetic/{}.mp4", id.0)));
    }
    (library, ids)
}

/// The window over `library`, its tiles' videos played by `player`.
fn window(
    library: &Rc<SmallLibrary>,
    player: &Rc<FakePlayer>,
) -> (gtk::ApplicationWindow, gtk::Widget) {
    crate::style::install();
    let window = crate::main_window::build_with(
        &test_application(),
        Rc::clone(library) as _,
        None,
        None,
        None,
        player.play(),
        Rc::new(super::share::RecordingDesktop::default()),
    );
    window.set_default_size(1000, 700);
    window.present();
    let root = window.clone().upcast::<gtk::Widget>();
    // Until every tile in view knows its thumbnail, or that there is none.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        run_for(Duration::from_millis(20));
        let tiles: Vec<Tile> = descendants::<Tile>(&root)
            .into_iter()
            .filter(|tile| tile.is_child_visible())
            .collect();
        if !tiles.is_empty() && tiles.iter().all(Tile::is_ready) {
            break;
        }
        assert!(Instant::now() < deadline, "timed out laying the tiles out");
    }
    assert!(window.is_active(), "the window has the focus");
    (window, root)
}

fn index_of(view: &TimelineView, id: ItemId) -> usize {
    view.items()
        .iter()
        .position(|item| item.id == id)
        .expect("the item")
}

fn tile_of(view: &TimelineView, id: ItemId) -> Tile {
    descendants::<Tile>(view.upcast_ref())
        .into_iter()
        .find(|tile| tile.is_child_visible() && tile.id() == Some(id))
        .expect("the item's tile")
}

/// The pointer moves to (`x`, `y`) in `view`.
fn move_to(view: &TimelineView, (x, y): (f32, f32)) {
    controller::<gtk::EventControllerMotion>(view, |_| true)
        .emit_by_name::<()>("motion", &[&f64::from(x), &f64::from(y)]);
}

/// The pointer moves onto the tile of `id`, `nudge` pixels right of its
/// centre.
fn hover(view: &TimelineView, id: ItemId, nudge: f32) {
    let (x, y) = tile_centre(view, index_of(view, id));
    move_to(view, (x + nudge, y));
}

fn rest() {
    run_for(DWELL + Duration::from_millis(150));
}

#[gtk::test]
fn a_video_plays_in_its_tile_once_the_pointer_rests_on_it() {
    let (library, videos) = library_with_videos(&[2], &[]);
    let player = Rc::new(FakePlayer::default());
    let (window, root) = window(&library, &player);
    let view = shown_timeline(&root);
    let video = videos[0];
    let tile = tile_of(&view, video);

    // Each movement starts the wait over.
    hover(&view, video, 0.0);
    run_for(DWELL / 2);
    hover(&view, video, 1.0);
    run_for(DWELL / 2 + Duration::from_millis(50));
    assert_eq!(player.started(), 0, "not before the pointer rests");
    run_for(DWELL / 2 + Duration::from_millis(100));
    assert_eq!(
        *player.played.borrow(),
        [PathBuf::from(format!("/synthetic/{}.mp4", video.0))]
    );

    // The thumbnail stays until the first frame, in the same place.
    let bounds = tile.compute_bounds(&view).expect("bounds");
    assert!(!tile.has_video());
    player.last().first_frame();
    assert!(tile.has_video());
    assert_eq!(tile.compute_bounds(&view), Some(bounds));

    // Moving within the tile goes on playing it.
    hover(&view, video, 6.0);
    rest();
    assert_eq!(player.started(), 1);
    assert!(tile.has_video());

    // Leaving it, onto a photo, stops it at once.
    hover(&view, view.items()[0].id, 0.0);
    assert!(!tile.has_video());
    assert_eq!(player.held(), 0);
    rest();
    assert_eq!(player.started(), 1, "nothing plays over a photo");

    // Back on it, then out of the view: the same.
    hover(&view, video, 0.0);
    rest();
    player.last().first_frame();
    assert!(tile.has_video());
    controller::<gtk::EventControllerMotion>(&view, |_| true).emit_by_name::<()>("leave", &[]);
    assert!(!tile.has_video());
    assert_eq!(player.held(), 0);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn scrolling_stops_a_preview_and_starts_none() {
    let (library, videos) = library_with_videos(&[2, 9], &[]);
    let player = Rc::new(FakePlayer::default());
    let (window, root) = window(&library, &player);
    let view = shown_timeline(&root);
    let adjustment = view.vadjustment().expect("the scroll position");

    // Scrolling before the pointer rests: nothing starts.
    hover(&view, videos[0], 0.0);
    run_for(DWELL / 2);
    adjustment.set_value(adjustment.value() + 40.0);
    rest();
    assert_eq!(player.started(), 0);

    // GTK repeating the pointer's place as content scrolls under it
    // carries tiles under a still pointer: none starts.
    for _ in 0..5 {
        adjustment.set_value(adjustment.value() + 10.0);
        hover(&view, videos[0], 0.0);
        run_for(Duration::from_millis(20));
    }
    let (x, y) = tile_centre(&view, index_of(&view, videos[0]));
    move_to(&view, (x, y));
    adjustment.set_value(adjustment.value() + 1.0);
    move_to(&view, (x, y));
    rest();
    assert_eq!(player.started(), 0);

    // Playing, scrolling stops it at once.
    hover(&view, videos[0], 2.0);
    rest();
    assert_eq!(player.started(), 1);
    player.last().first_frame();
    let tile = tile_of(&view, videos[0]);
    assert!(tile.has_video());
    adjustment.set_value(adjustment.value() + 1.0);
    assert!(!tile.has_video());
    assert_eq!(player.held(), 0);

    // A preview whose tile scrolls away, then is recycled, stops too.
    hover(&view, videos[0], 3.0);
    rest();
    player.last().first_frame();
    adjustment.set_value(adjustment.upper());
    run_for(Duration::from_millis(100));
    assert!(
        descendants::<Tile>(&root)
            .iter()
            .all(|tile| !tile.has_video())
    );
    assert_eq!(player.held(), 0);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn one_video_plays_at_a_time_and_none_once_the_viewer_opens() {
    let (library, videos) = library_with_videos(&[2, 3], &[]);
    let player = Rc::new(FakePlayer::default());
    let (window, root) = window(&library, &player);
    let view = shown_timeline(&root);
    let (first, second) = (tile_of(&view, videos[0]), tile_of(&view, videos[1]));

    hover(&view, videos[0], 0.0);
    rest();
    player.last().first_frame();
    assert!(first.has_video());

    // The next one starts only once the pointer rests on it, and the
    // first stops as the pointer reaches it.
    hover(&view, videos[1], 0.0);
    assert!(!first.has_video());
    assert_eq!(player.held(), 0);
    rest();
    player.last().first_frame();
    assert!(second.has_video() && !first.has_video());
    assert_eq!(player.held(), 1);

    // Opening the viewer stops it.
    view.emit_by_name::<()>("item-activated", &[&(index_of(&view, videos[1]) as u32)]);
    run_for(Duration::from_millis(50));
    assert!(!second.has_video());
    assert_eq!(player.held(), 0);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_preview_stops_when_the_window_loses_the_focus() {
    let (library, videos) = library_with_videos(&[2], &[]);
    let player = Rc::new(FakePlayer::default());
    let (window, root) = window(&library, &player);
    let view = shown_timeline(&root);
    let tile = tile_of(&view, videos[0]);
    hover(&view, videos[0], 0.0);
    rest();
    player.last().first_frame();
    assert!(tile.has_video());

    // Another window takes the focus.
    let other = gtk::Window::new();
    other.present();
    run_for(Duration::from_millis(200));
    assert!(!window.is_active());
    assert!(!tile.has_video());
    assert_eq!(player.held(), 0);

    // Without the focus, resting starts nothing.
    hover(&view, videos[0], 1.0);
    rest();
    assert_eq!(player.started(), 1);
    other.close();
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn no_preview_plays_for_a_missing_original_or_in_the_trash() {
    let (library, videos) = library_with_videos(&[2, 3, 4], &[4]);
    library
        .missing
        .borrow_mut()
        .insert(videos[0], PathBuf::from("/home/user/Pictures/gone.mp4"));
    let player = Rc::new(FakePlayer::default());
    let (window, root) = window(&library, &player);
    let view = shown_timeline(&root);
    assert!(tile_of(&view, videos[0]).is_missing());

    hover(&view, videos[0], 0.0);
    rest();
    assert_eq!(player.started(), 0);

    // In the Trash, nothing plays; out of it, it does again.
    click(
        &view,
        index_of(&view, videos[1]),
        gdk::ModifierType::empty(),
    );
    assert!(press_shortcut(&window, "Delete"));
    run_for(Duration::from_millis(50));
    choose_in_sidebar(&root, "Trash");
    let trash = shown_timeline(&root);
    assert_ne!(trash, view);
    hover(&trash, videos[1], 0.0);
    rest();
    assert_eq!(player.started(), 0);
    choose_in_sidebar(&root, "Favourites");
    let favourites = shown_timeline(&root);
    assert_eq!(favourites, trash, "the same page");
    hover(&favourites, videos[2], 0.0);
    rest();
    assert_eq!(player.started(), 1);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn playing_videos_on_hover_is_a_setting_on_by_default() {
    let (library, videos) = library_with_videos(&[2], &[]);
    let player = Rc::new(FakePlayer::default());
    let (window, root) = window(&library, &player);
    let view = shown_timeline(&root);
    let tile = tile_of(&view, videos[0]);
    hover(&view, videos[0], 0.0);
    rest();
    player.last().first_frame();
    assert!(tile.has_video());

    // Turned off, the preview stops, and is stored so.
    WidgetExt::activate_action(&window, "win.settings", None).expect("settings");
    run_for(Duration::from_millis(100));
    let switch = descendants::<gtk::Switch>(&root)
        .into_iter()
        .find(|switch| {
            switch.is_drawable()
                && switch
                    .parent()
                    .is_some_and(|row| label_shown(&row, "Play videos on hover"))
        })
        .expect("the switch");
    assert!(switch.is_active());
    switch.set_active(false);
    run_for(Duration::from_millis(100));
    assert!(!library.play_videos_on_hover.get(), "stored");
    assert!(!switch.state());
    assert!(!tile.has_video());
    assert_eq!(player.held(), 0);

    // Off, nothing plays.
    choose_in_sidebar(&root, "Photos");
    let view = shown_timeline(&root);
    hover(&view, videos[0], 1.0);
    rest();
    assert_eq!(player.started(), 1);

    // Read as off, it stays off.
    let (library, videos) = library_with_videos(&[2], &[]);
    library.play_videos_on_hover.set(false);
    let player = Rc::new(FakePlayer::default());
    let (other, root) = self::window(&library, &player);
    let view = shown_timeline(&root);
    hover(&view, videos[0], 0.0);
    rest();
    assert_eq!(player.started(), 0);
    other.close();
    window.close();
    run_for(Duration::from_millis(50));
}

/// Frame times while scrolling 50,000 items at 1,250 px/s, the pointer
/// moving over the tiles all along, with previews on, then off, twice:
/// the `--profile` frame lines. Run alone, on an idle machine:
/// `tools/isolated cargo test --release -p glister-ui-gtk -- --ignored
/// --nocapture scrolling_frame_times`.
#[gtk::test]
#[ignore = "a measurement; run alone with --nocapture"]
fn scrolling_frame_times_with_previews_on_and_off() {
    const SPEED: f64 = 1250.0;
    const SCROLLING: Duration = Duration::from_secs(5);
    glister_profiler::enable();
    for on in [true, false, true, false] {
        let items = generate_items(50_000, 7);
        let library = Rc::new(SmallLibrary::new(items.clone()));
        for item in &items {
            if matches!(item.kind, MediaKind::Video { .. }) {
                library
                    .video_files
                    .borrow_mut()
                    .insert(item.id, PathBuf::from("/synthetic/clip.mp4"));
            }
        }
        library.play_videos_on_hover.set(on);
        let player = Rc::new(FakePlayer::default());
        crate::style::install();
        let window = crate::main_window::build_with(
            &test_application(),
            Rc::clone(&library) as _,
            None,
            None,
            None,
            player.play(),
            Rc::new(super::share::RecordingDesktop::default()),
        );
        crate::frame_profile::install(&window);
        window.set_default_size(1400, 900);
        window.present();
        run_for(Duration::from_millis(1500));
        let root = window.clone().upcast::<gtk::Widget>();
        let view = shown_timeline(&root);
        let adjustment = view.vadjustment().expect("the scroll position");
        let motion = controller::<gtk::EventControllerMotion>(&view, |_| true);
        eprintln!("previews {}:", if on { "on" } else { "off" });
        let last = Cell::new(None::<i64>);
        let frame = Cell::new(0u32);
        view.add_tick_callback(move |_, clock| {
            let now = clock.frame_time();
            if let Some(last) = last.replace(Some(now)) {
                let seconds = (now - last) as f64 / 1e6;
                adjustment.set_value(adjustment.value() + SPEED * seconds);
            }
            // A pointer moving along the middle of the view.
            frame.set(frame.get() + 1);
            let x = 300.0 + f64::from(frame.get() % 400);
            motion.emit_by_name::<()>("motion", &[&x, &450.0f64]);
            glib::ControlFlow::Continue
        });
        run_for(SCROLLING);
        assert_eq!(player.started(), 0, "none while scrolling");
        window.close();
        run_for(Duration::from_millis(400));
    }
}

/// Time from the end of the rest to the first frame drawn in the tile,
/// for a 1080p H.264 clip played by the real player, twice: the
/// `--profile` landmark. Run alone, on an idle machine:
/// `tools/isolated cargo test --release -p glister-ui-gtk -- --ignored
/// --nocapture preview_time_to_first_frame`.
#[gtk::test]
#[ignore = "a measurement; run alone with --nocapture"]
fn preview_time_to_first_frame() {
    use gstreamer::{self as gst, prelude::*};
    gst::init().expect("GStreamer");
    for element in ["playbin", "gtk4paintablesink", "x264enc", "mp4mux"] {
        if gst::ElementFactory::find(element).is_none() {
            eprintln!("skipped: GStreamer lacks {element}");
            return;
        }
    }
    glister_profiler::enable();
    let dir = tempfile::tempdir().expect("a temporary folder");
    let clip = dir.path().join("clip.mp4");
    let pipeline = gst::parse::launch(&format!(
        "videotestsrc num-buffers=150 ! \
         video/x-raw,format=I420,width=1920,height=1080,framerate=30/1 ! \
         x264enc speed-preset=ultrafast key-int-max=30 ! h264parse ! mp4mux ! \
         filesink location=\"{}\"",
        clip.display()
    ))
    .expect("an encoding pipeline");
    pipeline.set_state(gst::State::Playing).expect("encode");
    pipeline
        .bus()
        .expect("a bus")
        .timed_pop_filtered(gst::ClockTime::from_seconds(60), &[gst::MessageType::Eos])
        .expect("encoded in time");
    pipeline.set_state(gst::State::Null).expect("stop");

    let (library, videos) = library_with_videos(&[2], &[]);
    library.video_files.borrow_mut().insert(videos[0], clip);
    let (window, root) = super::small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let tile = tile_of(&view, videos[0]);
    for attempt in 1..=3 {
        hover(&view, videos[0], attempt as f32);
        let rested = Instant::now() + DWELL;
        let deadline = rested + Duration::from_secs(10);
        while !tile.has_video() {
            assert!(Instant::now() < deadline, "no first frame");
            run_for(Duration::from_millis(1));
        }
        eprintln!(
            "1080p H.264, hover {attempt}: first frame handed to the tile {:.1} ms after the rest",
            rested.elapsed().as_secs_f64() * 1000.0
        );
        run_for(Duration::from_millis(300));
        controller::<gtk::EventControllerMotion>(&view, |_| true).emit_by_name::<()>("leave", &[]);
        run_for(Duration::from_millis(300));
    }
    window.close();
    run_for(Duration::from_millis(50));
}
