# Progress

## Done
- 2026-12-03: plan and mockups validated (`docs/plan.html`), name Glister,
  organisation `open-glister`, workspace scaffold, logo concepts (`docs/logo/`).
- 2026-12-03: UI foundation (`ui_gtk`, `glister --demo`): window with frosted
  header (GSK blur), sidebar, virtualised timeline in Square, Whole and Mosaic
  styles with size slider, year scrubber with date bubble, hover card, light
  and dark with the system accent, `--profile` startup and frame landmarks.
  Runs on a synthetic 50,000-item source behind the `LibrarySource` trait.
  Measured (release, balanced profile, on AC, other builds running): first idle
  108-230 ms, median 120 ms; scrolling 91-101 fps at 3440x1440@100 and
  85-116 fps at 2880x1800@120 scale 2, in a headless GNOME Shell.
- 2026-12-03: m0-ui merged (bf19f19) after a gpt-6.2-sol review (4 fixes):
  frost mirrored across window edges so it stays even up to the edge, glass
  header controls. Same fix filed for Sustain (open-sustain/sustain#415).
- 2026-12-03: m0-media merged (c76dd6b) after a gpt-6.2-astra high review (4 fixes, 3
  declined): metadata reader (EXIF/XMP, Ultra HDR, Motion Photo, panorama), thumbnail
  cache (448 px JPEG q75, ~2.6 GB per 50k photos) and two-stage pool, `cargo xtask
  test-library`. Warm cache 7,956 thumbnails/s; cold 31/s at 8 renderers (glycin decode
  dominates: 45 ms vs 13 ms with zune-jpeg), so a first full import takes ~27 min.
- 2026-12-03: hover card arrow frosted with the card (`GlassPopover`), side margins equal
  the tile gap, round glass window buttons.
- 2026-12-03: m0-store merged (d39abce): domain model, SQLite schema v1,
  read-only Shotwell import.
- 2026-12-03: M0 integration (branch m0-integration): `glister --library-root DIR
  --import-shotwell PATH` imports read-only (root recorded once, in the database under
  `$XDG_DATA_HOME/glister/`), then `glister` browses the library: timeline and hover card from the
  store on a library thread, thumbnails from the pool per visible tile plus one screen of prefetch
  in the scroll direction. A background indexer reads every file once (schema v2,
  `file_facts_read`): capture time with offset, size, pixel size, camera, exposure, GPS, video
  size and duration; Shotwell re-imports never overwrite them, but Shotwell's orientation
  (rotations made there) stays authoritative. The timeline reloads 1 s after a batch changed it,
  keeping the item at the top of the view in place. One glib (gtk4 0.11). `cargo xtask
  synthetic-shotwell` and an end-to-end test (originals and Shotwell db byte-identical after).
  Cached thumbnails decoded black with jpeg-encoder's optimised Huffman tables (non-interleaved
  scans, misread by zune-jpeg 0.5): now standard tables, cache layout v2.
  Reviewed by gpt-6.2-astra high: 4 fixes (Shotwell rotations, root recorded only after a useful
  import, non-UTF-8 paths, prefetch capped under the pool queue), 4 declined (see below).
  Measured (release, balanced, on AC, load average 10-12 from other builds, headless GNOME Shell
  3440x1440@100, default 1400x900 window, synthetic 52,000 items): warm start first idle
  112-135 ms, first screen of thumbnails 138-161 ms (47 tiles), timeline read 35-54 ms;
  cold thumbnail cache first screen 1.6-1.8 s; scrolling at 1,250 px/s 90-111 fps in Mosaic,
  Square and Whole; style switch to every tile showing its thumbnail 4-5 ms from disk cache,
  under 1.2 ms from memory. Indexing 52,000 files: 22 s. Full cache: 1.3 GB, 26.5 min to render.
  Real Shotwell library (counts only): 51,595 items, 5,265 events, 34 tags, all under one root;
  import 579 ms, re-import 339 ms.

- 2026-12-03: faces-core (#37, engine only, no database or UI): `glister-faces` crate
  (YuNet + SFace on Debian's libonnxruntime 1.23 through `ort` 2.0.0-rc.15 `load-dynamic`,
  alignment, quality, pure assignment and clustering with user corrections, property test),
  `glister-faces-worker` (JSON lines, SCHED_IDLE + idle I/O, pause/resume),
  `cargo xtask fetch-models` (`docs/models.md`). Measured on public NASA photos (10–21 MP,
  Juniperus, balanced, AC, not idle: load average 4–12 from other agents): decode
  65–135 ms, detect 18–42 ms, embed 10–14 ms per face; decode scales only 2× at 4 threads,
  so a 50k backfill would take about an hour, not the study's 12 min. Recompute of 10k
  faces: 0.6 s. Provisional: re-measure with `face_throughput` on an idle machine.

- 2026-12-03: people-store (#37 step 2, branch `people-store`, no UI): schema v3 (`face_index`
  with the off-by-default setting and the face id high-water mark, `persons`, `faces`,
  `face_rejections`, `face_suggestions`, `face_scans`) mirroring `FaceSet` exactly; machine passes
  refused if they change a user fact; delete-all in one transaction with `secure_delete` and a WAL
  checkpoint. `glister-face-scanner`: worker supervision (batches of 64 photos, one transaction
  each with the recompute, pause on battery via UPower with a sysfs fallback, one restart after a
  crash, clean stop), started by `glister` when People is on. `glister --people-scan`,
  `--people-stats`, `--people-delete`, `--models DIR`. All connections take the write lock up
  front (immediate transactions) and migrations tolerate a concurrent opener. Measured (release,
  balanced, on AC, not idle: load average 5–11 from other agents): 306 synthetic photos plus the 6
  NASA photos scanned at 13.3 photos/s with 4 worker threads; one 64-photo batch at 10,000 stored
  faces 673 ms, of which recompute 655 ms and load 7 ms (the write lock is held that long).
  Faces: "ignore" and "not a face" keep a user's name (hidden, unused) so "restore" brings it
  back; rescans index faces by photo. Reviewed by gpt-6.2-astra high: fixed secure_delete on every
  connection (rescanned embeddings lingered), delete-all reports a busy WAL checkpoint, the scanner
  stops within 5 s once People is off, merge into a deleted person refused, consistent face-set
  reads, scan counts exclude the Trash, injectable power probe (tests hung on battery). Declined:
  two scanners at once (window plus CLI: duplicate work only), non-UTF-8 `--models` (worker's
  pre-existing argument parsing), concurrent first creation of a non-WAL database.
  Open: faces a new embedder misses keep the old analysis until box re-embedding (`Embed`) is
  supervised, with box drawing; recompute under the write lock grows as n² (655 ms at 10k faces).

- 2026-12-03: people-ui (#37 step 3, branch `people-ui`): Settings (People off by default, a
  one-line "stays on this computer" note, scan progress, "Delete all face data" with confirmation,
  which also erases the face crops), a People sidebar entry while on, the People overview (named
  people, "Who is this?" groups with "Is this X?", hidden people), a person page (their photos in
  the timeline layout, or their faces; rename, merge with confirmation, hide), a group page (name
  all or a selection, Yes/No to the suggestion), corrections on a face selection (confirm, not them,
  move to someone, not a face, ignore) and in a photo's faces dialog (from a face or the timeline's
  context menu), where a dragged box adds a face (#57). One frosted note for every message. Face
  crops: 256 px squares cut from the full decode (`decode_photo`) on two threads, cached in
  `$XDG_CACHE_HOME/glister/faces`, requested only for faces in view. Changes go to a writer thread
  whose connection waits up to two minutes for the scanner's write lock, then one recompute per run
  of changes; reads stay on the library thread (WAL). Schema v5: hidden people, failed scans.
  Scanner: stays up and rescans on request (People turned on, a face drawn), embeds drawn boxes with
  `Embed`, and a photo alone in a worker that dies twice is recorded as failed, skipped until the
  embedder changes and counted by `--people-stats` (#55); three deaths with nothing analysed stop
  the scan. Verified headless (Xvfb, isolated HOME, synthetic library plus the NASA photos, light
  and dark), including the real worker embedding a drawn box. View switch, release `--profile`, Xvfb
  software rendering, on AC, balanced, load average 1.9–2.1: first paint after a switch, 5–13
  switches per page, means 20.3 ms (photos), 26.5 (person), 26.6 (People), 28.7 (settings), worst
  39.8; in the first session, single first visits took 72 ms (person) and 204 ms (settings, right
  after the menu's popover; 40 ms in the next session). Cross-review not run: Codex's usage limit
  was reached (resets 18:59); a self-review fixed a crop cut during "delete all" being cached again.
  Open: a correction still waits behind the scanner's batch recompute, which holds the write lock
  and grows as n² (#56 stays open); a 5 s busy timeout on the scanner side means a very long user
  recompute can stop a scan until the next rescan request.
  The window never drops People, so the scanner's stop-on-drop never ran: quitting lost the last
  unstored batch, scanned again at the next launch. `main` now stops it once the application has
  quit, waiting at most 5 s to store what it found (#62). Headless check, 30 synthetic photos and
  a stand-in worker taking 0.3 s a photo, Ctrl+Q after 5 s: 16 scans stored (0 before), exit 1.2 s
  after the key.

- 2026-12-03: M0 re-measured on an idle machine (release cb692b4, synthetic 52,000 items, headless
  GNOME Shell, **on battery, balanced**: the earlier figures were on AC, so the two sets do not
  compare directly; load average 1.7–2.0 before each run, 1.7–2.8 after). Warm start to first
  idle 128–161 ms (median 153) at 3440x1440@100 and 127–175 ms (median 156) at 2880x1800 scale 2,
  within the 225 ms budget. First screen of thumbnails, warm cache: 112–144 ms default window,
  117–133 ms maximised, 112–176 ms at scale 2; cold cache: 1.62–1.73 s (47 tiles, default window).
  Scrolling at 1,250 px/s, per-second windows min / median: default 1400x900 window Mosaic 92 / 97,
  Square 90 / 96, Whole 88 / 95 fps; maximised 3440x1440 Mosaic 82 / 87, Square 71 / 79, Whole
  70 / 86 fps; scale 2 Mosaic 83 / 93, Square 75 / 85, Whole 76 / 82 fps. Every configuration
  has single frames of 35–64 ms. With a cold cache (renderers busy) the default window drops to
  50–96 fps (median 67). Style switch: first paint 4–24 ms from disk, 0.6–2.4 ms from memory,
  within the 50 ms budget.

- The five audit fixes preserve both photos' Shotwell edits across ID reuse (schema v3),
  record the root in the import transaction, show library-open errors in the window,
  dismiss stale hover cards on timeline replacement and display exact shutter times.
  Five interleaved release runs against the parent on 52,000 synthetic items, balanced
  on AC, gave median first import 291 → 293 ms and re-import 270 → 218 ms (one-minute
  load 4.4–4.7). Under Xvfb the timeline read took 43.0 → 40.4 ms and grouping took
  0.68 → 0.71 ms (load 3.0).

- 2026-12-03: fast cold thumbnails (#2, branch fast-decode): JPEG originals render in process
  through `jpeg-decoder` (pure Rust, `forbid(unsafe_code)`, panics caught), decoded at 1/2 or 1/4
  scale by a reduced inverse DCT, then ICC to sRGB with moxcms and EXIF orientation as glycin does;
  every other format, and any JPEG it declines, still goes through glycin. Why glycin was slow
  (scratch benchmark, under load): orienting and colour-converting the full frame on our side cost
  a third of its time, and one loader process per decode instead of a shared one barely helped
  (26 → 29/s at 8 threads). Matches glycin on 399
  synthetic and 6 public photos within half a level of colour shift and 34.5 dB PSNR or better
  (the cache's own q75 encoding costs 31–36 dB). Measured on AC, balanced, load average 2.0–2.5
  before each run, 2,000 sampled items: cold 28 → 343 thumbnails/s at 8 renderers, 51 → 481/s at
  16, CPU per thumbnail 124 → 33 ms; a 52k first import renders in about 2.5 min instead of 31.
  Cold first screen 1.60–1.74 s → 307–330 ms. Scrolling while rendering, default window:
  51–105 fps (median 74) → 85–103 fps (median 98), the same as with a warm cache (84–105), so
  renderers stay at normal priority. Faces (#50) gain nothing yet: full-size decodes stay with
  glycin, because this decoder has no SIMD and is slower at full size (100–180 ms against
  60–140 ms on the 10–21 MP NASA photos).
- 2026-12-03: places (#26, crate only, not wired into the UI): `glister-places` names the
  nearest populated place, region and country offline from GeoNames `cities5000` (CC BY 4.0,
  attribution for the About dialog in `docs/places.md`). `cargo xtask fetch-places` downloads
  pinned Internet Archive captures (GeoNames changes daily) and builds `places/places.bin`:
  69,987 places, 2.6 MB, an implicit k-d tree over unit-sphere points, so the antimeridian and
  poles need no special case; no place within 100 km gives `None`. Measured (release, balanced,
  on AC, load average 2.6–5.0): load 1.3–1.5 ms warm, lookup 0.2–0.44 µs median, 1.5 µs p99.
- 2026-12-03: viewer (#8, branch `viewer`): a double-click or Enter on a tile opens
  the picture inside the main window, growing from its tile under the frosted header; back, Esc,
  ←/→, Home/End and a filmstrip (on hover near the bottom edge) move through the view it came from
  (timeline order, or a person's photos). The header hides after 1 s; ⓘ shows the hover card's facts.
  Fit by default, 100 % on double-click and Ctrl+scroll or pinch around the pointer, drag or scroll
  to pan. Videos show their poster and duration. The cached thumbnail shows at once; two picture
  threads decode the original with glycin, keep the current picture and its neighbours, and
  prefetch the neighbours in the direction of travel once the current one has arrived. The
  "Faces in this photo" dialog became the viewer's faces mode: the same boxes, names, menu and
  drag-to-add over the full picture, with the hint over its bottom; a face card opens it directly.
  Esc and every back button share one path: faces mode → viewer (or where it was opened from),
  viewer → its view, person or group → People, Settings → the previous page; Photos and People
  stay put; popovers and dialogs close first.
  Measured (release, headless GNOME Shell 3440x1440@100, default 1400x900 window, synthetic
  52,000 items, warm thumbnail cache, AC, balanced, load average 2.1–4.7 from other agents,
  3 runs): open to first frame 3.4–3.9 ms, 11.6–15.8 ms on a run's first open; open to full
  resolution 62–78 ms, 102–116 ms on a run's first open (budget 100); next/previous with the
  neighbour prefetched 21–32 ms, 5–7 ms back to a picture already shown (budget 50); close to
  first frame 3.0–3.8 ms. Decoding a 12.5 MP JPEG takes 41–99 ms on a picture thread. Each new
  12.5 MP picture costs one 16–24 ms paint for its GPU upload, the same with premultiplied RGBA
  or without mipmaps. Cross-review not run: Codex's usage limit was reached again.
  Open: a screen-sized texture, with full size only when zooming, would cut that upload; the
  video poster is the cached thumbnail, enlarged; Enter opens the hovered or last-clicked tile, as
  the grid has no keyboard cursor yet.

- 2026-12-03: viewer fill (branch `viewer`): around a picture that does not fill the viewer, the
  same picture, blurred and dimmed, covers the view, its edges mirrored as the frosted glass does
  so they do not darken; in faces mode too. It is made once per picture from the cached thumbnail
  into a 192 px texture the view stretches, so no frame blurs anything. It follows the open and
  close fades; on next/previous it changes with the picture; if the thumbnail comes later, it fades
  in. Settings → Viewer → "Blurred background around pictures", on by default, stored in the
  library (schema v6 `preferences`); off gives the plain backdrop. The Settings page now exists
  without People too.
  Measured as for the viewer above (2 runs, load average 2.1–3.9; a third run under a load spike
  had moves up to 60 ms): the fill takes 1.1–4.9 ms on the UI thread, 29–37 ms for a session's
  first, which sets up the GPU pipeline, so on opening it is made after the first frame. Open to
  first frame 3.3–4.2 ms, 13.2–13.5 ms on a run's first open (unchanged); open to full resolution
  62–78 ms, 120–128 ms on a run's first open (102–116 before); next/previous prefetched 24–37 ms
  (21–32 before; budget 50); close 3.3–4.4 ms.

- 2026-12-03: main face (#60, branch `cover-face`): "Use as main face" on one selected face of a
  person's Faces page, and in the viewer's face menu for a named face; the People card then shows
  that crop. "Use automatic main face" (in the page's bar while a choice stands, in the menu on the
  chosen face) goes back. Choosing a face confirms it as the person's, so it is a user fact no
  scan, recompute or model change removes. Schema v7: `persons.main_face_id` (foreign key, set to
  NULL when the face is deleted); a correction that gives the face to someone else, rejects it,
  marks it not a face or ignores it clears the choice; in the Trash the automatic face stands in.
  The overview query (release, 300 people over 10,000 faces, AC, balanced, load average 3.4–4.9):
  11.9–12.8 ms, against 11.9–12.4 ms before. Verified headless (Xvfb, isolated HOME, NASA photos,
  light and dark, across a restart). After a gpt-6.2-astra high review (1 fix, 2 declined): a
  "Use as main face" stored after a correction of that face (e.g. "Not them" queued first) changes
  nothing and says the face changed meanwhile, instead of undoing the correction.
- 2026-12-03: header actions in one place (branch `cover-face`, AGENTS.md "Header layout"): a
  view's actions are centred in the header (`HeaderActions`), between the sidebar toggle, back and
  title at the left and the menu and window buttons at the right. The person and group pages lose
  their in-window bars: the selection count, the face corrections, "Use as main face", Rename,
  Merge, Hide and the group's suggestion now sit there. Every action button is as tall as the
  toggle groups (28 px, one stylesheet rule). When the window is too narrow, the last buttons fold
  into a "More actions" menu in the place of the first folded one; only then does the title
  shorten. View switches (release, AC, balanced, load average 3.1–5.6, 6 rounds): person
  1.33 ms median against 0.79 ms before (the header's items are re-parented), people and photos
  unchanged within 0.1 ms; first paint unchanged (person 13.1 ms against 12.4 ms).
  Reviewed by gpt-6.2-sol: 3 fixes (the menu's entries held its button strongly, an open menu
  outlived a change of view, a long name in a group's question widened the header).
- 2026-12-03: selection (#15, branch `selection`): on Photos and a person's Photos page, a click
  selects one picture, Ctrl+click toggles, Shift+click selects from the anchor (Ctrl+Shift adds),
  a click on a month's header selects the month (Ctrl adds), a rubber band from empty space or a
  drag adds what it covers and scrolls near the edges, Ctrl+A selects all (even from the
  sidebar, not in a text field), Esc clears before going back. Double-click and Enter still
  open, without changing the selection. The selection holds item ids (`selection.rs`, pure, unit
  tested), so it survives resizes, size and style changes and timeline reloads. Selected tiles
  get an accent outline and tint and a check badge (CSS only, no offscreen); the hover card shows
  only over a selected picture. One action list (`selection_actions.rs`: Open, "Faces in this
  photo…", Select all, Select none) feeds both the header ("N selected", clear, then the actions
  that apply) and the context menu (right-click, Menu, Shift+F10; on an unselected picture it
  first selects only that one). Landmarks: `selection: N selected, shown in` 0.2–0.7 ms, 52,000
  included. Scrolling (release, headless GNOME Shell 3440x1440@100, default window, synthetic
  52,000 items, 1,250 px/s up then down through 2024, AC, balanced, load average 1.4–2.0 before
  each run, 3 interleaved runs each), median fps per run: before 97.4–98.5, nothing selected
  95.0–97.9, 9,589 selected 93.9–98.0, all 52,000 selected 96.4–99.5; layout 0.19 → 0.38 ms and
  paint 1.26 → 1.82 ms per frame with 9,589 selected. Reviewed by gpt-6.2-sol: 1 fix
  (Ctrl+Shift+click without an anchor replaced the selection), 2 declined (a Ctrl-drag starting
  on a selected tile, Esc during a drag). Not done: only month headers exist, so no day headers
  to click; a press on a selected picture selects only it at once (not on release, so dragging a
  selection will need that when drag and drop comes).
- 2026-12-03: header, view controls at the right (branch `header-right`, AGENTS.md "Header
  layout"): Photos/Faces, Square/Whole/Mosaic, the thumbnail size and the viewer's faces and ⓘ
  toggles leave the centred `HeaderActions` for a right-hand slot before the spinner, the menu
  and the window buttons (`header::view_controls`); only actions stay centred. The slot is as
  tall as the toggle groups (28 px) and never shrinks: in a narrow window the actions fold into
  ⋮ first, then the title shortens. The Photos/Faces switch follows the thumbnail controls, so it
  stays put when they hide (from the gpt-6.2-sol review, its one finding). View switches (release, Xvfb, AC, balanced, load average
  2.3–5.6, 2 interleaved sessions of 6 rounds each, medians): person 1.33 → 1.31 ms, people
  0.57 → 0.63 ms, photos 0.46 → 0.47 ms; first paint person 16.7 → 17.0 ms, photos 26.9 →
  27.1 ms.
- 2026-12-03: favourites and albums (#10, decision in #22, branch `favourites`), in the database
  only, never written to files. Schema v9 rebuilds `albums` with AUTOINCREMENT (a deleted
  album's id is never reused, for undo, #16) and a non-empty name; the store changes a set of
  items in one call and one transaction (`set_favourite`, `create_album`, `add_to_album`,
  `remove_from_album`, `rename_album`, `delete_album`), returning what changed. A heart toggles
  favourites from the selection (header, context menu), the viewer's header and Ctrl+D
  (GNOME's bookmark shortcut): it adds until all of the selection is a favourite, then removes.
  Tiles and the viewer's filmstrip show a small white heart at the bottom right; the hearts are
  bundled symbolic icons (`ui_gtk/resources`), as Adwaita has none. The sidebar lists
  Favourites, the albums by name and "New album"; Favourites and an album show their pictures
  in the timeline grid, in its order, with a hint while empty. "Add to album…" picks an album or
  names a new one; an album's page adds "Remove from album", "Rename…" and "Delete album…",
  whose confirmation says the pictures stay. A change shows at once everywhere, without
  reading the timeline again. Every timeline now starts in Mosaic, the person page included.
  Landmarks (release, demo 50,000 items, Xvfb, AC, balanced, load average 34–43 from other
  builds): `favourites: N items added/removed` 2.3–3.3 ms for all 50,000 (one 12 ms outlier),
  `selection: 50000 selected` 0.5–0.7 ms, `view: collection switched` 0.9–2.0 ms, first paint
  29–58 ms against Photos' 22–25 ms in the same run (the first opening lays out 1,500
  favourites and loads their thumbnails). Not done: album covers (no albums overview yet),
  the inspector's album chips, undo (#16). (No "Flagged in Shotwell" album: #22 settled on
  the import's mapping, flagged or five-star to favourite.)
- 2026-12-03: the Trash (#13, branch `trash`, on `favourites`), no migration (reading the Trash
  takes 1.2 ms and the 30-day check 2.5 ms at 50,000 items without an index). Delete, the
  header's trash button or the context menu moves the selection, or the picture viewed, to the
  Trash with a note and no question; the viewer moves on to the next picture. The store sets
  `trashed_at_unix` for a set of items in one call (`move_to_trash`, `restore_from_trash`),
  returning what changed, for undo (#16). The Trash in the sidebar shows its count; there,
  Restore, "Delete permanently…" and "Empty Trash…" apply, and Delete deletes for good.
  Deleting for good always asks with a count, Cancel the default, and runs on the library
  thread (`app/src/trash.rs`): per item, the file (a regular file under the canonical library
  root only, never a symbolic link, a folder or a stored path with `..`), then the record in the
  same transaction (chunks of 256, one transaction each), then its thumbnail; a missing file
  loses its record, a refused or failed one stays in the Trash and the note counts it. After the first timeline read, items trashed 30
  days or more ago go the same way; a Trash date in the future counts as just trashed, and a
  clock set back deletes nothing. Landmarks (release, demo 50,000 items, Xvfb, AC, balanced,
  load average 2–11 from another agent's build): `trash: 50000 items moved` 6.3–8.8 ms,
  `restored` 8.6–10.6 ms, `deleted for good` 14.4 ms (the demo's in-memory source), `trash:
  50000 items shown` 0.9–1.1 ms, collection first paint 25–26 ms. Not done: undo (#16), the
  freedesktop trash, a trash button in the viewer, Live/Motion companions (not modelled).
  Since sidecars (#27): the file's `<file name>.xmp` goes after the file, from the same
  canonical folder and only as a regular file; one that stays does not keep the item.

- 2026-12-03: values corrected in Shotwell are kept (#49, branch `shotwell-import`). Schema v8
  (`media_items.edited`): capture time, place, title and comment each carry a "set by the user"
  mark. A file's first read compares the imported (Shotwell) value with the file's: agreeing, the
  file's wins (with its UTC offset); contradicted or absent from the file, Shotwell's stays, marked,
  and no later read replaces it (the #27 sidecar will write it). A re-import replaces a value only
  where Shotwell's changed since. Times agree when some instant fits both: Shotwell's wall clock in
  this computer's zone against the file's wall clock read in that zone (both instants in the hour
  that repeats, the clocks either side of the skipped hour) or the file's own instant (XMP, or an
  EXIF offset Shotwell ignores). Places agree within 1e-5° (about a metre); comments as Shotwell
  reads them (line breaks as spaces, cut at 1,024 bytes). Shotwell's `has_gps` at 0, 0 is no place
  (gexiv2 sets it for altitude-only GPS data). The reader now gives titles (XMP `dc:title`
  x-default, `photoshop:Headline`, one line), comments (EXIF `UserComment`: ASCII, UCS-2 in the
  file's byte order, undefined as UTF-8, to the first NUL) and a video's capture time (container
  creation time, on this computer's clock without an offset, as Shotwell shows it; no file-time
  fallback). `--import-shotwell` now also reads the new files and prints what it kept. The synthetic
  library gains titles, comments and clip times; the synthetic Shotwell database gains moved
  times, hand-dated photos, placed photos, titles and notes, checked end to end across reading,
  restart and re-import. Checked on the real library in an isolated home: Shotwell's database
  byte-identical (size, mtime, SHA-256) afterwards. Values Shotwell read from tags Glister does
  not read (EXIF IFD0 `DateTime`, IPTC Caption or Headline) count as corrections. Cross-review
  not run: Codex's usage limit was reached mid-review; self-reviewed.
- 2026-12-03: a re-import keeps a favourite set or cleared in Glister (branch `shotwell-import`,
  for the favourites branch). Schema v8 also records Shotwell's favourite mark at the last import
  (`shotwell_items.favourite`, filled from the item's own value, which only Shotwell set until
  now); a re-import changes an item's favourite only where Shotwell's mark changed since.
- 2026-12-03: a re-import keeps the Trash as Glister's user left it (branch `shotwell-import`,
  found by the app Trash branch): it restored every item Shotwell had not trashed. Schema v8 also
  records whether Shotwell had the item in its trash at the last import (`shotwell_items.trashed`,
  filled from the item's own Trash); a re-import changes the Trash only where that changed, and
  an item newly in Shotwell's trash enters the Trash at the import's time.
- 2026-12-03: import from Shotwell in the window (#3, branch `shotwell-import`). A library with no
  items opens "Import from Shotwell" (also in the main menu): Shotwell's library looked for at
  `~/.local/share/shotwell/data/photo.db`, then the Flatpak's; its photos, videos, events and tags
  counted, the folder it is imported from, and a "Don't touch my files" note. Not found, the page
  says where it looked. Import (centred in the header) runs on the library thread: the database's
  size, mtime and SHA-256 (and its `-wal`'s) noted, the import, the same checked again; a progress
  bar names each step, and the page then says what was imported and whether Shotwell's library is
  unchanged. An empty library takes the deepest folder holding all of Shotwell's items as its root.
  The timeline fills in, and an indexer that runs one at a time and looks again when asked while
  running reads the new files. A first run creates the library before its threads open it: two
  connections cannot create one SQLite database at once (the second's switch to WAL fails with
  "database is locked"; seen on the first screenshot run). Tests: the flow in widget tests (found,
  progress, report, Show Photos, timeline filled; not found; Esc), and the whole window over the
  library store on a synthetic Shotwell database (Shotwell's fingerprint equal before and after,
  files read). Synthetic run, 250 items: imported in under 0.1 s. The window was not run on the
  real library.
- 2026-12-04: review fixes (branch `shotwell-import`). Shotwell's database is read from a private
  copy (`photo.db` and its `-wal`, the copy retried once if they changed meanwhile), by the window
  and `--import-shotwell` alike: a WAL-mode database gets no new file beside it. Schema v8 also
  records Shotwell's raw values at the last import (`exposure_time` in Unix seconds, place, title,
  comment); a re-import compares them, not converted times, so a changed time zone moves nothing.
  A value Shotwell changed is taken unmarked and its file compared once more (agreeing, the file's
  value and offset return); a value Shotwell cleared is cleared, marked. Upgrading from v7 queues
  read Shotwell items for that comparison. An import that adds items asks the face scanner to look
  again. An empty first `--import-shotwell` succeeds. The import page opens by itself only when the
  library has no item at all, Trash included.

- 2026-12-03 (branch `sidecars`, #27 sidecar part): edited capture times go to an XMP sidecar,
  `photo.jpg.xmp` (darktable, digiKam and Immich's name; `photo.xmp` would be ambiguous for
  RAW+JPEG pairs), as `exif:DateTimeOriginal` and `photoshop:DateCreated` (MWG), with the UTC
  offset when known. The original is never opened for writing. New crate
  `glister-metadata-writer`. An existing sidecar is edited as text at byte ranges found with
  roxmltree, and a malformed one, or one in a form it does not edit, is refused and left as it
  is. The replace goes through a temporary file in the same folder, `fsync`, a check that the
  sidecar did not change (one retry), `rename` (no-clobber for a new one) and an `fsync` of the
  folder. It refuses symbolic links, hard links, another owner and folders outside the root.
  Schema v10 records what each sidecar was last written with: an edited capture time that
  differs is due, so a write lost to a crash happens at the next start. A writer thread runs
  after a date change and after each indexer run. A failed write stays due but waits for the
  next start; it logs counts only. Reading a file reads its sidecar too: a sidecar date that
  differs from the file's and from what Glister last wrote there fills in a capture time the
  library holds no edit for, over the file and a Shotwell import (a lost database can be
  rebuilt). An edit the library holds stays, and a stale mirror never overrides a newer
  Shotwell correction that is compared with the file again. Measured (release, ext4 NVMe,
  balanced, on AC, load average 10-12 from other builds): a year set on 5,000 items 11 ms,
  their 5,000 sidecars 3.0 s in the background.
  Not done: removing Glister's date from a sidecar (undo, #16), title and comment (`dc:title`
  and `dc:description` are language alternatives, a form `xmp_text` does not edit yet), copying
  the sidecar's xattrs and ACLs on replace, deleting the sidecar with its file when the Trash is
  emptied (the Trash branch left the place marked in `delete_file`).

- 2026-12-04: "No date" and "Recently imported" (#19, branch `views`). Schema v11 adds
  `media_items.import_batch`: the Unix second the import that brought the item in started.
  A Shotwell import stores Shotwell's own `import_id`, which is that second
  (`ImportID.generate`), so its imports, old scan sets included, stay apart; a re-import
  refreshes it, and a row without one (0) falls back to its own `time_created`. Items from
  before v11 get an estimate until the next Shotwell import: runs of import times less than
  10 minutes apart. Timeline entries say whether the item is dated and its import. Recently
  imported lists every item, newest import first, each import under a header with its local
  date and time and counts; within an import, the timeline's order. No date lists the items
  without a capture time the same way, and hides from the sidebar (with its count while shown)
  once none is left, as Shotwell's "No Event"; its page then says so. A header selects its
  import; Ctrl+A and Ctrl+Shift+D date a batch, which then leaves No date. Both take their
  items from the timeline (trashed items excluded), as Favourites does: no query. The demo
  library now has 1,000 undated scans in sets of 40-140 and an import per 30-day period.
  Measured (release demo, 50,000 items, Xvfb, AC, balanced, load average 1.7-2.2, 3 sessions
  of 6 rounds): Recently imported (315 imports) `shown` 3.0-5.0 ms, first paint medians
  27.6-29.1 ms, max 34.3 ms; No date (1,000 items, 11 imports) `shown` 0.33-0.43 ms, first
  paint medians 22.0-23.3 ms. The first page showing a heart takes 140-170 ms to paint, the
  heart icon's first render: the new demo's first Photos screen has no favourite, so this now
  lands on the first visit of No date or Favourites (same code with the old demo data: 51-58
  ms, the parent 51-68 ms). Against the parent (33f461d, interleaved, load average 2.7-7.4):
  Photos first paint median 21.8-22.0 ms against 22.0 ms, month grouping at startup 1.9 ms
  against 1.5-1.9 ms. Not done: phone and folder imports set `import_batch` when they exist;
  undo (#16).
- 2026-12-04: undo (#16, branch `undo`), no migration. One history per session, in memory:
  favourites, adding to and removing from an album, creating, renaming and deleting an album,
  moving to and restoring from the Trash, and date changes. Each entry is the inverse of what
  the store reported changed, so undo never touches the other items. A deleted album comes
  back with its id and its pictures (`delete_album` returns them, `restore_album` inserts the
  same id); dates come back exactly, with their edited marks (`restore_capture_times`, one
  `UPDATE … FROM json_each` for any number of items, 5,000 items well under the test's 2 s).
  Ctrl+Z undoes and Ctrl+Shift+Z redoes, outside text fields; the note after an action carries
  an Undo button, and undo or redo says what it did ("Undid: moved 3 photos to the Trash.").
  Favourites, renames and new albums have no note, so they take the button away. The changes
  the history follows, undo, redo and deleting for good included, run one at a time in the
  order asked, so Ctrl+Z right after an action undoes that action once stored; a note's button
  undoes its own action only, and goes as soon as another change is asked. Deleting for
  good and emptying the Trash stay irreversible: the deleted ids leave every entry at once
  (`media_items` ids can be reused by a later import), an entry left with no item leaves the
  history, and nothing is recreated. Imports are not undoable. Redoing a restore restarts the 30-day Trash clock.
  Sidecars follow: a date undone to another edit is written again; one undone to no edit takes
  Glister's date back out (`metadata_writer::remove_capture_time`), only where the value is
  the one Glister wrote, checked by parsing again. A sidecar left exactly as Glister's empty
  template is deleted, after the same unchanged-since-read check as a replace; any other keeps
  its other content (the namespace declaration Glister added stays). Not done: undo across
  restarts, a history list, pausing the note while hovered (tags: see the entry below).
- 2026-12-04: tags (#11, branch `tags`), a tree. Schema v14 adds
  `tags.parent_id`; Shotwell's `/A/B` paths become a parent and a child. Each Shotwell tag name
  maps to the Glister tag it became (`shotwell_tags`), so a tag renamed in Glister is still the
  one a re-import finds, and Shotwell's links are kept apart, by Shotwell name
  (`shotwell_item_tags`), so a re-import adds a link only when Shotwell's is new. The store
  changes a set of items in one call and one transaction (`create_tag`, `add_tag`, `remove_tag`,
  `rename_tag`, `delete_tag`, `restore_tags`), returning what changed; deleting removes the
  subtree and restoring brings back the same ids and links. "Add tag…" (Ctrl+T, Shotwell's
  "Add Tags…" shortcut, also in the viewer) picks a tag, shown with its parents, or names a new
  one at the top; `|` is not allowed in a typed name (an imported one, or one an undo brings
  back, keeps it). The sidebar lists the tags as an indented,
  always expanded tree (the hierarchy stays visible without disclosure clicks, as digiKam's
  tag tree; the tree is small next to the timeline). A tag's page shows its own pictures, out of
  the Trash, with "Remove tag", "Rename…" and "Delete tag…", whose confirmation counts the
  pictures with it or a tag under it, those in the Trash included, and says they stay. The viewer's ⓘ panel lists the
  picture's tags. Add, remove, rename, delete and the new tag are undoable. Sidecars: an item's
  tags are edited when their paths differ from Shotwell's for it (renaming or deleting a tag
  Shotwell gave counts); edited items get `dc:subject` (leaf
  names) and `lr:hierarchicalSubject` (`A|B` paths) as an `rdf:Bag`, edited as text like the
  dates and verified by parsing again. Keywords another program wrote stay; schema table
  `sidecar_keywords` records which values Glister added (claimed before each write, recorded
  after it, so a stop in between loses nothing), and only those are taken back out, so an
  undone edit leaves the sidecar as it was. Shotwell-only tags are never written. Not done:
  creating a tag under another in the UI, reading sidecar keywords back into tags, search (#12),
  tag colours, drag and drop. A re-import brings a tag deleted in Glister back, with all its
  Shotwell links, as before this branch: a known limitation (see Known limits).

- 2026-12-04: folder import (#6, #7, branch `folder-import`). Main menu "Import from Folder…"
  (GTK folder chooser; `win.import-from` takes a path for tests and future device rows). A library
  without a folder first asks for one (AlertDialog, then a chooser opened on Pictures). The scan
  skips hidden entries, symbolic links, `.xmp` sidecars and the library folder, and counts new,
  already in the library (Trash included), repeated in the folder, unsupported and unreadable
  files. Exact duplicates: SHA-256 (schema v12 `media_items.content_hash`, 32-byte BLOB), computed
  only for files whose size the library or the folder holds twice, and stored for the library's
  items as they are hashed. Each new file goes to `Year/Month/Day` from its sidecar or own capture
  time, else its modification time: a temporary file in that folder, synced, dropped from the page
  cache and re-hashed, then renamed without replacing (`IMG_1-1.jpg` on a clash; a same-bytes
  orphan becomes the item), its sidecar first; the folder synced, then the item inserted with
  `import_batch` and its hash. Crash leftovers (`.glister-import-*`) go at the next import into
  that folder; a renamed copy whose row was lost is adopted by the next import. Refused: a source
  inside the library folder, less free space than the copies plus 1 GiB. Progress in files and
  bytes, Cancel after the current file, a report by reason, then Recently imported. Measured
  (release example `folder_import_throughput`, 295 unique demo copies, 162 MB, ext4 on NVMe,
  balanced, AC, load average 9.1-9.6 from another agent's build): scan 142-244 ms, import
  0.96-1.01 s, 292-308 files/s, 160-169 MB/s. Not done: removable volumes in the sidebar's
  Devices (GIO VolumeMonitor), hashing the whole library in the background, phone import (#5).

- 2026-12-04: export (#32, branch `export`), no migration. "Export…" on a selection (header,
  context menu, Ctrl+Shift+E, Shotwell's shortcut) and in the viewer. A small dialog: size
  (original, a long edge of 2048 (default), 3840 or a custom number of pixels, never enlarged),
  JPEG quality (default 90), "Remove location" (on each time the dialog opens), "Remove all
  metadata" (includes it), and the folder (Pictures, then the last one chosen in the session).
  JPEG only: the existing encoder writes it cleanly, and every other container would have to be
  proved free of metadata. Pixels are decoded again from the original through the thumbnail
  path (fast in-process JPEG decode, else glycin), oriented as the file's EXIF says (as the
  viewer shows it), converted to sRGB and written without an ICC profile; Lanczos3 resize.
  Edits made in Shotwell (#29) are not rendered. The metadata is built from the library, never
  copied: EXIF Orientation 1, camera, lens, exposure, capture time to the second with its offset
  (Glister's own date edits included), the comment as UserComment, the title as XMP `dc:title`,
  and the GPS position only when the location is kept. No IPTC, no other XMP. "Remove all"
  leaves the JFIF header and the pixels. Each copy goes to a temporary file in the folder,
  synced, then renamed without replacing (`name-1.jpg` on a clash); the folder is synced at the
  end. Checks the folder's free space first (1-3 bytes a pixel plus 64 MiB); a full disk stops
  the export, other failures are reported per photo; videos are left out and counted. Runs on
  its own thread with progress, Cancel after the current photo, and a report in the dialog and
  a note; logs hold counts only. Measured (release example `export_throughput`, 100 copies of
  59 demo photos at 2048 px, quality 90, without location, ext4 on NVMe, balanced, AC, load
  average 7.0-7.5 from another agent's build): 5.84 s twice, 17 copies/s, 58 ms a copy, one
  photo at a time. Not done: tags (the tags branch had not landed), other formats, keeping the
  original's ICC profile, altitude (not stored), Shotwell edits, removing a temporary copy a
  crash left.
- 2026-12-04: keyboard shortcuts (#17, branch `shortcuts`), no migration. One table
  (`ui_gtk/src/shortcuts.rs`) registers every shortcut and is what the "Keyboard Shortcuts"
  window lists (Ctrl+?, and the main menu); widget tests check that the window, the timelines
  and the viewer register exactly its keys. New, GNOME's conventions: Ctrl+? the list, Ctrl+,
  Settings, Ctrl+I import from a folder (Shotwell's), F9 the sidebar, F10 the main menu,
  Ctrl+Q quit, Shift+Ctrl+A select none. The main menu and the pictures' menu show the keys.
  GtkShortcutsWindow and GtkShortcutLabel are deprecated since GTK 4.18: the list is a small
  dialog with GTK's own key labels. Not added: F11 full screen (no such action yet; the
  slideshow may bring it), F2 to rename an album or a person, keys for Restore, Add to album,
  Faces, the ⓘ toggle and People's corrections (no GNOME convention; menus and Tab reach them).
  ISO_Enter no longer opens a picture (no common layout sends it; Return and the keypad's Enter
  do).
- 2026-12-04 (branch slideshow, #33): slideshow. F5, the pictures' menu and the viewer's header
  play the selection (two or more items), else the whole timeline shown (Photos, an album in its
  order, Favourites, a person's photos) from the picture selected; in the viewer, its items from
  the one shown. Never in the Trash. It is the viewer in a slideshow mode, reusing its decoding,
  prefetch (now looping) and blurred fill: the window goes full screen and the screen is kept
  awake (`gtk::Application::inhibit`, IDLE), both undone when the slideshow is dropped. Each
  picture stays 4 s, then cross-fades (600 ms GSK cross-fade node, fills included) into the next
  once it is decoded; the end loops. Videos show their poster frame. The pointer brings up
  previous, pause, next and close over the bottom, hidden with the cursor after 1 s; Space
  pauses, ← → move, Esc ends it (back to the viewer, or to the timeline when started there).
  Not measured: the slideshow's own frame timings (`slideshow: moved` landmarks are in place).

- 2026-12-04: photo formats (#20, branch `formats`), no migration. Measured first on this
  machine (Debian sid, glycin-loaders 2.2.3: image-rs, heif with libheif 1.23 and its libde265,
  x265, dav1d and aom plugins, jxl with libjxl 0.11/0.13) with synthetic photos made by
  ImageMagick 7.1 and ffmpeg 8, then fixed what failed. Matrix (decode is glycin's, as the
  thumbnail, viewer and export all decode through it; JPEG thumbnails and resized exports also
  take the in-process fast path):

  | Format | Thumbnail, viewer, export | Size and orientation | EXIF capture time |
  |---|---|---|---|
  | JPEG, PNG (8 and 16-bit, alpha), TIFF (Deflate, LZW, JPEG, 16-bit) | yes | yes | yes |
  | WebP (lossy, lossless) | yes | was unread, fixed | was unread, fixed |
  | HEIC (`heic`, `heix`, `mif1`, `msf1` brands), AVIF (8 and 10-bit) | yes | yes (`irot`) | yes |
  | JPEG XL | yes | yes (codestream) | was unread, fixed |
  | BMP | yes | yes | none in the format |
  | GIF | first frame only | yes | none in the format |

  WebP facts were never read: `imagesize`'s WebP reader reads its chunk tag from where
  `reader_type` leaves the reader, and the metadata reader rewound it first; every WebP lost its
  date, size and orientation. JPEG XL now reads its `Exif` box, stored or Brotli-compressed
  (`brob`, as `cjxl` writes it; `brotli-decompressor`, pure Rust, no unsafe code, output capped
  at 4 MiB, large-window streams refused); the codestream's orientation wins over the EXIF one,
  as for HEIF. WebP's `EXIF` chunk is found by seeking past the RIFF chunks and read only up to
  4 MiB (kamadak-exif would read through the image data and any chunk size). Reviewed by
  gpt-6.2-astra high: those two bounds fixed; a budget for JPEG XL files made of endless empty
  padding boxes declined. Folder import,
  the Shotwell import (it maps Shotwell's own format codes, no filter), the indexer, thumbnails,
  the viewer and export needed no other change. `synthetic::format_samples` gives one 128 x 64
  photo per format (JPEG, PNG, TIFF and BMP written in Rust; WebP, HEIC, AVIF, JPEG XL and GIF
  committed, 284-651 bytes each, made once as its documentation says); tests read their facts,
  decode them upright for thumbnails, the viewer and export, and import a card holding all of
  them. Decoding is skipped, with the reason printed, for a format no glycin loader on the system
  is configured for. Known gaps: a HEIF whose coded size a `clap` box crops (libheif's padding
  of sizes that are not whole coding blocks; phones' tiled HEIC are fine) reads a few pixels too
  large; XMP is not read from WebP, HEIF/AVIF or JPEG XL; ffmpeg's JPEG XL EXIF uses the TIFF
  `IFD` type for directory pointers, which `kamadak-exif` rejects, so ffmpeg-made JPEG XL files
  lose their date. All three closed by #67. Camera raw: #42.
- 2026-12-04: a cancelled video poster stops at once (#54): dropping the ticket posts a message
  that wakes the poster's GStreamer bus wait, and the pipeline goes to Null, instead of holding
  a renderer for up to the 15 s step timeouts. Tested on a live source that never prerolls:
  cancelled after 0.2 s, it returns at once (16 s and a timeout error without the change).
- 2026-12-04 (branch devices): import from devices (#5, #6). Phones (`mtp://`, `afc://`),
  cameras (`gphoto2://`) and removable drives from GIO's VolumeMonitor appear live as rows under
  Devices; a row mounts its volume if needed, then reads it in the import page. Folder and device
  imports share one pipeline over `gio::File`, on the worker thread: a device is read in its DCIM
  tree (at its root or one storage down), else whole. Each file is copied once to a staged file in
  the library, read back and hashed, and its facts are read from that copy. Schema v13 adds
  `source_files`: the hash of each file read, by URI, reused while its size and time match, so an
  unchanged phone is not read twice. Deleting from the device is opt-in, off by default, confirmed
  with the exact count, and only for files whose copy matched and was stored in this run; never a
  folder, a sidecar, a failed file or one the library already held; each failure is reported.
  It runs once the files are done, after a full WAL checkpoint has written their items to the
  database file, and keeps a file whose size or time changed since it was read.
  Measured on 300 photos and 12 videos (84.5 MB, release, on AC, load 9–10): import 239–256
  files/s (205–259 before), scan 1.4–3.3 ms (about 2 before). Not done: the plan's thumbnail
  browser and per-row "N new" counts. Untested on real hardware: any MTP or PTP device, the
  passphrase prompt of an encrypted drive, the VolumeMonitor's listing time. Device rows skip
  AVCHD under `PRIVATE/` on cards (Import from Folder reads it).
- 2026-12-04: Shotwell's edits rendered (#29, branch `shotwell-edits`), no migration: the
  `transformations` text was already kept verbatim and replaced by each re-import. New crate
  `shotwell_edits`, a port of Shotwell 0.32.15's own code (LGPL-2.1-or-later notices kept:
  `ColorTransformation.vala`, `_transformation.c`, `util/image.vala`, `Photo.vala`, `Box.vala`,
  `PhotoTable.vala`, `KeyValueMap.vala`): red-eye, straightening, crop and the eight colour
  adjustments, in Shotwell's order (stored pixels, red-eye, straighten, crop, Shotwell's
  orientation, scale, adjustments last) and with its single-precision arithmetic, clamping and
  truncation; the bundle's order is libgee's HashMap order, checked with a small Vala program.
  The text is read as GLib and Shotwell read it (decimals through `g_ascii_strtod`, so a value
  written under a decimal-comma locale reads back as Shotwell shows it); what Shotwell would
  assert on or refuse is left out and logged at import with the Shotwell id only. Thumbnails,
  the viewer and exported copies show the edited photo; the timeline uses its edited aspect
  ratio; the original is only read. A thumbnail's cache header records a digest of the edits
  (unedited thumbnails stay valid), so changed edits are rendered again. Edited photos decode
  in glycin without their orientation (no JPEG fast path). Deviations: straightening samples
  bilinearly where Cairo uses its `BEST` filter, scaling is Lanczos 3 where Shotwell's is
  bilinear. Tests: reference pixels per adjustment worked out from the Vala formulas and
  checked by an independent float32 evaluation, geometry, malformed texts, and a synthetic
  Shotwell library imported then shown (timeline, thumbnail, viewer). No reference render
  from Shotwell itself: it has no non-interactive render or export. Measured (release
  example `shotwell_edits_cost`, 24 MP JPEG, AC, balanced, load average 3.3-5.4 from other
  agents' builds): viewer 159 ms unedited, 318 ms edited (straighten 60, straighten and crop
  78, adjustments on 21 MP 41); a 672 px copy 119 ms unedited (fast path), 304 ms edited.
  On a 52,000-item store with 5,200 edited photos, the edits query takes 3 ms and reading
  them 22 ms (about 4 µs each), on the library thread, per timeline read. Not done: rotations
  made in Shotwell without other edits (the file's orientation still shows), copies an
  external editor wrote. Review fixes: a re-import that changes an item's edits empties the
  window's in-memory thumbnail caches (timelines' and viewer's) when the timeline takes the
  new edits, so no stale or distorted texture is served; a hostile crop box no longer
  overflows.
- 2026-12-04: faces mode on photos edited in Shotwell (#29 follow-up). Faces stay found and
  stored in the photo as its file shows it (the scanner and the face crops decode the
  original, upright by its own orientation); faces mode moves each box into the edited
  picture (file orientation, straightening, crop, Shotwell's orientation; the box around the
  moved corners) and a box drawn there back into the original's frame before it is stored.
  The file's stored size and orientation are read from it on the library or change thread.
  A face the crop leaves out is not shown. Edited HEIF, AVIF and JPEG XL photos show no boxes
  (their reader gives the displayed size). Tests pin the frames against pixels: a square is
  where the scanner's decode shows it and where the mapped box says in the edited render.
- 2026-12-04: tags in exported copies (#11 follow-up, branch `tags`). Schema v15 adds
  `preferences.export_tags`, off by default (a copy for sharing says only what the user chose);
  Settings has an "Export" card with "Include tags in exported copies". When on, a copy's XMP
  lists its picture's tags as in sidecars: names in `dc:subject`, `A|B` paths in
  `lr:hierarchicalSubject`, each an `rdf:Bag`; a tag name two tags share is one keyword. The
  tags of every exported item come from one query (`tag_keywords`, a recursive CTE over the
  tag tree and `rarray` of the ids), in the same library job that reads the items; off, none
  is run. "Remove all metadata" still leaves the JFIF header and the pixels only; its tooltip
  now names the tags. The XMP packet is written for a title or tags, and not otherwise.
- 2026-12-04: video playback in the viewer (#9, #59, branch `video`). A video shown outside a
  slideshow plays at once, sound on, under minimal frosted controls above the filmstrip (play or
  pause, seek bar between the elapsed and total times, mute), which come and go with the header;
  Space plays or pauses it (the slideshow's key, one row of the shortcuts table now). `playbin`
  picks decoders by rank, so VA-API ones are used, never forced; frames go to
  `gtk4paintablesink` (gst-plugins-rs, `gstreamer1.0-gtk4`), whose paintable `PictureView` draws
  in place of the poster from the first frame on; the sink applies phones' rotation tags and takes
  DMA-BUF frames. The GTK thread never calls into a running pipeline: the sink waits for the GTK
  thread inside some state changes while the pipeline's locks are held, so a position query from
  the GTK thread deadlocked; state changes, seeks, mute and position queries run in order on a
  thread per player, which reports the position every 200 ms. GStreamer's first init and plugin
  load (12 ms and 20-30 ms measured) run off the GTK thread too. Leaving the item, closing the
  viewer, Esc or a slideshow drop the player: its thread sets the pipeline to NULL, then hands it
  back to the GTK thread to be freed. `LibrarySource::video` gives the file; `picture` now gives a
  video's poster frame at the video's own size (#59, the same frame as its thumbnail, decoded on
  the picture threads, prefetched like a photo), so the viewer no longer special-cases videos for
  decoding and a slideshow shows sharp posters. Tests: synthetic clips encoded at test time (x264,
  silent Opus), a clip plays, pauses, seeks, mutes and is torn down (NULL, then freed) when left
  and on Esc; a clip tagged `rotate-90` plays upright; the full-size poster is upright. Decoders
  picked on Juniperus for synthetic 1080p 4:2:0 clips: `vah264dec` (H.264) and `vah265dec` (HEVC);
  10-bit 4:4:4 x264 output falls back to `avdec_h264`. Time to first frame, on battery, balanced,
  load average 7-9 from other agents: pipeline alone (playbin to fakesink) 35-45 ms warm, 85-120 ms
  for the first in a process (VA-API init); in the viewer under Xvfb (llvmpipe GL, no DMA-BUF)
  H.264 156 ms warm, 566 ms first open (plugin load, VA and GL init), HEVC 274-282 ms; the
  `viewer: video opened, first frame` paint landmark lands ~280 ms later still under Xvfb's
  software rendering. Not measured: the viewer on Wayland with the Radeon (no headless way to
  drive it here). Not done: the plan's scrub thumbnails; no volume control.
- 2026-12-04: search (#12, branch `search`), no migration. A search field in the header, after
  the view's controls (210 px when there is room, as in the mockup); Ctrl+F puts the keys in it,
  Esc empties it, then does what Esc does elsewhere. Typing searches after a 150 ms pause; what it
  finds shows as a "Search" page, the timeline's grid grouped by month, in place of the page shown,
  to which an empty field or back returns. Words are split at spaces and each must match, ignoring
  case and accents (NFKD, marks dropped), as a substring of the title, comment, camera make or
  model, file name (not its folders), "photo" or "video", a capture mode's name, a tag's name or
  one of its parents' (a picture tagged Paris under France is found by "fra"), an album's or an
  event's name; a word `2019`, `2019-07` or
  `2019-07-14` also matches the capture date. The Trash is left out. Nothing is stored: one query
  over `media_items` calls a Rust SQL function per row; tag, album and event ids come from their
  small name tables and are bound as arrays, so edits are seen at once. `NOT INDEXED` reads the
  table in order: through the timeline's partial index SQLite looked each row up (30 ms instead
  of 3). Measured (release, AC, balanced): the store, `examples/search_timing.rs`, 52,000
  synthetic items with tags, albums and 5,266 events, load average 1.8: 13.0–14.1 ms median per
  one-word query, 16.0 ms for "e" (46,609 found), 17.3 ms for two words. In the app, Xvfb with
  software rendering over the 50,000-photo test library, cold thumbnails rendering meanwhile,
  load average 2.0–4.3, 6 rounds of 7 queries each refined once (84 searches): store 20.3 ms
  median (16.0–29.1), results shown 27.1 ms, results first painted 45.7 ms median, 60.6 p90,
  105 max (the first search of the session); the page itself first paints in 34.0 ms median.
  The field adds nothing to the header's minimum width (the window's): short of room it leaves a
  search button, then nothing; the button and Ctrl+F open the same field in a popover, and Esc,
  once the field is empty, closes it. Window minimum, measured in the widget tests: 780 px, 971
  px with a selection, as before the search (835 and 1,073 with a fixed field). At the default
  width the field keeps its 210 px and a face's sixth action folds into "More actions".
  Not done: places (only coordinates are stored), night, portrait and screenshot modes (the reader
  never sets them; their names are searched once it does), people. The demo's search is a rough
  stand-in (no accents, no titles). Open: the painted results' tail exceeds 50 ms under Xvfb; a
  stored folded column or an FTS5 trigram table kept by triggers (migration v16) would bring the
  store's part to a few ms.

- 2026-12-04: missing originals (#25, branch `missing`), no migration. A Shotwell import keeps
  every item whose file is not on disk, with all its metadata (nothing skipped them: the import
  reads only Shotwell's database), and its report counts them on a line of its own ("N of M
  originals not found — see Missing files"), one stat per item in the import pass. The
  thumbnail pool's failed stat is the detection (no extra stat on the UI thread): a tile then
  shows a centred symbolic icon and the tooltip "Original file not found"; the viewer shows
  that message with the file name and its folder (selectable, not focusable, so the arrows
  keep navigating); a slideshow skips missing items. Tiles without a thumbnail are asked again
  when the timeline changes and when the window comes back to the front, so a file put back
  shows without a restart. Export already reported a missing original as not exported
  ("could not be read").
  Activating a missing item (double click, Enter) offers "Locate Missing Photo/Video", as
  Sustain does: the file chosen must be inside the library folder and not held by another
  item. The paths' common tail (`2019/05/a.jpg` found as `Old/2019/05/a.jpg`) gives the folder
  moved; every other missing item under it is relinked where a file of its recorded size is
  found at the same place (size only: no hash, which would read every file in full). Only the
  library's paths change, in one transaction (`UPDATE OR IGNORE`, so a path another item holds
  is left); the timeline is read again and the indexer reads files it never could. Undo and
  redo point the library back and forth (`LibraryChange::Relink`).
  "Missing files" (sidebar, Library, shown with its count while it holds any) lists them; every
  original is looked for off the main loop (library thread reads the paths, a thread of its own
  stats them) at startup, when items come or go, when it is opened and after a relink or a
  removal; refused, rather than listing everything, while the library folder is not there.
  Roughly 115 ms warm for 52,000 stats (a Python `lstat` loop, on battery, power-saver, load 10;
  not measured on a real or cold library). Its selection action "Remove from library…" asks
  with the count, then deletes only rows (faces, album and tag memberships cascade, as for the
  Trash) and cached thumbnails, in chunks of 256, each file looked for again in its chunk's
  transaction: one found on disk stays, and the note says so. No file is touched, and it cannot
  be undone (the history forgets those items). A missing video does not try to play: its
  controls would lie over the message. Not done: a "Locate…" button in the viewer's message.

- 2026-12-04: library modes (#4, branch `modes`). Schema v17 adds `preferences.keep_organised`
  (off: "Don't touch my files") and `file_moves`, the journal of moves under way (item, old and
  new relative path, the file's and its sidecar's device and inode; no foreign key, so a row
  outlives its item). Settings opens on a Library section: the library folder (shown, chosen,
  changed), "Look for New Files", and the two modes as radio buttons with a line each.
  Turning "Keep my library organised" on asks first, saying that every file and its XMP
  sidecar moves into Year/Month/Day folders, nothing is copied or replaced, and files imported
  from Shotwell will no longer be where Shotwell expects them (Shotwell's database is never
  written). A file goes to the day folder of its capture time; an item without one, by its
  file's modification time on this computer's clock: the rule a folder import already uses,
  so both agree. A file already in its day folder stays, whatever its name; the Trash stays;
  a missing file is left. Names as an import names a copy (`IMG.jpg`, `IMG-1.jpg`…), free
  on disk for the file and its sidecar and held by no item.
  Moves follow Sustain's managed library (ported, no dependency): preflight refusing SMB/CIFS,
  FUSE, FAT and exFAT by `statfs` magic, then a probe in `.glister-probe` (write, hard link,
  link and `RENAME_NOREPLACE` onto a taken name must fail, unlink, folder sync, read back);
  each batch of 64 is planned, journaled with `synchronous = FULL`, hard-linked (sidecar
  first, never replacing a name), then settled: folders synced, items pointed at the new path
  in one transaction (compare-and-set on either end), the old names removed by renaming them
  aside (`.glister-unlink-<id>`) and unlinking only if still the same inode and the new name
  still holds it (checked just before the unlink), folders synced
  again, journal rows deleted, empty folders pruned. Recovery is the same settle, run in either
  mode at startup: a crash at any disk step of a test library leaves every
  item pointing at its own bytes, and the next run ends as an uninterrupted one (tested by a
  disk double that dies at step k, for every k). `RENAME_EXCHANGE` is not needed: nothing
  replaces a file. Runs off the main loop (`glister-organise`), with progress, Pause (between
  batches) and Stop (after the current file); a files lock is shared with the sidecar writer,
  a folder import's place-and-store, and adding found files. The timeline reloads per batch;
  thumbnails stay valid (same inode, size and time).
  Changing the library folder never moves a file, in either mode: the library is told its
  folder moved (another place, another disk), accepted once the new folder holds every file
  the old one still holds, and at least one, each at its path and of its recorded size; a
  library kept organised also needs the new disk to pass the preflight. The change holds the
  files lock, a run re-reads the folder under it per batch and stops if it changed, and the
  folder's buttons and the mode wait while files move (Stop ends a run). "Look for New Files" lists the library folder as an import lists a
  folder (hidden entries skipped), leaves out paths an item holds and files whose bytes an
  item holds, then adds the rest where they are under the files lock, read once as the
  indexer reads a file (sidecar date included), as one import batch; a library kept organised
  then files them.
  Not done or limits: a date edited later moves its file at the next start or run, not at
  once; no undo of a move; not measured on a large or real library; after a crash, a
  removable disk back with another device number leaves its unfinished moves unsettled (each
  item still resolves; a second name may stay); a sidecar rewritten between a crash and the
  next run may stay at the old name (reported).

- 2026-12-04: videos play on hover (#68, branch `hoverplay`). A video tile plays its video in
  place, without sound, looping from the start, once the pointer has rested on it for 500 ms;
  each real movement starts the wait over (GTK repeating the pointer's place as content
  scrolls under it is not one), and every scroll step ends it, so a tile carried under a still
  pointer, or passed over while scrolling, never starts. One plays at most in the window:
  leaving the tile, scrolling, the tile recycled or unmapped, opening the viewer, the window
  losing the focus or the setting turned off stop it, and drop its pipeline at once; none
  starts while the window lacks the focus. The thumbnail stays until the first frame, drawn
  in the same picture rectangle (no layout change), and returns when it stops. No preview for
  a missing original or in the Trash. It reuses the viewer's player (`playbin` into
  `gtk4paintablesink`, state changes on the player's thread, GStreamer loaded off the GTK
  thread), with the audio and subtitle flags unset: no audio sink, though `playbin` still
  decodes the audio stream it finds. Frames are not decoded at tile size: no decoder in use
  does it, and the GPU scales the frames as it draws. Settings, Browsing: "Play videos on
  hover", on by default (schema v18, `preferences.play_videos_on_hover`). `--profile`
  landmark: "timeline: video preview, first frame". Widget tests use a stand-in player
  (`main_window::build_playing`); one more plays a real synthetic clip.
  Measured (release, power-saver on AC, load average 9–12 from other agents, Xvfb with
  software rendering, so absolute numbers mean little), scrolling 50,000 items at 1,250 px/s
  with the pointer moving all along, 4 interleaved runs (`scrolling_frame_times`): previews on
  14.4–17.8 fps, layout average 1.67–2.55 ms; off 14.2–17.3 fps, layout average 1.49–2.87 ms:
  no measurable difference (paint, 37–47 ms, is software). Hover to first frame, 1080p H.264
  (`preview_time_to_first_frame`): handed to the tile 62–129 ms after the rest; painted
  234–795 ms after it under Xvfb. Not measured: the real desktop (time to first frame and
  scrolling, which the issue asks for).
  Reviewed by gpt-6.2-astra high, 4 findings declined: the sink and its paintable are made on
  the GTK thread, as the sink requires (the viewer's own limit; once a dwell is over, never
  while scrolling); a window resized under a still pointer keeps the preview of the tile until
  the pointer moves; an original found missing during the dwell, and a decode error after
  the first frame, leave a failed pipeline, with nothing shown, until the pointer leaves.

- 2026-12-04: Motion Photo playback (#34, branch `motion`). The viewer asks the library where
  the clip of each photo it shows lies (`glister_media::metadata::read_motion_video`, the same
  rule as the "Motion" badge: the GContainer `MotionPhoto` item, else the legacy
  `MicroVideoOffset`, and only if an `ftyp` box starts there), on a thread of its own. A photo
  with a clip gets a "Motion" badge where a video's controls sit, coming and going with the
  header. The badge or Space plays the clip once, or stops it; pressing and holding the photo
  plays it until released (not in the faces mode). The clip is drawn over the photo, fitted
  inside its rectangle (`PictureView::set_clip`): nothing moves, and `gtk4paintablesink` turns
  the frames upright from the MP4's rotation. At its end or once stopped, the photo shows
  again. It plays through the viewer's player with its sound: `playbin` reads `appsrc://`, an
  `appsrc` in random-access mode that reads the clip's byte range from the photo on the
  streaming thread, so nothing is extracted, copied or written. A clip that fails says
  "Cannot play this Motion Photo: …" in a note and the photo stays; a cut file ends early. No
  badge in a slideshow, for a missing original, or for a photo edited in Shotwell (its clip
  would not match the crop or turn). `--profile` landmark: "viewer: Motion Photo clip, first
  frame". Tests: locating the clip in synthetic JPEGs with a real appended video (attribute
  and element forms, other prefixes, padding, gain map before it, legacy `MicroVideo`, ten
  malformed or truncated cases, non-JPEGs); widget tests play a synthetic Motion Photo (a
  `jpegenc` still and an H.264 clip with sound, turned a quarter) through GStreamer, and a
  broken and a cut clip. Not measured: the cost added to each step of the viewer (one
  thread reading a photo's header segments), nor time to the first frame on the real desktop.
- 2026-12-04: sharing (#35, branch `share`), no migration. A drag from a selected picture takes
  the whole selection out of the window, and a drag from the fitted picture in the viewer takes
  it; Ctrl+C (and "Copy") copies them. Both offer the originals as a `gdk::FileList`
  (`text/uri-list`), as a copy only, never a move. A drag from a picture not selected, or from
  empty space, still draws a rubber band; so a plain click on a selected picture now narrows the
  selection on release, not on press (a drag, a double click, or a release as far from the press
  as a drag would start, keeps it; holding the press longer does not). "Send by email…" (Email
  portal, the files passed as descriptors), "Open with…" (`gtk::FileLauncher`, always asking) and
  "Set as wallpaper…" (Wallpaper portal, with its preview; one photo) join the selection's menu in
  their own section, and a labelled "Share" button in the header, and in the viewer's, opens them
  as a menu; like the other labelled actions it folds into "More actions" when the header is
  narrow, so the header's minimum width does not grow. The portals are called through GIO's D-Bus,
  no new crate, and sit behind `share::Desktop`, so widget tests record the requests and never
  reach a portal (`main_window::build_with`). The source gains `originals(ids)`, answered from
  memory so a drag can name its files as it starts. Decision: what is shared is the original as it
  is on disk, location included, without the Shotwell edits, everywhere: a drag cannot wait for
  rendered copies, and one rule for every way is clearer; "Export…" stays the way to send edited
  copies without location. Nothing in the Trash or whose original is missing is shared: one
  missing original disables sharing for the whole selection. `--profile` landmark: "share: <way>
  for N items". Not done: the email and wallpaper dialogs are not attached to the window (naming
  it to a portal needs `gdk4-wayland`/`gdk4-x11`); no picture on the clipboard for a single photo
  (it would need the full decode, or a custom lazy content provider); Print is #36 (fit or fill
  and paper size are its own design); no landmark numbers yet for a drag of a very large selection
  (one `GFile` per item). A drag from a selected picture in the Trash does nothing (it drew a band
  before).
- 2026-12-04: Share, "Remove location" (#35, branch `share-location`), no migration. The Share
  menus (header, viewer, context menu) open with a "Remove location" check, on each time, as in
  Export; it is a widget in the menu (`PopoverMenu::add_child`), since toggling a menu's own check
  item closes GTK's menu. It heads "Send by email…" and "Open with…": while on, those get copies
  made by Export's path at full size, JPEG quality 95, without GPS or place names, Shotwell edits
  rendered, in a 0700 folder of their own under `$XDG_CACHE_HOME/glister/shared`, off the main
  loop, with a progress note ("Removing the location: 3 of 12…"). Decision: they are re-encoded;
  Glister has no way to drop the location alone (its EXIF reader only reads; the `gufo` crates
  glycin pulls in can rewrite JPEG segments but offer no location remover, for JPEG only), and a
  copy built from the library's values cannot leak a field a stripper missed (maker notes,
  previews, XMP, a Motion Photo's clip). Videos are left out, with a note ("1 video left out:
  Glister cannot remove a video's location."): sending them with their location under a checked
  box would leak the one thing asked to be removed, and turning the check off sends them. Copies
  stay 24 hours, as a mail client may read its attachments only when the message goes; older ones
  are removed as the window opens and before each new set, and those the desktop refused at once;
  the cleanup looks only into a real folder of the user's, removes only folders named as its sets,
  file by file, and follows no link. "Copy originals" (Ctrl+C, renamed from "Copy") and "Set as
  wallpaper…" sit in a section of their own below and hand the originals, as a drag does; the
  wallpaper stays on this computer. Export reports the copies it wrote (`ExportReport::copies`).
  Not measured: the time to make full-size copies of a large selection.

- 2026-12-04: "On this day" (#23, branch `onthisday`). Schema v19 adds the partial expression
  index `media_items_month_day` (`strftime('%m-%d', captured_local, 'unixepoch')`, dated items
  out of the Trash). One query, `LibraryStore::on_this_day`, finds the items captured on today's
  month and day in an earlier year; `EXPLAIN QUERY PLAN` in a store test checks it searches the
  index. "Today" is this computer's local date; capture times stay on the camera's wall clock, so
  no zone is converted. 29 February comes back on 28 February in years without one (2100
  included), and on its own day in leap years. A sidebar row after Favourites, hidden on days
  with nothing, as No date; its page is the collection page with the timeline's month sections:
  every item shares the month, so a section per year, newest first. The page and the count take
  the items from the timeline, so Trash and undated items never show, and missing originals do,
  as in every view. The ids are read again when the timeline changes and when the day does: one
  `timerfd` on the real-time clock, set for the next local midnight, which (unlike GLib's
  timeouts, which stop counting during a suspend) fires on resume once midnight has passed, and
  wakes when the clock is set; `rustix` (`time`) and `gio-unix`, both already in the lock file,
  are new dependencies of the UI crate. `--profile` landmarks: "on this day: N found" (store)
  and "on this day: N items shown". Measured, release, AC, power-saver, load average 8.6-9.9
  (another build running): the query takes 17 µs for 123 items among 50,000 in the scale test.
  Not measured: the page's first paint, and the one-time index build when a library upgrades.
  Not done: a change of time zone while the app runs (GLib keeps the zone it first read).
- 2026-12-04: People grids of faces under the header (branch `people-ui`), no migration. A
  person's Faces page and a group's page held the header's inset as a margin outside a box of a
  hint line and the grid's scrolled window: a flat band under the glass, a fixed hint row, and
  faces that never scrolled under the header. The grid's scrolled window now fills the page, and
  its top padding (style.css, the header's inset) sits inside the scrolled content, as the
  timeline's inset does; the hint line, a leftover of the in-window action bar, is gone. A widget
  test checks both pages. The overview already scrolled under the header.
- 2026-12-04: smart albums (#24, branch `smart`). Schema v20 adds `albums.search_query` (NULL for
  an album made by hand, never empty): a smart album is an album row that stores the query as
  typed, never its items, so rename, delete, undo and the sidebar's ordering are the albums'
  own. `LibraryStore::album_items` of a smart album runs `search` on its query, so its results
  are found again on every open and follow tags, titles, albums, events and the Trash; adding to
  one stores nothing. The Search page's header has "Save as smart album…", which asks for a name
  (the query by default) and opens the album. The sidebar lists smart albums among the albums by
  name with `folder-saved-search-symbolic`; their page is the collection page (`SmartAlbum`
  collection, landmark "smart album: N items shown"), with Rename and Delete, "Nothing found"
  while the search finds nothing, no "Remove from album", and no place in "Add to album…"'s
  chooser. Like the Search page, an open smart album is read again after a tag or album change.
  Not measured: opening one costs one search (13–20 ms at 52,000 items, measured for #12) plus a
  primary-key read. Not done: no editing of a smart album's query (save a new search instead).
- 2026-12-04: hidden items (#21, branch `hidden`). Schema v21 adds `media_items.hidden`, stored
  as favourites are (database only), and `shotwell_items.hidden`, Shotwell's state at the last
  import: its deprecated HIDDEN photo flag or a rejected rating, which Shotwell hides by default.
  The migration fills both from the flags and rating the mapping already kept, so items imported
  so far take Shotwell's state; a re-import changes it only where Shotwell's changed, as for
  favourites. The store's timeline keeps hidden items, marked: the interface leaves them out of
  Photos and its counts, Favourites, On this day, Recently imported, No date, Missing files and a
  person's photos (and so out of their slideshows and viewers), while albums, tags, Search, smart
  albums, the Trash and the new Hidden page show them. Hidden's sidebar row, before the Trash,
  shows only while something is hidden. "Hide" and "Unhide" sit in the pictures' menu only (no
  header button, no shortcut), with a note and undo. Not measured: the timeline query reads one
  more column, and Photos takes the timeline's items through one filter, as it cloned them before.
- 2026-12-04: duplicate review (#38, branch `duplicates`). Schema v23 (v22 is the header
  branch's, carried in this branch's first commit) adds `picture_signatures`, `duplicate_keepers`
  and `duplicate_dismissals`. Diverges from the issue's "64-bit perceptual hash": a dHash was
  measured unstable on flat areas (two renders differing only in sensor noise 9–23 bits apart, a
  burst's next frame 8–27), so the signature is the luma of a 16 × 16 grid of cells (256 bytes)
  and copies differ by at most 4 levels in every cell (`glister_media::perceptual` documents the
  synthetic measurements: resized to 64–300 px and JPEG q30 within 1–4; a burst with the subject
  moved 1 % of the width 5 or more). Also required: displayed aspect within 2 %, and capture
  times at most 2 s apart when both are dated; the same content hash is a copy regardless.
  Photos only, out of the Trash, hidden ones included. Grouping is leader clustering in the
  order best kept (user's choice, most pixels, largest file, dated, oldest import), so groups
  never chain; candidates come from bins of the four quarter means (at most 16 probes) and from
  content-hash buckets, never from all pairs. The signer, after the indexer (so new imports too),
  decodes each unsigned photo at a 128 px short edge on its own SCHED_IDLE thread; an
  undecodable photo is recorded once, a missing file retried later. "Duplicates" in the
  sidebar (Library, after Missing files, shown while there are groups) lists the groups with
  each photo's size, file size, format and name (folder in the tooltip), the kept one first and
  the others marked Remove; Keep and Not duplicates are stored, an unmarked copy is remembered
  while the window is open. "Move marked to Trash…" takes exactly what is shown marked, asks with
  the count, then in one transaction merges each group's tags, albums and the favourite mark into
  the kept photo and trashes only the listed copies; a request naming a kept photo to remove is
  refused whole, and a group whose kept photo left meanwhile is skipped. Faces are not merged:
  the kept photo has its own scan. Undo restores the copies; merged metadata stays (additive).
  Measured (release, nice 19, load average 8–9): grouping 51,000 photos with 1,000 copies
  134–168 ms on the library thread; a 12 MP JPEG signed in
  about 56 ms, so a first pass over 50,000 photos takes about 47 min of idle CPU, copies showing
  batch by batch. Not done: no partial-crop or heavy-recompression (q10) matching; a burst whose
  subject did not move is indistinguishable from a copy and is left to the user.
  After review: a photo whose original is missing takes no part (grouping runs again without the
  members found missing), so it is never kept; a copy with named faces, a title or comment, or a
  date or place the user set is shown unmarked with why, and can be marked by hand; while the
  page shows, groups found meanwhile are offered by a note ("N more groups found", Show) instead
  of replacing the list, and the confirmation counts copies and groups; a relink forgets the
  item's signature; the signer tells the window after each batch without reloading the
  timeline, and groups are read again on timeline reloads, Trash moves and the user's choices,
  not on every timeline change.

- 2026-12-04: events, first part (#14, branch `events`), no migration. An Events row in LIBRARY,
  after Photos, with the count; its page lists a card per event, the newest first, under year
  headings with their count: the cover (the key photo, else the event's first), the name (else
  its date) and "N photos and M videos". Hidden and trashed items count nowhere and are never a
  cover; an event left with nothing shown is not listed. A card opens the event's photos as a
  collection page (grouped by month, selection, viewer, slideshow); "Rename…" sits in its header,
  "Set as event cover" in the menu of one selected picture there; both are undone. The store reads
  the list in one query: a CTE over the shown items grouped by event (count, videos, and the
  earliest item through SQLite's bare column beside `MIN`), joined to `events`, the key item
  accepted only if still in the event and shown. The events are read again with the timeline.
  The page is a `ListView` of rows of cards (the columns follow its width), so only the rows on
  screen hold widgets; covers come from the thumbnail pool through a 64 MiB cache. Search already
  matched event names in the store; the demo's and the tests' search now do too, and the demo
  groups its items into events at gaps over 4 hours. Measured (release, `examples/search_timing`,
  about 50,000 synthetic items in about 5,000 events, load average 7–10 from other builds): 10.5 ms median
  (10.3–11.5). Merging, splitting and events made at import came next (below).

- 2026-12-04: skimming an event's cover (#14, branch `skim`), no migration. Moving the pointer
  across a card's cover shows the event's items as the event's page orders them (hidden and
  trashed left out), the left edge the oldest and the right edge the newest; leaving brings the
  cover back. The first move over a cover reads the event's item ids in the event page's one
  query (landmark `events: N items to skim read`); each picture then comes from the covers'
  thumbnail requests and 64 MiB cache at the card's size, asynchronously, the last one shown
  staying meanwhile and a superseded request dropped. Videos show their poster thumbnail. No
  position bar. Not measured.

- 2026-12-04: replacing an item's file (#71, branch `replace`, on `duplicates`). Schema v24 adds
  `replaced_files` (a replaced file, an item of its own in the Trash, linked to the item whose
  file it was) and `file_replacements` (the journal). The step (`glister_app::replace`, for #65
  and #31 too: a finished file anywhere plus the item) copies the file beside the item's, under
  its stem and the new extension (numbered when taken), with the old file's mtime, synced, read
  back and hashed; journals; renames it into place, then the XMP sidecar; then, in one synced
  transaction, the item takes the new file's path, facts and hash, loses its duplicates signature
  and face scan, and keeps everything else (date marked edited, so the sidecar writer mirrors
  it); the old file stays where it was as a trashed row, with Shotwell's mapping (its edits
  describe those pixels). A failure undoes the names; a crash is undone at the next open, before
  any read. Restore of a replaced file, undo and redo all swap the two files' columns, sidecar
  and mapping back (`PutBack`); a plain restore never takes it out. The Trash's purge deletes it
  after 30 days; deleting the item frees it as a plain trashed item. "Replace with…" sits in a
  single photo's menu (not the header): a picture chooser, a confirmation, a note with Undo.
  Not measured (one copy and one transaction per user action). Limits: a replaced item is not
  synced by Shotwell re-imports while replaced; an open viewer may show the old picture until
  it moves; the copy runs under the files lock (long for #31's videos).

- 2026-12-04: events, second part (#14, branch `events2`), no migration. Merge: on the Events
  page, Ctrl+click and Shift+click select cards (a plain click still opens), and the header shows
  the count, a clear button (as Esc) and "Merge" from two cards. The earliest event (by its
  earliest item shown, the page's date) takes every item of the others, hidden and trashed
  included, keeps its key photo, and takes the earliest name if it has none. Split: "Move to new
  event", in the menu of an event's pictures only (not the header), when some but not all are
  selected: they form a new unnamed event, the rest stays. Both are undone and redone as one
  `PlaceInEvents` change (each item back to its exact event, names as they were); events are
  never deleted, so a merged-away event stays empty and unlisted, and a key item that left
  stays recorded but stops being the cover until it returns. Import: once a folder or device
  import finishes, its new items with a capture time go into new events, a new one wherever more
  than 4 hours pass between consecutive items (`EVENT_GAP_SECONDS`, the demo's gap); undated
  items join none, and no existing event (Shotwell's included) is touched. Each is set-based:
  a merge is four statements at most, a move two, a grouping one plus two per event made.
  Not measured (one transaction per user action or import). Limits: an import's items next to an
  existing event form their own event (merge them by hand); grouping uses the file's own capture
  time, read at import, not a sidecar's applied later by the indexer.

- 2026-12-04: heavy pictures (#65, branch `heavy`). Schema v25 adds `preferences.photo_encoding`
  (JPEG, JPEG XL, JPEG XL lossless; default lossless) and `photo_long_edge` (2,048-8,192 by 256,
  default 4,096). Settings → Rescaling → Photos: three linked toggles and the long-edge slider
  (stored once it rests 300 ms; insensitive in lossless). Heavy pictures, in LIBRARY before Heavy
  videos while non-empty, lists photos out of the Trash of at least 1 MiB, largest file first:
  TIFF or BMP at one byte per pixel or more in every mode, plus TIFF, BMP or JPEG whose long edge
  exceeds the setting in the two downscaling modes (`glister_domain::rescaling`, the store's
  `heavy_pictures`). "Shrink…" there, on a selection only, asks with the count, the estimated
  saving and the Trash's 30 days; the job (`glister_app::heavy`, `glister_media::shrink`) runs
  one picture at a time on its own thread at idle priority, `cjxl` on half the cores, progress
  and Stop in the header, then a note and one undo (`PutBack`). Each picture: allowlist (TIFF
  one page, grey or RGB, 8/16-bit, no alpha, IPTC, Photoshop or unknown tags; BMP sRGB; baseline
  or progressive 8-bit JPEG with JFIF/Exif/XMP/ICC/Adobe only, no MPF or trailer), pixels kept as
  stored and orientation carried by EXIF, never upscaled, made in `$XDG_CACHE_HOME/glister/shrink`
  after checking free space there and in the item's folder; EXIF (dimensions and resolution
  updated), XMP and ICC carried and checked in the result; lossless must decode bit-identical;
  JPEG q90 4:4:4 must score SSIMULACRA2 >= 80 and JPEG XL d0.5 e7 >= 85, on every 1,024-px tile
  against the source resampled to the same size; the result must be at most 90 % of the original.
  Anything else keeps the item and says why; the shared replacement step alone writes beside it.
  Each item is read again just before it is made, and the replacement is refused if its file
  changed meanwhile (another replacement, an undo). Lossless refuses a picture stored turned
  (orientation other than 1): its JPEG XL decodes upright, so bit-exactness cannot be checked.
  Not measured on real scans (synthetic tests only).

- 2026-12-05: heavy videos (#31, branch `videos`). Schema v26 adds `preferences.video_codec`
  (HEVC or AV1; default HEVC), `video_quality` (0-9, default 3: HEVC QP 28, AV1 CRF 30) and
  `video_max_short_side` (keep, 720, 1080, 1440, 2160; default keep). Settings → Rescaling →
  Videos: codec toggles, quality slider (stored once it rests), resolution list. Heavy videos,
  in LIBRARY while non-empty, lists videos out of the Trash whose estimate (4 bits per
  pixel-second at QP 28, `glister_domain::VideoRescaling`) saves at least 100 MB and ends at no
  more than 75 %, largest first (`heavy_videos` in the store). "Shrink…" there, on a selection,
  asks with the count, the estimated saving, the sound kept and the Trash's 30 days; one job at a
  time across both heavy views, progress within each video. The job (`glister_app::heavy_videos`,
  sharing `heavy`'s loop and `replace_file_at`) re-reads each item, checks free space in the
  cache and the item's folder, and runs `glister_media::reencode`: ffmpeg/ffprobe subprocesses at
  idle priority; Vulkan HEVC (`hevc_vulkan`, probed once) or `libx265`, `libsvtav1` for AV1
  (`docs/research/heavy-videos.md`: the AMD AV1 encoders pad frames). Every other stream copied
  packet for packet; MP4, else the original's QuickTime or Matroska, else skipped. The original's
  `udta`/`meta` boxes, `mvhd` times and display matrix are carried box for box. Gates: size
  (>= 100 MB saved and <= 75 %), streams and frame size, rotation, creation time, location, make
  and model, audio packet count, SHA-256 per packet and span within one frame, video packet count
  and span, file duration, full decode without error and every frame >= 30 dB PSNR on Y, U and V
  against the original at 320 px (catches green, grey and garbage frames). Synthetic tests only;
  speed on real phone videos not measured. Review fixes: quitting cancels a running job and
  waits for its thread (ffmpeg killed, working file removed); a result GStreamer cannot read at
  its frame size with a duration is skipped instead of replacing the original.
- 2026-12-05: files changed outside Glister and "Rebuild thumbnails" (#25, branch `integrity`).
  Schema v27 adds `media_items.file_modified_unix` (Unix seconds), stored with `file_size`
  whenever a file's facts are read (the indexer, a replacement; it goes with the file in
  `replace`'s file columns). Once the library opens, after the first timeline, a thread at idle
  CPU and I/O priority lists the files read (one query), then stats them one folder at a time in
  batches of 256: a file whose size, or known time, differs changed; only its header is read
  again. One library job per batch with something to record, none for a batch found as it was.
  The job checks each item still has the path seen, records the facts as a later read
  (`record_file_facts`: edited values stay, a Shotwell photo keeps Shotwell's orientation),
  forgets its content hash, perceptual signature and face scan (as a replacement does), and
  learns the time of files read before v27. The cached thumbnails go; the timeline is read again,
  the signer and, with People on, the face scanner look again: a rescan keeps the faces the user
  named, drew or rejected, at their old boxes, and drops unnamed ones it no longer finds. A note
  counts the files ("N files changed outside Glister: …"). Missing or unreadable files are not
  changed; nothing is written to a file; no row is dropped. Quitting stops it between two files.
  "Rebuild thumbnails", in the pictures' menu only, forgets the selection's cached thumbnails;
  every view asks again. Not measured at scale; a library copied without its modification times
  shows every file as changed once. Not done: a "Locate…" button in the viewer, and relinking
  outside the library folder (both deferred by the maintainer).

- 2026-12-05: accessibility baseline, part 1 (#18, branch `a11y`; no layout change). Every
  icon-only button and toggle takes its tooltip as its accessible label (`header::set_icon_label`,
  one text for both); the timelines (role grid) are named by the header's title, the viewer's
  picture (role img) by the viewer's title, and the sidebar, events, duplicates, faces and people
  lists by their page or heading. Without `gtk-enable-animations` (GNOME's Reduce Animation), the
  viewer opens and closes, cross-fades and fades in its fill at once; nothing else in Glister
  animates (skim swaps covers, no revealers, GTK animates its own widgets). Tab in the viewer shows
  its header, which stays while it holds the focus: after a second without pointer movement it was
  out of the keyboard's reach. Contrast, measured over a black and a white backdrop: the veil of
  the frosted surfaces holding text stays at 62 % (`@glister_veil`; 84 % would meet AA over any
  backdrop but changes the look, left to the maintainer), dimmed text on them from 60-62 % to
  80 %, the missing-original icon from 55 % to 65 %.
  Widget tests assert a label on every icon-only control of Photos, the viewer, a person's page and
  both Heavy views. Left: listening with Orca; the timeline's tiles are not exposed one by one
  (arrows move the selection silently); the video's mute and seek are not reachable by keyboard;
  at 1.5x text the 210 px sidebar ellipsizes "Heavy pictures", "Recently imported" and "No device
  connected"; most GNOME accents give 3.4-4.4:1 with white text, lower at 82 % over the glass in
  light; the theme's placeholder text (55 %) stays under 4.5:1 on the glass.
- 2026-12-05: Print (#36, branch `print`), no migration, no layout change. "Print…" in the
  pictures' context menu (section of Export) and Ctrl+P, on the selection or the photo viewed;
  enabled while a photo is selected, out of the Trash, no original missing. GTK's print dialog
  (`gtk::PrintOperation`, async) with the paper size and orientation embedded, plus a "Picture"
  tab: Fit (default; the whole picture, centred in the printable area, margins kept) or Fill (the
  printable area covered, cropped about the centre). One photo per page, videos left out, no
  automatic rotation (the page's orientation is the user's). Each page decodes its picture through
  `LibrarySource::picture` (full size, orientation and Shotwell edits applied) only when GTK draws
  it (`set_defer_drawing`), crops it to the part shown and scales it down to its printed size at
  the settings' resolution (300 dpi without one; never upscaled) off the main loop, and drops it
  once drawn: one picture in memory at a time, print jobs sized for the paper. A picture that cannot be read cancels the job (nothing
  printed) with a note. Colour is left to GTK and Cairo. Fit or fill, the print settings and the
  page setup stay for the session after a print; a new job prints every page (no range or
  odd/even carried over). The "Picture" tab goes through `connect_closure`: gtk4-rs 0.11's
  `connect_create_custom_widget` returns a borrowed pointer that GTK's marshaller takes as its own. Landmarks: "print: dialog opened for N photos",
  "print: page N drawn in X ms". Tested: the geometry, video skipping, the action's sensitivity,
  the menu entry and Ctrl+P, and a real run to PDF through GTK's Export action (one page per photo,
  one decode at a time), the pixel size a large scan reaches Cairo at, the tab's reference and the
  page range reset. Not tested: the dialog itself (showing it would query the system's CUPS).
- 2026-12-05: format metadata gaps (#67, branch `formats`), no migration. HEIF/AVIF sizes are the
  primary item's (`pitm`, `ipma`): its `ispe`, then its transformative properties in order (`clap`
  cropped to whole pixels, `irot`), from a bounded box reader (`metadata::heif`: the `meta` box read
  whole up to 4 MiB, every field length-checked, loops bounded by the bytes they consume); a file
  whose primary item has no `ispe` keeps `imagesize`'s size. Phones' tiled HEIC (a `grid` primary)
  read as before. XMP is read from WebP (`XMP ` chunk), HEIF/AVIF (the `mime` item of type
  `application/rdf+xml` describing the primary item, in the file or in `idat`) and JPEG XL (`xml `
  box, now also Brotli-compressed as `cjxl` stores it by default), with JPEG's precedence (EXIF
  date first, title and panorama from XMP). EXIF, GPS and Interoperability pointers of TIFF's
  `IFD` type (13), which ffmpeg writes, are read as the `LONG` they stand for, so ffmpeg-made
  JPEG XL keep their date. Stored facts of files already imported are not re-read: the integrity
  check re-reads only files that change on disk. Tests: synthetic HEIC built in the test (clap,
  irot, grid, XMP selection, invalid clap) with every truncation and single-byte change of it and
  of a fixture, and three small committed fixtures (`metadata/tests/`: libheif `clap.heic`
  1,059 bytes, `cjxl` `xmp.jxl` 589 bytes, ffmpeg `ffmpeg.jxl` 472 bytes, all synthetic).
- 2026-12-05: Night Sight, Portrait and Screenshot at import (#12, branch `capture-modes`), no
  migration. Signals and sources: `docs/research/capture-modes.md`. Night Sight and Portrait: XMP
  `GCamera:SpecialTypeID` (`…SpecialType-NIGHT`, `…SpecialType-PORTRAIT`, read from its `rdf:Bag`),
  or a Pixel name (`PXL_…NIGHT.jpg`, `PXL_…PORTRAIT[-NN]….jpg`) on a photo whose make is `Google`.
  Screenshot, only without a camera make or model: EXIF or XMP `UserComment` `Screenshot` (macOS,
  iOS), Android's `Screenshot_YYYYMMDD-HHMMSS[-display-N]` or GNOME Shell's
  `Screenshot from|From YYYY-MM-DD HH-MM-SS[-N].png` and its French `Capture d’écran du …`. The
  facts reader takes the name the file has in the library, since an import reads a temporary copy.
  Left undetected: Apple Portrait and Night mode, other makers' modes, depth maps alone,
  Motorola's `SpecialTypeID`, Samsung's screenshot names. Existing libraries are not re-read: new
  imports, and the integrity check's re-reads of files that change on disk, pick the modes up.
  Tests: synthetic JPEG and PNG for each XMP and EXIF signal, other and malformed special types,
  Pixel and screenshot names with their near misses, and camera photos named or commented like
  screenshots (never flagged).
- 2026-12-05: date ranges in search (#12, branch `date-ranges`), no migration. A word `A..B`,
  where A and B are each a year, month or day (`2019..2021`, `2019-07..2020-03`,
  `2019-07-14..2019-08`), matches the items captured from the start of A to the end of B; a range
  written backwards is turned around, and either end may be left out (`2019..`, `..2019-07`). It
  is one more date word: ANDed with the others, the same single query. Anything else with `..`
  (`2019..abc`, `...`, `2019-13..2020`) stays a text word. The search field's tooltip lists
  `2019..2021`. Not measured: the SQL is unchanged, only the bounds differ.
- 2026-12-05: place names wired in (#26, branch `places-ui`), schema v28. The hover card and the
  viewer's inspector show "Place, Region, Country" over the coordinates; search matches place,
  region and country names, folded. `--places FILE`, else `/usr/share/glister/places.bin` beside
  the face models; without it places are absent, with one stderr line. Each located item keeps a
  key into a `places` table (names once, plus their folded form); a trigger clears the key when
  the location changes; a background namer (500 items per library job) names unnamed items after
  the index loads and after each indexer run, and stops between batches on quit; a new index
  (SHA-256 recorded) renames everything. About window added (main menu) with the GeoNames CC BY
  4.0 notice. Measured (search_timing, 52k items, 9,375 distinct places, power-saver on AC, load
  3–4): +1.5–3 ms per search for words naming no place, +3–5 ms otherwise, all under 33 ms;
  lookups at search time cost +47–63 ms and were rejected (`docs/places.md`). The demo shows
  made-up places on its cards but its search ignores them.
- 2026-12-05: sidecars carry titles and comments (#27, branch `sidecar-titles`), schema v29.
  The same writer and queue as the dates: `write_values` writes the capture time, the title as
  `dc:title` and the comment as `dc:description` (each an `rdf:Alt`, `x-default` only) in one
  replace per item, and takes back out a value Glister wrote that is no longer an edit, only
  where the sidecar still holds it. Tags stay `dc:subject` and `lr:hierarchicalSubject`.
  No backfill: `media_items.sidecar_mirror` is set by a date or tag change made in Glister
  (and by merging duplicates' tags), never by an import, and never cleared. Only such items
  get their edited title and comment and all their tags (Shotwell's included) mirrored;
  an edited date is still written as before. A v28 library upgrades with nothing due.
  An undo takes its own change back out but leaves the item's other values mirrored. A
  language alternative holding other languages, or another form, is refused, the sidecar left
  as is. Carriage returns are written `&#xD;`. A rebuild reads `dc:title` and `dc:description`
  back with the dates' rule (differs from the file's and from what Glister wrote, no edit held),
  without marking the item or recording a write. Tests: Alt editing (new, changed, removed,
  escaping, refusals), darktable, digiKam and a hand-made Lightroom sample kept byte for byte,
  a sidecar changed meanwhile, no sidecar for untouched items, crash between write and record,
  a rebuilt database reading the fields back, 5,000 items tagged in one call. Not measured on
  a release build. Not done: tags read back from sidecars (darktable writes its own
  `darktable|…` keywords to every sidecar; reading keywords into tags needs a decision).
  Review fix: the sidecar's title and comment are weighed after the file's, so a title or
  comment kept as an edit (Shotwell's, on the first read after an import) wins over another
  program's sidecar. A sidecar `dc:description` equal to the file's EXIF `ImageDescription`
  (darktable copies "OLYMPUS DIGITAL CAMERA") is no comment; `PhotoMetadata` now reads it.
- 2026-12-05: viewer screen copies (#63, branch `viewer-first-open`), no migration. Once a
  picture is decoded, a worker thread (`gio::spawn_blocking`) shrinks it with Lanczos 3 to fit
  the screen's device pixels (monitor size × surface scale, fractional included); the view
  draws that copy while the picture shows no larger, else the full picture, at the same
  rectangle: no blurry frame, 100 % shows the full picture's pixels. 100 % now counts the
  surface's fractional scale (at 150 % it showed 0.75 device pixel per picture pixel). The full
  picture's GPU upload happens on the first zoom past the copy and is kept only while the item
  is shown (a view-owned texture over the same bytes, no copy). Cross-fades and the drag icon
  use the copy. Orientation and the SDR base of Ultra HDR are the decoder's, unchanged.
  Measured (release demo with a temporary 4000 or 8000 px picture edge, ~12 and ~48 MP;
  `tools/isolated` with a headless GNOME Shell 1920x1200@100 on the GPU, the demo on its
  Xwayland, 1400x900 window; AC, **power-saver** (not changed), load average 0.7–4.5; 3
  sessions each, before = df5d553): 12 MP first open to full resolution 129–144 ms before,
  119–136 after; second open 110–115 before, 112–128 after (within noise: the copy takes
  29–43 ms, about the upload it saves). 48 MP first open 423–438 → 339–374 ms, second
  393–422 → 377–378 (copy 92–151 ms). Next/previous prefetched: 12 MP 42–58 → 8–14 ms,
  48 MP 111–218 → 8–15 ms (budget 50). Each new picture's upload paint was 34–41 ms (12 MP)
  and 106–160 ms (48 MP); it now happens once, on the first zoom past the copy (37 ms, 129 ms),
  then zoom frames paint in 1.3–2.3 ms as before. Memory: each kept picture adds its copy
  (≤ 9 MB at 1920x1200, ≤ 21 MB at 2880x1800), and a picture not zoomed no longer has a full
  GPU copy. The 12 MP first open still misses 100 ms here; not measured on balanced.
- 2026-12-05: battery scrolling complaint and #66 measured (branch `perf-probe`, from 963c284,
  measurements only, no product change). Setup: release build; `tools/isolated` with a headless
  GNOME Shell 51 on the GPU (amdgpu render node), Wayland only, one virtual monitor at the
  laptop panel's 2880x1800@120 (from its EDID) at scale 1.5 (1920x1200 logical, as in the
  maintainer's monitor configuration); Glister native on Wayland, maximised, driven through
  Mutter's RemoteDesktop D-Bus API on the private bus: touchpad-like scrolling at ~1,250 px/s
  (8 s down, 8 s up, twice), then a picture opened and Ctrl+touchpad-scroll zoom (1.5 s in,
  1.5 s out, twice). Per-frame intervals from the frame clock (a temporary trace, not
  committed). **On AC** (unplugging was not possible), load average 1.1–6 from other agents,
  profiles switched with `powerprofilesctl` and restored. Demo: 50,000 items, 12 MP pictures,
  3 interleaved sessions per profile. Background load: `--demo` runs none of it, so the real
  path on the synthetic 4,000-photo library (generated, `cargo xtask synthetic-shotwell`), warm
  thumbnails, either with the face scan and the duplicate signer running through the whole
  measurement ("running", ~7 photos/s scanned, signer busy for ~65 s) or both finished
  ("idle"); the check for changed files and the place naming finish within 1.5 s of launch.
  2 interleaved sessions each. Pooled frames (zoom with the background work: the one session
  each where the double-click opened the viewer):

  | Condition | Scroll median | p5 | worst | > 16.7 ms | Zoom median / p5 / worst |
  |---|---|---|---|---|---|
  | demo, balanced | 120.6 fps | 91.3 | 25.7 ms | 0.3 % | 120.0 / 115.9 / 25.3 ms |
  | demo, power-saver | 120.2 | 78.6 | 34.2 | 0.8 % | 120.1 / 106.9 / 21.1 |
  | library idle, balanced | 120.7 | 85.2 | 35.6 | 0.6 % | 120.2 / 100.5 / 25.8 |
  | library idle, power-saver | 120.0 | 74.0 | 35.8 | 1.3 % | 120.1 / 97.3 / 29.6 |
  | scan + signer, balanced | 119.9 | 66.5 | 44.0 | 3.3 % | 120.4 / 100.9 / 32.5 |
  | scan + signer, power-saver | 119.3 | 62.6 | 43.3 | 4.2 % | 120.4 / 107.3 / 28.7 |

  No condition drops the median below 60 fps (or below 119): power-saver and background work
  each thicken the tail, background work the most (3–5× the frames over 16.7 ms, p5 down by
  ~12–19 fps), so the scan and signer do not clearly cause the complaint here and no pause is
  proposed on this evidence. A first, faster probe (~3,000 px/s, demo) gave medians of
  112–116 fps on power-saver against 118–120 on balanced. Each zoom's first step past the
  screen copy uploads the full picture: one 21–29 ms frame, then 1–2 ms frames. Real-library
  open (12 MP): first frame 9.5–15.4 ms; full resolution 128–143 ms on balanced and 166–181 ms
  on power-saver (budget 100). Not reproduced here: the battery itself (firmware power limits
  on DC, which the CPU and the integrated GPU share), the panel's real scanout and VRR, the
  maintainer's session load, a 50k real library with a cold thumbnail cache (cold renders
  competed hardest with scrolling in earlier runs: median 65–75 fps). The face scan already
  pauses on battery (UPower `OnBattery`); the signer, the changed-files check and the place
  naming do not. Next step: a `--profile` session on his laptop, on battery, as planned.
  **#66 does not hold on the GPU** (same setup, power-saver, 4 sessions each, window tiled to
  half width): first Favourites visit 31.6–38.8 ms against 9.7–10.9 ms on later visits, with
  the demo data changed (for the measurement only) so that no heart shows before Favourites, and
  33–47 ms with a heart already on the first screen; the first return to Photos, which draws no
  new heart, also costs 24–26 ms against 8–13 ms later. The ~100 ms was Xvfb's software
  rendering; a first visit stays within the 50 ms budget, so no preload was added.
- 2026-12-05: rotate (#15, branch `rotate`), schema v30. Two square buttons, rotate left and
  rotate right, at the right of the header before the main menu, and the same two in the
  viewer's header before the faces and ⓘ toggles; Ctrl+R and Shift+Ctrl+R (Shotwell's), listed
  under Pictures in "Keyboard Shortcuts". They turn the selected photos of the timeline shown
  (Photos, an event, an album, a tag, search results, a person's photos), or the photo the
  viewer shows, which stays open. Insensitive with no photo to rotate; not in the Trash; videos
  are left out (they play as their file says). Undo and redo put back the exact orientations.
  Storage: only `media_items.orientation` changes, marked `EditedFacts::ORIENTATION` in
  `edited`; the original is never written. A rotated photo is rendered from its stored pixels
  in the library's orientation (`Edited::turned`: thumbnails, viewer, export, print), and a file
  read or a Shotwell re-import no longer replaces its orientation. The sidecar mirrors it as
  `tiff:Orientation` (`sidecar_orientation`), and a sidecar orientation differing from the
  file's is adopted when the file is read.
  A photo from Shotwell without edits there, shown as its file says, turns from that
  orientation (its file is read at the first rotation); a rotated photo stays turned when its
  file is replaced or shrunk. The header's minimum width with a selection grew by the two
  buttons, about 60 px.
  Limits: a rotation made in Shotwell without any other edit is still shown as the file says
  until rotated in Glister; a rotated photo offers no Motion Photo clip; a rotated HEIF, AVIF or
  JPEG XL shows no face boxes; the zoom returns to fit once the turned picture is decoded; the
  demo library refuses rotation (its pictures are painted); no rotation from the Events cards
  or the grids of faces.
- 2026-12-05: Settings → Background work (Innocuous, Balanced, Aggressive: 1, half the
  processors less two, or all less two threads; schema v31), followed by the face scan,
  shrinking and re-encoding, always at idle priority.
- 2026-12-05: tag suggestions. A background pass after the indexer describes each photo with
  DINOv2 ViT-S/14 (`docs/models.md`; schema v32, `photo_themes`), at the Background work pace.
  A tag's "Find suggestions" opens the photos whose three closest tagged photos average a
  similarity of 0.7 or more, most alike first (up to 200; the tag needs three photos);
  "Add to tag" tags the selection, undoably, and the suggestions follow. Only what the user
  tagged teaches it: a skipped suggestion is not remembered. Videos are not described.
- 2026-12-05: Duplicates find copies turned otherwise than their picture (signatures compared
  in the four quarter turns, shapes as long side over short side), and the photo kept takes the
  rotation of a copy moved that the user rotated in Glister or Shotwell, unless rotated itself
  (not undone with the move, as merged tags are not). Dated photos look for copies by capture
  time instead of by bins, which keeps grouping near its earlier time.
- 2026-12-05: face crops of a photo rotated or edited are cut from the picture as shown; the
  mapping runs on the crop thread, and People's avatars are cut again after a rotation.
- 2026-12-05: Empty Trash is in the danger colour and says what emptying frees ("Empty Trash
  (4.2 GB)…"), the sum of the trashed files' sizes.
- 2026-12-05: Duplicates no longer hold back a copy with named faces: the faces the user named or
  corrected move to the photo kept, turned as its file shows the picture, with their ids, names
  and rejections; the kept photo's own unnamed detection of the same face goes, one the user named
  there wins. The copy is scanned again if restored (not undone with the move, as merged tags are
  not).
- 2026-12-05: every header action that deletes or takes items out is in the danger colour. The
  timeline no longer aborts when the tile under the pointer is recycled (GTK's leave event came
  while the layout held the state). Tagged photos are described first, so every tag can be
  matched long before the whole library is.
- 2026-12-06: header icons: a calendar before Change date, a minus before Remove tag and
  Remove from album, the Trash before Delete tag and Delete album, sparkles before Find
  suggestions. The sidebar's first heading sits 16 px below the header, as far as from its left
  edge. Settings keep to a centred column at most 640 px wide (#76): in a scroller, GTK sized the
  page's width for its height at full width, which wrapped text answers with the window's width.
- 2026-12-06: Share is a menu with an icon, in the header and the viewer: Export to a folder,
  Send by email, Copy originals, then Open with and Set as wallpaper; Export is no longer a
  button of its own (Ctrl+Shift+E still opens it). "Remove location" is a setting (Settings →
  Export, on by default; schema v33) instead of a check in each Share menu and in the export
  dialog, which says what becomes of the location. Copy originals, a drag and the wallpaper hand
  the originals, as before.
- 2026-12-06: Settings: the library folder shows in a read-only path field with Change Folder…
  beside it; the photo and video rescaling cards warn in the warning colour that the originals
  go to the Trash for 30 days; People's texts say the scan runs locally.
- 2026-12-06: "Remove all metadata" is a setting too (Settings → Export, off by default; schema
  v34), for exports as before; the export dialog says what the copies keep. The viewer's
  Slideshow shows a play icon.
- 2026-12-06: Share: Export to a folder applies with an original missing, as before (it reports
  the files it cannot read); the other Share entries still need every original.
- 2026-12-06: Importing a device: the bar pulses on a timer while the device is listed. A phone's
  camera folder of thousands of files reports nothing until it is read over MTP, so the bar
  stood still though the window answered. A comparison cancelled or cut short keeps the hashes
  it read, so a phone's files are not read again at the next scan.
- 2026-12-06: Importing a phone or a camera compares each file by its fingerprint (its size and
  the SHA-256 of its first and last 64 KiB) with the library's items of its size, fingerprinted
  on the disk; folders on a disk are still hashed whole. Measured on a Pixel 9 Pro over USB:
  a 64 KiB read takes 6 ms (12 ms at most), against 35 MB/s for photos and 15 MB/s for videos
  read whole: about 12 ms a file instead of 30 s to over a minute a gigabyte. Listing a camera
  folder of a few thousand files takes tens of seconds the first time, in GVFS; the bar pulses
  meanwhile. Each photo sampled held its EXIF thumbnail in its first 64 KiB, for the import grid
  to come.
- 2026-12-06: Importing shows the new photos and videos in a grid, newest first by month, as the
  timeline does (the same view, fed by thumbnails read from the folder or the device): Import
  All copies them all; a selection (click, Ctrl+click, Shift+click, rubber band, Ctrl+A) offers
  Import Selected. A photo's thumbnail is the one its EXIF block holds in its first 64 KiB, read
  on one thread as tiles scroll into view; a photo without one is read whole and decoded in the
  sandbox; videos show a placeholder for now. The grid's items are files, never the library's:
  the selection actions do not see it.
- 2026-12-06: the import page shows the new photos and videos and nothing else once read. The
  header's title counts what the folder or the device holds ("Pixel 9 Pro (… photos and
  videos)"); one button imports them all or the selection, saying how many and what they take
  ("Import All (58 photos and 2 videos, 5.3 GB)", "Import Selected (…)"); "Delete after import"
  sits in the header for a device. Files that could not be read go to the notifications. Square
  tiles crop a thumbnail by its own shape instead of squashing it into the item's, which a file
  not yet imported does not have.
- 2026-12-06: the import page, continued. Reading and comparing say only the phase and the
  counts, centred, without the device's path. "Delete after import" follows the import button.
  Videos show their poster frame: GStreamer reads it where the video is (an `mtp://` URI through
  its GIO source), seeking to the index and the frame instead of copying the file. While
  importing, the grid stays: each file the library then holds, copied or held already, turns
  green with a green check, the selection's shape in green, and the header shows the progress
  and Cancel. The import tells each file held through its own channel; the progress may skip
  steps, the held files may not. Once done, a frosted card over the files gives the number
  imported in large, the files already in the library and those deleted from the device below,
  then the time and what went wrong.
- 2026-12-06: each device's sidebar row has an eject button, as in Sustain: it ejects the volume,
  or unmounts it where it cannot be ejected, and says when it may be unplugged; refused while
  that device is read or imported. While a device's files are copied, its row shows Sustain's
  turning green badge. The import's report counts apart the files already in the library and
  those repeated on the device or in the folder: one number lumped them as "already in the
  library". A click puts the report card away. The header's progress sits as far from Cancel as
  from the header's edges. The progress bars' counts sit 4 px above the bar.
- 2026-12-06: a timeline whose thumbnails were forgotten (a photo turned, thumbnails rebuilt)
  asks again for those of its tiles at its next layout, even without new items, and drops the
  requests made before, whose answers may show the picture as it was (#78: a person's photo
  could stay unrotated until restart).
- 2026-12-06: each DCIM folder of a device remembers how far it was imported (schema v35,
  `device_marks`): the latest file listed once all are in the library, else the earliest one
  left (not chosen, failed, not reached, unreadable). The next scan leaves the files older than
  that, less 48 h, unread, and says how many were "imported before"; "Check All Files" reads them
  too, after a camera's clock was reset. A phone's folder is named by its URI (gvfs names the
  phone by its serial number), a card's by its volume UUID and path; a folder listed with an
  error keeps its mark, a mark later than now is none, and cameras over gphoto2 and cards
  without a UUID have none. New files are imported oldest first.
- 2026-12-06: review (gpt-6.2-astra high) of the import page, #78 and the cut-off: fixed a file
  repeated on the device holding no mark back (its twin could go before an import), the eject
  of a drive with several volumes (the whole drive ejects; an unmount alone says when another
  volume is still in use), and thumbnail replies asked before `forget_all` landing after it.
  Declined: an old file copied onto a card later hides behind the mark (the design Julien chose;
  Check All Files recovers it), ejecting a card while a folder on it is imported (the copies
  fail and are reported; nothing is lost), the title's count when a file cannot be compared.
- 2026-12-06: the 35 migrations of the alpha are squashed into one, version 1, while the
  maintainer's library is the only one: its SQL is the schema they built, reformatted with the
  comments the migrations gave each table and added column; a fresh v1 library and the
  maintainer's (schema 35, then set to 1 by hand) hold the same 54 tables, indexes and trigger,
  comments and spaces aside. The migration machinery stays (copy before an upgrade, one
  transaction each, refusal of a newer or unversioned database); the next schema change is
  version 2, and brings back a test of an upgrade from version 1. Review (astra high): the
  copies kept before an upgrade are now pruned newest first by time, as versions started
  again; a test that claimed an upgrade from version 2 starts from the library as it is.
  Declined: quoting the five renamed tables' names as SQLite stored them (no effect).
- 2026-12-06: release builds (`.github/workflows/release.yml`, `docs/packaging.md`). A `v*` tag
  builds the .deb for amd64 and arm64 in `debian:testing-slim` on GitHub's runner of each
  architecture (trixie has neither ONNX runtime 1.23 nor glycin 2), installs each in Debian
  testing and Ubuntu 26.04 (`apt-get install`, then `ldd` for a missing library), and attaches
  both to the tag's release, a pre-release for an alpha or beta. `tools/build-deb` keeps the plain
  version at the tag `v<version>`; the workflow refuses a tag that is not the workspace's version.
  No CI-equivalent gate runs there (the project has no CI): run the full gate before tagging.
  Checked locally for amd64: built in `debian:testing-slim` at a local tag (`0.1.0~alpha.1`,
  126 MB), installed in `ubuntu:26.04` and `debian:testing` with no missing library. The website
  links the releases, says where the package installs, and its copy was rewritten; the gallery
  screenshots lost the 7 px frame their capture had and are rounded in CSS.
  Reviewed by gpt-6.2-sol high: fixed the ref interpolated into a `run:` script (now an
  environment variable), a tag on a commit that also carries the workspace's own tag passing
  the version check (now the package's version must be the tag's), and the manual dispatch's
  publish path (case-insensitive `startsWith`, full refs skipped): only a tag push publishes now.
  Six website claims made exact (cached thumbnails, a nearby town, events of dated photos,
  lossless JPEG XL not downsized, sending keeps full size, a re-import adds). Declined: a tag
  moved between the two architectures' checkouts.
  The first run of `v0.1.0-alpha.1` built arm64, then stopped at the version check: a container
  job runs its steps with `sh` (dash), which has no `${VAR/a/b}`. The workflow now runs them with
  bash, and one architecture's failure no longer cancels the other's build.
- 2026-12-06: sharing hands what is shown (`main_window/share.rs`, `share.rs`). A photo edited in
  Shotwell or rotated in Glister leaves as a copy made as Export makes it (full size,
  `COPY_QUALITY`, the edits rendered, metadata kept, or without location while "Remove location"
  is on), whatever the way: e-mail, "Open with…", the wallpaper, Ctrl+C and a drag, from the
  timeline or the viewer. Other pictures leave as their originals, as before. A drag and Ctrl+C
  must offer their files as they start, so they offer a file list (`share::content_later`) whose
  copies are made when another application first reads it, once for all its readers; its formats
  are the list's MIME types only, as a value read in this process would be wanted at once.
  "Copy originals" is "Copy" again. Answered from memory (`LibrarySource::edited`, the store's
  edited photos). Test: an edited and a plain photo by e-mail, Ctrl+C read twice, a drag and the
  wallpaper.
  Reviewed by gpt-6.2-sol high: fixed the list read in this process, which must answer "not
  supported" for GTK to fall back to the written list. Declined: a later edit rendered in a copy
  read after it (the clipboard is read as shown then), the originals of a mixed selection held
  back when its copy fails (as with Remove location on), a clipboard kept 24 h past the copies'
  pruning, and the copies of a drop abandoned mid-read left to that pruning.

- 2026-12-06: edits made in Glister are stored (#28, schema v2). `photo_edits` holds a photo's edits
  in the form Shotwell stores its own (`Edits::to_shotwell`, read back by the same parser): once
  edited in Glister they replace Shotwell's, which an import keeps updating underneath; reverted
  they are empty, undone to none (NULL) Shotwell's show again. A photo is edited in the
  orientation it is shown in, which its edits then hold: an import no longer turns it, a revert
  neither. Edits and that orientation are the file's, and go with it when the file is replaced or
  put back. `set_edits` and `restore_edits` report the states before and after, for undo.
  `shown_as_their_files` now counts a Shotwell photo whose edits are NULL, as Shotwell stores no
  edits: such a photo, rotated in Shotwell but shown as its file, turned from Shotwell's orientation
  on its first rotation in Glister. Reviewed by gpt-6.2-astra high: the first version marked the
  orientation as rotated in Glister, which a replaced file inherited; the edits hold it now, and
  the caller gives the orientation shown (exact, from memory) rather than an SQL guess. Declined:
  undo after a re-import that turned the photo in Shotwell, and undo after a replaced original
  was deleted for good (both a visible, undoable wrong edit).
- 2026-12-06: the Edit card (#28, `docs/editing.html` mockup B; `edit_card.rs`, `app/editor.rs`).
  ✎ Edit in the viewer's header opens a frosted card in place of the filmstrip, Light (levels on
  the photo's histogram, exposure, contrast, highlights, shadows) and Colour (temperature, tint,
  saturation), with Shotwell's ranges. A thread of its own decodes the photo once and renders each
  change at the screen's size, newest only (about 7 ms for 2880x1800, release); the change is
  stored once the slider rests 0.5 s, as one undo step (`Step::Edits`), and before any undo. ✦ Auto
  ports Shotwell's Enhance (`Adjustments::auto_enhance`), Compare shows the photo without any
  edit while held, Revert… clears every edit after a confirmation, undoably. Done and Esc close
  the card, which follows ← and → and closes for faces and slideshows; the full picture is
  decoded again once it closes. Checked on the synthetic library in an isolated session.
  Reviewed by Claude Fable 5.2 medium: fixed an editor thread left waiting (with its photo) when
  its opening was dropped once decoded, a failed store leaving the card on unstored values, and a
  card reopened before its last change was stored showing the colours before it. Declined: a change
  made in the last 0.5 s before closing the window (the write queue is abandoned at quit, as for
  every action), and the timeline read again after each stored change (as after a rotation; at
  most twice a second, on the library thread, previews unaffected).
- 2026-12-06: crop and straighten (#28, `docs/editing.html` mockup C; `crop_mode.rs`). The ⌗
  button beside the rotate buttons, in the viewer or on the one photo selected in the timeline,
  opens the mode; its header keeps only its title. Ratios Free, Original, Square, 3:2, 4:3, 16:9,
  5:4 with a portrait/landscape toggle, a ±15° Straighten slider (Shotwell's range), corner and
  edge handles, a thirds grid while dragging; the box never leaves the turned photo's corners.
  Apply or Enter stores straightening and crop as one undo step, in Shotwell's form (crop box in
  the straightened stored pixels), and comes back to the Edit card if it was open; Cancel, Esc and
  an Apply that changes nothing store nothing. The rotate group is 36 px wider, so the narrow
  header widget tests moved from 1060/1200 to 1100/1240 px. Reviewed by Claude Fable 5.2 medium:
  fixed a rotation stored or undone under the open mode (its box, in the previous orientation,
  stored another region), an undo under it leaving Apply comparing against a stale crop, and the
  keys not given back to the viewer when it closed.
- 2026-12-06: header groups. Change date, Share, Add and Remove (from the album or tag) are
  linked; so are a page's own actions when several (Find suggestions, Rename, Delete tag; Rename,
  Delete album), set apart by a separator. Short of room, labels shorten before anything folds
  ("Suggestions", "Date…", "Remove"; `FittingLabel`); the menu and the accessible label keep the
  whole text. A group folds whole. Reviewed by gpt-6.2-sol: fixed Rename lost when going between
  an event's page and an album's or tag's, and labels left short once a group had folded.
- 2026-12-07: red-eye (#28, `docs/editing.html` mockup D; `red_eye_mode.rs`). The Edit card's
  tabs Light | Colour are followed by ◉ Red-eye, which opens the mode: a circle follows the
  pointer, a click fixes the eye under it at once (dashed mark; a click on a mark takes it back),
  Size 8–80 screen pixels across, Clear takes back every fix (Shotwell's too), Apply/Enter one undo
  step, Cancel/Esc nothing. Fixes are kept in the stored pixels, where Shotwell applies them first;
  the editor maps clicks through crop, straightening and orientation (round trip tested in the six
  orientations, and a click on a straightened, cropped photo fixes that spot). The crop and
  red-eye modes share the viewer's way in and out. Reviewed by Claude Fable 5.2 medium: no defect.
- 2026-12-07: a photo's edits in its sidecar (865a9a0, 57eca5b). Glister's edits go under its own
  namespace (`glister:Straighten`, `Crop`, `RedEyes` and the nine sliders), Shotwell's exact
  values, the one exception to "standard tags only" (AGENTS.md). A crop on a photo not
  straightened also goes under Camera Raw's `crs:HasCrop`/`CropLeft`…`CropAngle`, as fractions of
  the stored pixels; a straightened one does not: Adobe documents neither the frame nor the sign
  of `crs:CropAngle` (darktable's importer reads the keys as two corners of the tilted box, and
  importers reverse-engineered the sign), so the plan's "matches ours exactly" was wrong. Mirrored
  through `photo_edits.sidecar_transformations` and the existing due query, no schema change;
  Shotwell's own edits are never written. A file read takes a sidecar's edits as made in Glister
  unless the photo holds some already (even reverted or undone), so a rebuild restores them.
  Reviews, one round each. Claude Fable 5.2 medium on the writer: no defect; fixed its
  observation that another program's `crs:` crop would be overwritten then removed (now kept
  unless it is exactly the one Glister wrote). gpt-6.2-astra high on the read-back: fixed 2 (an
  adopted edit now reloads the timeline, else the next edit started from the uncropped state;
  "Replace with…" now keeps the sidecar's record with the item, so the old file's crop comes back
  out of the sidecar that follows the item, and a replaced file in the Trash gets none); declined
  3 (out-of-range or sentinel values only a hand-edited sidecar holds, a red-eye radius 0 that
  drops its group, and properties nested in `xmpMM:Pantry`, which the reader already shares
  with the title and date).
- 2026-12-07: Flatten postponed (Julien): with edits in sidecars it is less pressing. Pre-decided:
  an Export-style render swapped in through "Replace with…", the original to the Trash (never
  deleted at once), Motion Photo treated as a video, Ultra HDR as an ordinary photo where
  possible. Open: output format and quality (the reason for the delay), the original's camera
  fields, clearing the rotation once baked, and #82. Issue #84, split from #27.
- 2026-12-07: #85 (Julien, office test): while a folder is read or imported, a row under Recently
  imported leads back to its page; Photos and Recently imported fill as each file is stored (a
  reload at most once a second); events still come at the end. Astra high: 2 fixed (the missing
  files check no longer runs on each of those reloads; the row's selection uses its own
  visibility); declined 2 already caused by the indexer's reloads (a hover card closed, a held
  press on a tile that moved). Editor, Julien's asks: crop opens on Free; the scroll wheel sizes
  the red-eye circle; the Edit card's and mode bars' buttons and sliders are the header's
  glass, larger. Fable medium: no defect.
- 2026-12-07: People (Julien): a group's "Is this X?" is answered from its card's menu (a
  secondary click) in the overview too, and the groups to confirm come first in "Who is this?".
  Sol review: 2 fixed (an answer whose suggestion changed since the menu opened is refused; a
  card loses its menu when the overview is read again); declined the answer lost when the
  window closes while the group's faces are read. Two gate runs each had one popover test fail
  under load (header `the_add_menu…`, smart albums `a_search_is_saved…`), both passing alone
  3/3: timing-sensitive, watch them.
- 2026-12-07: header folding (Julien's idea): a linked group (`LinkedGroup`, in place of a
  `gtk::Box`) moves its last buttons to "More actions" first and keeps its first longest; the
  menu follows what is left; the group rounds itself (overflow clip). A person's faces put
  all six selection actions in one group, Confirm first. Sol review: fixed the group's
  minimum (its first button, short); declined the separator's few pixels reserved while it
  folds (as before). Only Confirm keeps the accent in that group; Use as main face is plain
  (Julien).
- 2026-12-07: slider knobs on the glass are accent pills; the Edit card and the crop and
  red-eye bars sit 24 px above the bottom edge (Julien). Then (Julien): pill everywhere,
  header included, without the white ring; no rest mark under the card's and the straighten
  sliders; both levels handles in the accent (`.edit-card .levels` colour).
- 2026-12-07: HEIF thumbnails slow at the office (Julien). Measured on synthetic 12 MP HEICs
  (512 px tiles, as phones write them): about 280 ms each through glycin (its HEIF loader
  ignores the size asked and decodes in full), about 14.5 a second with 8 renderers, against
  about 340 a second for JPEGs in process. libheif's ffmpeg decoder is about 30 % faster but
  libheif prefers libde265 when both are installed. Each such photo was decoded once for the
  grid, again for Duplicates (128 px) and the tag themes (256 px): these two now read its
  cached thumbnail, unedited (`ThumbnailCache::unedited_picture`), or render and cache it.
  JPEGs are unchanged. Signatures from the thumbnail are 1 level from the original's in every
  test scene. Astra review: 2 fixed (a rendered copy is read back through the cache's JPEG, so
  a hit and a miss sign the same pixels; it is written without replacing a thumbnail the grid
  stored meanwhile). Also found: glycin's shared loader takes the scheduling class of the first
  thread that used it, so an idle background job can leave thumbnails at idle priority for the
  session (reproduced). Fable second opinion: fix by a warm-up from a normal thread at start,
  not by separate pools, since glycin's own thread pools leak the class too.
  `glister_media::start_decoders`, in `main` before the store opens, polls the load of a 1 × 1
  PNG once: that first step creates glycin's thread, from the main thread (astra review: a
  warm-up on a thread of its own could still lose the race). `faces/tests/glycin_priority.rs`
  fails without it (the HEIF loader at `SCHED_IDLE`).
  Still caller-dependent: the `blocking` pool glycin's client converts frames on (an ICC
  transform), which grows from whichever thread asks.
- 2026-12-07: one Glister per library (#86, Fable's plan, agreed by Julien). `main` takes the
  library's lock (`LibraryLock`, `library.db.lock`) before anything opens the database, first
  run included, and hands it to the library thread; `--import-shotwell` and the people
  commands take it too. A launch that finds it held registers as a launcher only (never the
  primary instance) to raise the running window; when none answers (a command, or a Glister
  closing) it shows "This library is in use" in a non-unique application and fails. An
  unlockable lock file is shown in an alert. Astra review: 3 fixed (the launch that found the
  lock held could become the primary instance and take the activation of a Glister still
  starting; a lock failure was only on stderr; the test now checks the thread holds the lock).
  Declined: the lock dropped when the database fails to open (as before), and a people command
  during a first run's creation reporting no library.
- 2026-12-07: Ctrl + scroll over a page that shows the thumbnail slider steps it, a step a wheel
  notch, larger upwards; a touchpad's pixels count 50 to the step (Julien). A capture-phase
  scroll controller on the pages stack, so the page does not scroll meanwhile; the viewer, an
  overlay outside it, keeps its own Ctrl + scroll zoom. Checked with real wheel events under
  Xvfb. Sol review: the test now checks the controller's handler is connected.
- 2026-12-07: memory of the main process (Julien: about 3 GB, never given back). Cause: the
  tag-suggestion pass loaded one DINOv2 model per background thread in the window's process and
  decoded there; glibc then kept what was freed in its per-thread arenas. The pass now runs in
  `glister-themes-worker` (JSON lines on pipes, a model per thread, idle priority), started for
  a pass and gone with it; a worker that dies ends the pass, and the photos left are described
  at the next start. Measured (3,000 synthetic photos, JPEGs of 4 to 6 MB, Xvfb, release,
  balanced, AC, load average 12 to 16 from other agents, 10 background threads), anonymous
  memory of `glister`: 2.04 GB while describing and 1.24 GB after, now 0.57 GB and 0.56 GB, as
  without the model; the pass takes 124 to 133 s (131 s before). The worker holds about 1.4 GB
  while it runs. Tried and dropped: fixed glibc thresholds (`M_MMAP_THRESHOLD` 128 KiB: 0.26 GB
  after, but warm thumbnails 2,100 → 1,200/s), `arena_max` 2 or 4 (more kept), one model fed
  batches in process (1.31 GB after, the pass 181 s). Review (gpt-6.2-astra): a worker thread
  that panicked left the pass waiting for ever, fixed (the worker exits); declined: GLib debug
  messages on the worker's output, starting with fewer models when one fails to load, running
  on when idle priority is refused (the face worker does not either).
- 2026-12-07: tag suggestions have a switch in Settings (#87, Julien), off in a new library and,
  through migration 3 (`preferences.tag_suggestions`), in an existing one: nothing is described
  until it is turned on, and what was described is kept. The pass reads the setting before each
  batch. While they are off a tag shows a dimmed "Suggestions are off" in place of "Find
  suggestions", and while People is off the viewer shows a dimmed face button in place of "Faces
  in this photo"; both say where to turn the feature on, through the notification path.
- 2026-12-07: audit round (#89 to #106, opened by Gemini 4 Neon, audited by gpt-6.2-sol, triaged
  on each issue). Fixed: the Trash's deletions take the files lock (#89); a move the organiser
  could not settle stays journaled, and its item is left out of the next plan (#90); an import
  takes the files lock before it makes a day folder (#91); shrink says "colour profile" only when
  cjxl refused, and scales a resolution only where it is stored (#92); ffmpeg and ffprobe read
  local files only, and a box with an impossible size is refused (#93); deleting the face data
  says when the write-ahead log keeps older pages, and Settings shows what the library says
  (#95); a faces worker thread that panics ends the worker, and a cluster too small unlabels its
  faces (#96); no worker starts when nothing is left to scan, and no recompute while People is
  off (#97); the tag suggestions pass stops on battery (#98); the organiser leaves a file whose
  folder leads outside the library (#99); a photo put back keeps a rotation made since, empty
  Shotwell tag names are skipped, a typed tag name holds no control character (#100); the viewer
  opens on the largest thumbnail kept, and the hover card reads its details during its delay
  (#101); a set lookup in "Move to new event" (#103); the settings' types come from the domain
  crate, without conversions (#105); the organiser's probe makes its own folder (#106). Closed
  without a change: #94, #104. Left to measure first: #102, and the recompute's cadence (#97).
  Not measured: the viewer's first frame and the hover card's landmark, before and after.
  Reviewed by gpt-6.2-astra high, one round: 4 fixes, 2 declined (a tab in a tag name is
  refused on purpose; the viewer's cache holds a few hundred thumbnails).
- 2026-12-07: files and folders dropped on the window, or pasted with Ctrl+V, open the import
  page with only those listed (#81): `ImportFrom::Files`, `folder_import::scan_files`. A drag
  that started in Glister and Glister's own clipboard are refused. A paste from another
  application is not covered by a test (the test's clipboard is Glister's own).
- 2026-12-07: "Show in library" in the picture's menu, outside Photos and the Trash (#83):
  Photos, the picture selected alone and scrolled to. "Show event" is not built.
- 2026-12-07: the picture's menu in five sections, in Julien's order (#83): open and show, file,
  change, send out, put away. "Faces in this photo" left the menu; the header and the viewer keep
  it. The Share menus, the header's and the viewer's, offer only what sends pictures out: export,
  email, wallpaper. Copy (Ctrl+C) and "Open with" are the picture's menu's; the viewer has no
  "Open with" any more.
- 2026-12-08: viewer header (Julien): Edit, "Change date…", Share and Add are one linked group,
  as the selection's in the grid; Add (album or tag, for the picture shown, not in the Trash)
  shares `selection_actions::add_menu`. Slideshow stays on its own. Rotate, crop and "Faces in
  this photo" sit centred just before the heart in both headers (AGENTS.md "Header layout"): in
  the grid, `RotateButtons` moved from `Header` into `SelectionActions` and shows while a photo
  is selected out of the Trash and Missing files, instead of staying greyed at the right. The
  README shows the website's screenshots (`website/assets`); its own older PNGs are gone.
- 2026-12-08: Settings is a window of its own, as Sustain's (#108): a modal window, transient for
  the main one, whose titlebar holds the tabs (Library, Browsing, Export, Heavy files,
  Recognition, About), each a 32 px icon over its label, and the close button. One width for
  every tab; a tall tab scrolls. About (icon, version, licence, links, warranty, the GeoNames
  credit) is the last tab, which the menu's About opens; `about.rs` and `Page::Settings` are
  gone. Esc closes it through a shortcut, as the main window's. Landmark: `settings: shown on`.
- 2026-12-08: videos rotate (#109). The header's rotate buttons, in the grid and the viewer, turn
  videos too, once confirmed: `glister_media::video_edit::turn` copies an MP4 or QuickTime file
  into the working folder and sets its video track's display matrix (36 bytes) to the next quarter
  turn; the gates prove the copy is the original byte for byte but for those bytes, and that
  GStreamer reads the new orientation. `glister_app::video_edits::turn` then puts it in place
  through the replacement step (original to the Trash, undo puts it back), one job at a time.
  No GPU, no re-encoding; Matroska and other containers are refused and said. Photos still turn
  at once in the database; a mixed selection does both. Landmark: `videos turned:`.
  Astra (xhigh) review: taken — every replacing job (shrink, turn) now runs one at a time
  (`heavy::Each` holds one lock), so undo entries follow the jobs' order; the timeline mapping is
  read again before the job reports, so the viewer plays the new file; a read-only original is
  copied through the working file's own handle. Declined: an external edit during the copy, a
  composed QuickTime track offset, quitting mid-file, free space counted twice (existing limits).
  Fragile: a thumbnail asked for the old path between the commit and the mapping refresh may be
  cached under a matching fingerprint; turning again names the copy `a-1-1.mp4`.
- 2026-12-08: videos trim (#110). Edit, on a video, opens a trim row under its controls: Start
  and End take the position shown (marks on the seek bar), Trim… asks, then the job runs through
  the same path as a turn (`glister_media::video_edit::edit`, `Edit::Trim`; the UI's
  `VideoEdit`, one confirmation, note and undo for both). ffmpeg copies the packets from the
  keyframe at or before the start to the keyframe decoded at or after the end (`-ss` at that
  keyframe, `-t` to the next one's decoding time), then the original's movie metadata is carried
  as a re-encode does. Gates: same streams, codecs, orientation and container facts; each
  stream a run of the original's packets, byte for byte (SHA-256), all shifted by one time;
  the video exactly the chosen keyframe-to-keyframe run; a full decode without error giving one
  frame per packet; GStreamer reads it. Open GOPs (HEVC with leading pictures that need the group
  before) fail the decode gate and are kept, said. Landmark: `video trimmed:`.
  Astra (xhigh) review: taken — a trim names the file it was chosen on, and the job keeps an
  item holding another file by then (a second trim queued on the first one's result, or after an
  undo, would otherwise cut the wrong footage); a file with a top-level box ffmpeg would not
  write again (an XMP `uuid` packet) is refused. Declined: the audio ending at the end keyframe's
  decoding time (what was chosen is always kept), Cancel on the confirmation closing the trim
  row, and the viewer playing the trimmed file after an undo (as for a turn).
- 2026-12-08: trims hold on real files: lossless when the keyframes allow, else re-encoded.
  A trim copies the packets only when the keyframes around the marks keep at most 1 s more at
  each end (`LOSSLESS_SLACK`) and every gate passes; otherwise, or on any failed gate, it
  re-encodes exactly the part chosen with the Heavy files codec and quality at the video's own
  size (other streams copied, the container chosen as a re-encode chooses it) through the
  re-encoder, which takes an optional `Part`. Re-encode gates: streams, metadata, every frame
  but the first at its original time less the cut, the other streams runs of the original's
  shifted as much, and the side-by-side decode frame for frame (PSNR). An odd frame size, which
  4:2:0 cannot keep, is refused when it must be re-encoded. The re-encoder (Heavy files too)
  now encodes in the source's own time base (`-enc_time_base:v demux`): it rounded a variable
  rate's frame times to the nominal rate's grid. The timing check allows a millisecond
  (`MOVIE_TICK`): MP4 stores a late video's start in the movie's time scale, and ffmpeg rounds
  it to milliseconds for very fine video time scales (1/300,000,000). The lossless gate now compares the copy's frames with the frames the
  original shows there, decoded from the keyframe before (open GOPs, which lose leading
  pictures, fall back to a re-encode), in the file's own time base (a variable rate no longer
  merges frames). Fragmented files (`moof`, `sidx`, `mfra`, `styp`) are accepted; Apple timed
  metadata tracks (`mebx`), which ffmpeg writes broken, are refused. A trim keeping every frame
  is refused. Battle test on every video found on the maintainer's machine (outside the
  library): 446 files, 1,326 cuts (start, middle, end): 1,254 trimmed (HEVC, H.264, AV1,
  MPEG-4, VP9); 51 refused (Apple metadata tracks, Vorbis or data streams MP4 cannot hold,
  unknown boxes, odd sizes to re-encode); 10 failed with the original kept (a damaged header,
  a truncated file, videos below the encoder's minimum size); 6 files ffprobe cannot read.
  End-to-end viewer test: `crates/app/tests/video_trim_window.rs`.
- 2026-12-08: Settings is flat, as Sustain's: no card frames, each section a heading over its
  settings (`settings_window::section`), the library's management mode titled "Your files". A
  tab is as tall as its content, up to the main window's height, then scrolls (was a fixed
  640 px). Review declined: the cap is taken when Settings opens, not when the main window
  resizes under it.
- 2026-12-08: export feedback like the import's (#111). Export closes its dialog, which is now
  the form only; the progress ("Exporting 3 of 40", a bar, Cancel) shows in the notification
  pane while the user goes on browsing, in the grid or the viewer, then what was exported, as
  the folder import's card says it (`report_card.rs`, shared): the number exported first, the
  videos left out, the folder and time, what went wrong, and "Show in Files" (the first copy
  selected in the file manager); a click puts it away. One export runs at a time; another is
  refused with a note. The one-notification-path rule holds: the job and its report are rows
  of the same pane (`Notifications::start_job`, `Job::report`), notes show above them. An
  export that fails as a whole says why in the card, until put away; Glister holds the
  application while an export runs, so closing the window does not cut a copy short. Review
  deferred: the pane covers the middle of the viewer's filmstrip while a batch runs.
  Then, at the maintainer's request: the report is a card centred over the window, frosted
  as the import's (`ReportCard` places itself; the window frosts it as a pane), not a row of
  the bottom pane; "Show in Files" is flat; in both reports the tick sits before the number.
  Budget: opening a picture at full resolution is now 225 ms (was 100 ms, `CLAUDE.md`), at the
  maintainer's request; #63 keeps the 48 MP first open, which misses it.
- 2026-12-08: licensing audit (gpt-6.2-astra, xhigh), its must-fix items done. The package
  now carries `CRATE-NOTICES`, the licence and notice files of the 236 crates built into the
  executables, each text once (`cargo xtask crate-notices`, run by `tools/build-deb`; the
  BSD, MIT, Unicode and IJG terms ask for them in a binary), and `NOTICE` says where the
  source is, credits the Shotwell port (LGPL-2.1-or-later, its text now in `LICENSES/`), the
  IJG, YuNet with its MIT text, and DINOv2 (Apache-2.0, no upstream NOTICE), which it
  lacked. About credits Shotwell, as its LGPL asks where the copyright is shown. Each
  release's text says where its complete source is, the crates' included (GPLv3 §6). The
  package lists its three models by name, and carries the Rust standard library's notices
  from the toolchain (`RUST-LIBRARY-NOTICES.html`); `NOTICE` adds the Google MIT code inside
  `brotli-decompressor`, which its licence file omits. Review declined: notices for 46 crates
  the platform's graph lists but a build may leave out (more is harmless). Not done (should, not must): AppStream metainfo,
  a trademark search for the name.
- 2026-12-08: About's licence notice and credits sit in their own card; the Shotwell credit
  says only that photo edits use its ported code for compatibility with its filters (with its
  copyright and licence, which its LGPL asks for). Decided (#115): Glister ships no Shotwell
  code. Its own edit engine replaces the port, and the Shotwell import becomes best-effort
  through a mapping table (no internal migrator: an existing library re-imports). The
  maintainer's Shotwell edits are kept in a private export to check against. Releases: an
  alpha holds every feature; a beta is an alpha used daily for a month; stable after three.
- Research for #115: [native colour handling and Shotwell's stored edits](research/edit-engine.md),
  with synthetic RGB reference values for the replacement importer.
- 2026-12-08: Glister's own edit engine (#115): `crates/edits` replaces the Shotwell port,
  which is deleted with its LGPL text, its `NOTICE` section, About's credit and the README's
  mention. The engine works in linear light on floats and rounds once: exposure in stops and
  the white balance as channel gains; then the tone (levels, contrast, shadows, highlights)
  as one gain for a pixel's three channels, read from its brightest, so hue and saturation
  stay; then saturation in OKLab. Its own Auto (levels from the histogram, shadows opened on
  a dark photo) and red-eye fix. The geometry keeps the format's facts (straightening onto
  the canvas holding the whole turned picture, crop box in that canvas), so the crop mode is
  unchanged. Edits are kept as `glister-edits 2` text and under the sidecar's namespace
  version 2.0: text and sidecar values of the old form (Shotwell's units) read as no edit.
  The Edit card's sliders all run from -100 to 100.
  Shotwell's edits are converted **when read** (`glister_shotwell_import::edits`), not at
  import as first planned: an existing library shows them without importing again, and
  there is no schema change. Straightening, crop and levels are kept as they are; each slider
  goes through a table of numbers fitted on a synthetic picture (grey ramp and colour
  patches) against the port's renderings before it was deleted; Shotwell's Highlights and
  Temperature each move two of Glister's sliders. Fit on that picture, RMS of 8-bit values:
  levels under 1 for ordinary points, exposure under 3, shadows 1 to 6 (9 at Shotwell's
  maximum), highlights 1 to 7 down to -24, saturation 3 to 11, contrast 4 to 13 (21 at
  -16), temperature and tint poor (Shotwell's are additive shifts; 4 to 32). Red-eye fixes
  are not converted, and external-editor copies not used: the import summary counts both.
  The synthetic Shotwell database declares its tables from the format's facts.
  Cost (example `edits_cost`, 24 MP JPEG straightened, cropped, every slider set; AC,
  balanced, load average about 4 from other work, old and new run back to back twice, ms):
  viewer edited 448 and 408 before, 394 and 338 after; 672 px copy 353 and 349 before, 321
  and 302 after; straightening and crop 91 and 117 before, 60 and 49 after; the colours alone
  44 and 59 before, 78 and 54 after (saturation's three cube roots a pixel are its cost: 8
  ns a pixel on one thread without it, 22 with).
- 2026-12-08: the crop mode's Auto (#116): `glister_edits::auto_framing` reads the photo's
  stored pixels at 640 px. A scanned print (one sheet on a plain bed: the rim gives the bed,
  one component of at least 4 % that fills its smallest enclosing box to 97 %) is levelled
  and cropped to its paper; any other photo gets an angle alone, when its edges agree on one
  in three of its four quarters; otherwise nothing, and a notification says so. The
  proposal is shown in the mode, for Apply to store or Cancel to drop. It is worked out on
  the editor's thread (landmark `crop auto`); the detection itself takes 7 to 10 ms on a
  640 × 480 picture (release, on battery, balanced, load average 8: not a budget number).
  Reviewed once by gpt-6.2-astra xhigh: 1 fix (Enter waits for Auto), 2 declined (a print
  whose white border is as light as the bed is cropped to its picture; the portrait and
  landscape toggles stay sensitive while Auto works, some milliseconds).
- 2026-12-08: `v0.1.0-alpha.9` released (#115, #116), built by the release workflow for amd64
  and arm64, installed on the maintainer's laptop. The Shotwell edits set aside in the
  private export are all still in his library as imported, none replaced by a Glister edit,
  and the new reader converts every one with nothing left out.
- 2026-12-08, after alpha.9: widget tests wait for the frames a change needs (#107: the Add
  menu opened on a button the next layout folded away, which hid it; `run_for` now waits
  until each window drew two frames). Face crops after a rotation: since a face grid keeps
  the faces that did not change, its avatars were never shown again, so never cut again;
  an avatar now asks for its crop again by itself, at once if on screen, else when it next
  is (`face_avatar::forget_all`). Heavy jobs leave four physical cores free (`AGENTS.md`,
  `tools/isolated`). Open decision: #119, the library keeps nothing of Shotwell's.
- 2026-12-08, #119 decided and done: the library keeps nothing of Shotwell's. The store has one
  neutral, one-time import (`LibraryStore::import_library`, `crates/library_store/src/import.rs`):
  an item whose path the library holds is left as it is, with everything about it; the others
  come in with their event, tags, edits and rotation, all Glister's own from then on. The
  importer converts Shotwell's edits into Glister's when it reads them, and tells a photo
  rotated in Shotwell by reading the photo's own orientation (0.3 ms a file on the laptop's
  SSD, first pass, one thread; a file that cannot be read comes in as its file will say).
  Migration 4 drops the four `shotwell_*` tables and clears the mark that told a capture time
  set in Glister from one set in Shotwell, which only the merge read. An event or a tag comes
  with the first of its items that is added. Shotwell's stars are not kept: four or more make
  a favourite, as its flag does. Gone on purpose: the merge that followed Shotwell import after
  import (and its store code, about 40 tests), the path of an externally edited copy, ratings.
  The migration cannot convert the Shotwell edits a version 3 library stores verbatim (the
  store does not know Shotwell's format): the maintainer's were converted by a one-off tool
  before his upgrade, on a backed-up database, after a rehearsal on a synthetic library made
  by the installed alpha.9. `AGENTS.md`: Glister is family software, and an import leaves
  nothing of the program it came from. Review (Fable tier, one round): nothing in the new
  import; three states only a version 3 library could be left in (keywords written for an
  unmarked item, a photo unread and rotated in Shotwell, a library orientation that is not
  the file's on a photo nobody rotated), each counted on the maintainer's library: none.
- 2026-12-08: `v0.1.0-alpha.10` released (#119, #107, face crops after a rotation), built by
  the release workflow for amd64 and arm64, installed on the maintainer's laptop. His library
  is still at schema 3 with its edits converted: it upgrades at the first start.
- 2026-12-08: Glister and Sustain point to each other: the same component (the other
  application's icon, a few words, a way there) on both websites, under Install, and in both
  READMEs, under Support. Each site styles it with its own colours.
- 2026-12-09: performance pass, measured on the synthetic library (50,000 photos, 2,000
  videos; release, laptop, on AC, balanced; load average 1 to 6, from this session's own jobs
  only). Two changes, both to tag suggestions, no migration:
  1. The pass describes every photo from its thumbnail in the grid's cache
     (`ThumbnailCache::unedited_picture`, now for JPEGs too), rendered and cached when the grid
     has not shown the photo yet. Since 1c87cad a JPEG was decoded at full size in glycin's
     sandbox for the 224 pixels the model looks at. The worker alone, 480 JPEGs of 4 to 6 MB,
     old and new run in turn, twice: with 8 threads 43.6-44.3 ms a photo before, 27.2-27.5
     after with an empty cache and 34.1-34.3 with a full one; with 1 thread 143.8 before, 86.0
     and 73.8 after. The vectors move a little: against the old ones, cosine 0.990 at the
     median and 0.949 at worst on 8 public-domain photos (two different photos: 0.23 at the
     median). The embedder keeps its identity, so the vectors already stored stay and are
     compared with the new ones, as a HEIC's (from its thumbnail since c8b80fa) already was
     with a JPEG's. A full pass now leaves every photo's thumbnail on disk (25 KB each here,
     about 1.3 GB for 50,000), which the grid then reads instead of rendering. Duplicates'
     signer is unchanged: its rule for a JPEG moved to `glister_media::photo_signature`.
  2. "Find suggestions" compares vectors with `Embedding::similarity` (eight sums the compiler
     vectorises) instead of one running sum: a tag of 2,600 photos among 50,000 described,
     1,139-1,244 ms before, 396-456 after, on every processor (`suggestions_at_scale`, an
     ignored test). Loading the 50,000 vectors takes about 100 ms more (sqlite3), unchanged.
  Measured and left alone. DINOv2 on the processor does not scale with threads: 75 ms a photo
  on one thread, 144 each on four threads of one 8-core cache domain and 280 each on eight
  (27.8 and 28.6 photos a second), 105 each on 2 + 2 threads across the two domains; twelve
  threads reach 43 a second. Shared prepacked weights (`with_prepacked_weights`) and one model
  fed batches change nothing (30 a second at best); batches of 8 inside one-thread sessions
  are worse (21 a second over 8 processes, against 40 one photo at a time). So more background
  threads buy little here, and a full cache above is slower than an empty one because all
  eight threads then sit in the model at once. A smaller model (#80) is what would move it,
  for videos too (#120), whose poster frames are already in the same cache.
  Everyday interactions under Xvfb, where only the processor-side landmarks count: favourite
  2-3 ms; select all 1.7 ms; a tag's items 4.5 ms; search 20 ms; a rotation reads the timeline
  again (47-61 ms on the library thread, 5 ms of grouping on the main loop), then the copies
  twice (22-27 ms each), the heavy lists (48-58 ms) and the events (10-17 ms), all off the main
  loop (#102: no change proposed). Reading the timeline as a table scan sorted afterwards
  instead of walking its index would save about 20 ms of 60 (sqlite3 shell, rows printed): not
  done, the read is off the main loop and the start within its budget. Not measured: anything
  on the GPU (scrolling, #75). Review: Gemini 4 Neon (xhigh, through `agy`), one round, no
  finding; it proposed the table scan and the batches above. gpt-6.2-astra's audit stopped at
  its usage limit. `agy` over SSH ignores the keyring: run it with `SSH_CONNECTION`,
  `SSH_CLIENT` and `SSH_TTY` unset to use the machine's own sign-in.
- 2026-12-09: tag suggestions for videos (#120), schema v5. A video is described by the frames
  along it: one for every 5 s, 1 to 24, each the keyframe at the middle of its stretch, in one
  GStreamer pipeline (`glister_media::video_frames`), in the themes worker; the frames are not
  kept, only their vectors. Measured on a real library (aggregates only; laptop, on AC,
  balanced, load average 2 to 6, hardware decoding): opening a video takes 80-115 ms, a
  keyframe 10-36 ms (4K: 35), an exact frame 75-110; the worker takes 271 ms a video with 8
  threads (6 frames a video, 45 ms a frame all in) and 781 ms with one. Why several frames: in
  64 % of the videos of two frames or more, a frame is below 0.7 to the poster frame. Tagged
  videos ranked against their tag's photos (area under the curve): 0.917 with the poster frame,
  0.928 with the mean of the frames, 0.933 with the best of a frame every 10 s, 0.940 with the
  best of a frame every 5 s; photos among photos, 0.943.
  The rule: an item is scored by its best vector, and each tagged item counts once among the
  three closest, by its own closest vector (gpt-6.2-astra's point on the design). Counting
  each vector instead let one tagged video's frames be the three examples: per item, videos
  rank 0.954 instead of 0.946 with a quarter fewer untagged videos offered, photos 0.986
  instead of 0.985.
  Storage, the maintainer's choice of three measured: a vector is 384 signed bytes, its largest
  value at 127 or -127, in `item_themes`, instead of 1,536 bytes of f32 in `photo_themes`: a
  quarter of the space, for photos too. Two photos' similarity moves by 0.0004 on average and
  0.003 at worst; 0.2 % of the offers differ, and the 200 shown for a tag are 99.8 % the same
  (16-bit floats: 0.02 %). Migration 5 converts the stored vectors (`themes_in_bytes`): on a
  copy of a real library every vector is kept, 0.9999 to its original at worst, and the upgrade
  takes 1.05 s with the copy it keeps. The database file does not shrink by itself: the pages
  freed are used again, and nothing compacts the live file. Fewer frames, measured and not
  chosen: every 10 s and 12 at most keeps 55 % of the vectors and ranks the same, but offers
  13 % fewer of a tag's own videos.
  "Find suggestions" compares the bytes as stored, written so that the compiler multiplies
  eight values at a time on any x86-64 (25 ns a pair of vectors; 43 ns widening first; f32 20 ns
  over four times the memory), and its threads take the candidates in blocks of 256: equal
  shares put every video in one thread's share (1.3 s). `suggestions_at_scale`, 50,000 photos
  of which 2,600 tagged: 400-426 ms before, 287-291 after; with 2,000 videos of 6 frames, 100
  of them tagged: 498-510 ms. Reading the vectors of a real library: 24 ms instead of about 100.
  Failures: a timeout, or a file GStreamer cannot open or read (its resource errors), leaves
  the video for another pass; any other error records it as undecodable, as a photo's does.
  Review: gpt-6.2-astra high, on the workstation, one round: 1 fix (a file that could not be
  read was recorded as undecodable), 1 declined (32 long videos in one batch, at one thread,
  delay turning suggestions off by up to two minutes of idle-priority work).
  32b09cc's vectors, checked on a real library against the stored ones: a tag's own hidden
  photos rank 0.943 with stored vectors, 0.942 new or mixed; a new photo against stored
  examples is offered 7 % less often, at the edge of the threshold, and as often when all are
  new. Nothing is described again.
  Not measured: machines without hardware decoding; several worker threads opening a hardware
  decoder at once on other graphics cards (8 at once are fine here). Not tried: scaling the
  frames in the pipeline (a frame costs 143 ms all in on one thread, 75 of them the model).
  For #80, the model tooling is in `target/model-tools` (uv, Python 3.12, onnx, onnxruntime
  1.23.2, the version Debian ships).
- 2026-12-09: smaller models (#80): both embedders ship with their weights stored as 16-bit
  floats, widened to fp32 when the model loads. DINOv2 44.5 MB (was 88.5), SFace 19.4 MB (was
  38.7); the package is 68.8 MB (was 128.4), 117.5 MB installed. Measured against the fp32 files
  (`docs/research/smaller-models.md`): DINOv2 on Caltech-101, 6 of 7,909 offers change side at 0.7
  (the 8-bit storage of vectors changes 17), same speed; SFace on LFW, 70 of 65,077 pairs change
  side at `link`, 1 face of 16,697 placed otherwise by the people model, clusters and suggestions
  identical, 15 % faster, up to 60 MB more memory in the face worker. 8-bit and 4-bit weights and
  integer arithmetic are ruled out (2.5 to 28 % of the offers change). Decided by the maintainer:
  the 0.1 % is accepted; the files are made by `tools/model-tools/shrink_weights.py` and published
  once as release `1` of `open-glister/glister-models` (a repository of its own, so that Glister's
  releases page lists only versions of Glister), where `cargo xtask fetch-models` gets them; new identities
  (`dinov2-small-f16`, `sface-2021dec-f16`), so an existing library describes its items and scans
  its faces again in the background, what the user said untouched. The release workflow now loads
  both models after installing the package, on amd64 and arm64. Not measured: that the files
  decide the same on arm64. Tools: `tools/model-tools/`, `crates/faces/examples/compare_embedders.rs`.
  Describing with a copy of the model for each thread scales poorly (#122, not an easy fit: `ort`
  runs a session through `&mut self`).
- 2026-12-09: `v0.1.0-alpha.11` released (#120, #80): tag suggestions for videos, vectors in
  384 bytes (schema v5), both embedders with 16-bit stored weights. Built by the release workflow
  for amd64 (68.8 MB) and arm64 (66.9 MB); both models load after installing on Debian testing and
  Ubuntu 26.04, on both architectures. The Ubuntu install check failed twice on 404s from Ubuntu's
  security mirror and passed on a re-run. Not installed on the maintainer's machines yet: at its
  first start a library upgrades to schema 5, then describes its items and scans its faces again
  in the background.

- 2026-12-10: night remarks, first batch. Website: the performance paragraph states three
  claims, no "Measured" line (#123). "Add to tag" in the accent, and accent buttons of the
  header dim while disabled (#126). Header 56 px (was 50): toggle buttons 26 px in a track
  with 4 px around them, every other header button and the search field 34 px (#125).
- 2026-12-10: one status pill (#124, `notifications.rs`). Notes, what a job did (a tick, one
  sentence from `Report::text`, its button; until closed when the report has notes, else 10 s)
  and running jobs share one frosted pill, as wide as what it says. A job fills the pill with
  the accent as far as it is and ends with Cancel when it can be cancelled; of several jobs
  the pill shows the one started last that can be cancelled, else the one started last; a
  note takes the pill over and gives it back. Moved into it: reading and copying a folder or
  a device (the page's two bars and the header's Cancel are gone), the Shotwell import's
  steps, shrinking (the header's bar and Stop are gone), the face scan in every view (the
  People page's line is gone; a scan that stopped says why until closed), and the results
  that the card centred over the window gave (`report_card.rs` is removed). Settings →
  "Keep my library organised" keeps its own bar, in its own window.
  Mockups for the maintainer: `docs/mockups/status-pill.webp`, built (fill, accent tick) on
  the left, alternative (nested bar, green tick) on the right, light and dark.
  Reviewed by gpt-6.2-astra high: 3 fixed (a job without Cancel hid a job with one; the
  scan's failure went after 4 s; the progress was not exposed to assistive technology), 1
  declined (a result that arrives while a sticky one shows replaces it).
  Measured (release, demo 50,000 items, headless GNOME Shell on the GPU, 1920x1200@100,
  maximised Mosaic, wheel-like scrolling at ~1,250 px/s through Mutter's RemoteDesktop API,
  3 x 5 s per session, 3 interleaved sessions each; AC, balanced, load average 2-6.7 from
  this session's own builds), median fps per session: parent (aef38d8) 89.7-91.5, this
  change 88.7-90.3, this change with a job's pill on screen (a temporary build) 87.7-91.1;
  paint average 1.28-1.33 ms, 1.40-1.54 ms (the taller header blurs more) and 1.68-1.77 ms.
  Not animated: the pill takes its new width at once (GTK's size interpolation measured the
  rows narrower than they can be, with a warning each time). In the headless shell only
  scrolling reached the window, not clicks or keys, so the pill was put there by the build.
- 2026-12-10: the trim strip (#127, `trim_strip.rs`). Edit on a video shows, under the
  controls, 12 frames of it from end to end with no gap, under a frame in the accent whose
  two sides are handles: dragging one sets that end and takes the video there, what is cut
  is dimmed. "Start here" and "End here" stay, for the keyboard and the exact position; the
  marks on the seek bar are gone. The frames come from `video_strip` (media) through
  `LibrarySource::video_strip`, on a thread of their own, each stretch filled as its frame
  arrives; a stretch that would repeat a keyframe shows the one before it. Closing the row
  stops the decoding. The player's thread now makes only the last of the seeks that came
  faster than it makes them (a handle or the seek bar dragged).
  Measured (release; two synthetic one-minute clips, a keyframe each second, in memory; AC,
  balanced, load average 4.7-5.8 from this session's own gate): 12 frames reduced from the
  video's own size took 1.70-1.86 s (1080p H.264) and 3.13-3.42 s (4K HEVC), of which the
  conversion of full frames was most at 4K. The strip's pipeline now makes its frames small
  before converting them: 1.40-1.61 s and 0.82-0.90 s, first frame after 0.20-0.29 s.
  Posters, which share the pipeline at the video's own size, did not move: 283-445 ms and
  475-685 ms before, 287-431 ms and 475-685 ms after. Landmarks, under Xvfb: "viewer: trim
  strip, first frame after" 254-413 ms, "viewer: trim strip filled in" 810-1381 ms.
  Reviewed by gpt-6.2-sol: 2 fixed (where the two handles met, the end one could not be taken
  again; a press on a handle moved it before any drag).
- 2026-12-10: Export is a frosted panel, exports videos and says the sizes first (#128,
  `export_dialog.rs`). The panel is a pane of the window's glass frame, in its middle, as a
  window of its own cannot be frosted: no title, the button says "Export 12 Photos and 3
  Videos". Esc, Cancel and a click beside it close it; while it shows the window's other
  shortcuts wait and the rest of the window cannot take the focus. Videos
  (`media/export/video.rs`, with `ffmpeg` as for heavy videos): "Original" copies the
  streams; 2160p, 1080p, 720p or 480p, those under the tallest video chosen, scale into
  H.264 (x264 medium, CRF 23) in MP4 with the sound copied, upright. A video the heavy
  videos' allowlist refuses (HDR, 10-bit, interlaced) or whose sound MP4 cannot hold goes as
  it is, and the report counts it. Metadata as for photos, from Settings: with everything a
  copy as it is is the file byte for byte; without the location only the creation time, the
  make and the model are given again, and only picture and sound are kept (a data track may
  locate each frame); with nothing, no tag at all. Tests read the copies back with ffprobe
  and search their bytes for the coordinates. Cancel kills ffmpeg and removes the unfinished
  copy. One bar shows the originals' size (one query, `LibrarySource::export_sizes`, before
  the panel shows) and in it about what the copies will take, following the choices. The
  pill's progress moves within a video; the result reads "12 photos and 3 videos exported".
  The note "Edits made in Shotwell are not applied yet" is gone: they are, since #29.
  Measured (release, Xvfb; AC, balanced, load average 1.3-2.3 with another session's gate
  running): "export: panel opened" 0.4-1.2 ms after the shortcut for 2 and for 76 items,
  the sizes' query included. The JPEG estimate was set on the 76 demo photos exported at
  2048 pixels, quality 90: 51.4 MB written, 0.25 byte a pixel (the first guess, 0.35, said
  73.1 MB); the other qualities are in the usual proportions, not measured. One minute of
  1080p H.264 made 720p by the same ffmpeg arguments: 8.4 s; copied as it is: 0.2 s. The
  two synthetic videos of the scratch library are 10-bit: they went as they are, counted in
  the report, so the pill moving within a video was seen in tests only.
  Review (astra, one round): fixed, a `.qt` video failed to copy without its location, as
  `ffmpeg` cannot name a container from that extension. Opened #137: a place an AVCHD
  camcorder writes inside the H.264 stream survives a copy made as it is. Declined: a
  smaller copy loses QuickTime's own keys and the subtitles (a copy, and said in the
  module); a disk filling during a video fails each video left instead of stopping.
- 2026-12-10: Keys and the wheel for editing (#129, `shortcuts.rs`, `viewer.rs`,
  `crop_mode.rs`). Ctrl+E does what the viewer's Edit button does (`Viewer::toggle_editing`:
  the Edit card on a photo, the trim row under a video, or closes it); in the grid, where the
  header has no Edit, it opens the one item selected in the viewer first, as the ⌗ button
  does for the crop mode (one function now, `Navigation::open_selected`). A plain E was
  not taken: every action of the table is a Ctrl key, and Shift+Ctrl+E is the export's.
  Shift + scroll over the photo in the crop mode moves the straightening's slider by its own
  step, 0.1°, a notch (`straighten_by_notches`: it sets the slider, so the box, the preview
  and Apply are the slider's). Alt + scroll over the photo under the Edit card turns it a
  quarter turn a notch, down for right (`turn_by_notches`: it clicks the header's rotate
  buttons). Ctrl stays the viewer's zoom; a touchpad's scrolling adds up to whole notches
  (64 pixels each, as the viewer pans a notch), counted only while the key is held. The table holds keys only: the wheel's gestures are in
  the tooltips of the slider and of the viewer's rotate buttons. Ctrl+R and Shift+Ctrl+R
  were checked by a test in the grid, the viewer and under the Edit card, where they already
  worked (the card opens again on the photo turned). The crop mode still has no turning, by
  key or wheel: its box maps the photo as it is turned, and a turn there would drop the box
  being drawn. The key for Auto crop comes with #121.
  No hot path changed and no new landmark: the key takes the paths of the buttons. Seen in
  the release build under Xvfb with real key and wheel events (xdotool) on the scratch
  library: Ctrl+E from the grid, Alt + scroll both ways, Shift + scroll 7 notches up then 3
  down (0.7° then 0.4°), a plain and a Ctrl scroll doing nothing there. No touchpad was
  tried: its notches are tested by the numbers only.
  Reviewed by gpt-6.2-sol: 3 fixed (GTK's discrete scroll controller, put before the
  picture's own, swallowed a touchpad's small steps of zoom and pan: the notches are now
  counted here; Ctrl+E under the crop mode closed the card it gives back; Ctrl+E opened the
  card over a slideshow). The fourth, scrolling counted from before the key was held, went
  with the first.
- 2026-12-10: Files dropped from another application on an album or a tag of the sidebar
  (#131, `sidebar.rs`, `folder_import_page.rs`, `main_window.rs`, `folder_import.rs`). Each
  row of an album that takes pictures by hand, and of a tag, takes a list of files (not a
  smart album; not a drag that started in Glister, as on the window). The drop goes through
  the one import flow: the same page, the same comparison and copy, nothing imported before
  Import is clicked. The page carries what comes after (`Then`): its title names where the
  files go ("For the album “…” (3 photos and videos)") in place of their names, and when the
  import ends the items imported and those the library held already are added through the
  same change as the header's "To album…" and "Tag…" (`add_ids_to_album`,
  `add_tag_to_ids`): one action to undo, said in the import's report with its Undo button
  ("… Copied in 1.2 s. Added 3 photos and videos to “…”."). Undo takes them out of the album;
  it never undoes the import. When every file dropped is in the library already there is
  nothing to click: they are added at once, with the usual note. A cancelled import adds what
  it imported and what was held. The title, not the Import button, says where they go: a
  longer button fell into the header's "More actions" menu in a 1000-pixel window.
  The pipeline now names items: `Scan::held` (the library's items that hold the folder's
  files, each once, from the comparison's own map: no query added) and `Report::items` (those
  stored). A file found at its name as an item during the copy (`Report::duplicates`, which
  the scan normally finds first) is not named. A file held both in the Trash and out of it is
  named by the item out of it (`SameSizeItem::trashed`); one held only in the Trash is added
  to the album as the trashed item it is.
  No hot path changed; one landmark (`sidebar: files dropped on an album or a tag`), and the
  import's and the tags' own. Not measured: the scan pushes one id per file held. Seen in the
  debug build under Xvfb, from the window test over a real store (drop on the tag with one
  new file, its report, then three held files tagged at once); a real drag from another
  application was not tried, the drop signal was emitted.
  Reviewed by gpt-6.2-astra (high), on the workstation, this machine's quota being empty: 2
  fixed (a file held by a trashed item and a kept one could name the trashed one, and the
  album then showed nothing; an album or a tag deleted while its import ran lost the
  import's report to the error). Declined: the duplicate found only during the copy (above),
  and the report's Undo button staying after a later action, where it does nothing: hiding
  it would hide the report.
- 2026-12-10: Folders for albums and tags in the sidebar, by drag and drop, and Delete on
  their rows (#130, `sidebar.rs`, `main_window.rs`, `library_store/src/{albums,tags}.rs`,
  migration 6). A row dragged on another of its kind asks for a name and makes a folder
  holding both; on a folder it goes in; on its section's heading (or on "New album") it goes
  back to the top. Folders are always open, as the tag tree is.
  Tags: a folder is a tag with tags under it, nothing more: no kind was added, and a parent
  tag may still be on pictures. A new folder is a new tag on no picture. `move_tags` moves
  tags under a tag, a new one or the top in one transaction, refuses a tag under itself or
  beside one of its name, and marks the sidecars of every item under the tags moved
  (`sidecar_mirror`, as a rename does): their hierarchical keywords follow, seen in the app
  test over a real sidecar. A tag left with no tag under it and no item (the Trash's counted)
  goes away, then the one above it if that left it empty too; what is returned
  (`TagPlacement`) brings them back, and `place_tags` undoes and redoes. A note with Undo
  says so only when a folder went away.
  Albums: a folder is the name its albums share (`albums.folder`, migration 6), not a row of
  its own: it holds no picture and is gone with its last album by construction, with no rule
  to enforce. Neither `albums.parent_id` with a kind nor an `album_folders` table, which the
  issue's direction named: both need those two rules written and tested. The price: one
  level only, and albums given the name of a folder there already join it. `place_albums` is
  the move and its undo; a deleted album comes back in its folder. Smart albums go in
  folders too: nothing sets them apart there.
  Delete: the Delete key on the album or tag row with the focus, and "Delete…" in the row's
  menu (secondary click), go through the page's existing confirmation and undo; the wording
  now says that no photo is deleted and that the album or the tag itself is lost. Deleting a
  tag folder deletes the tags under it, as deleting any tag did, and Undo restores them. An
  album folder's row has no menu: it goes when its albums are dragged out (#138 for a menu
  there, and for "Move to folder…" from the keyboard).
  Measured, release build, AC, `balanced`, load average 4 (not idle): listing 500 tags in
  the sidebar 11.3 ms before, 11.2 ms after; 200 albums 4.4 ms before, 4.4 ms after with 9
  folders (best of 20, three runs each, a throwaway test). A first version with a drag source
  and a click gesture on each row cost 13.4 ms for the tags: both are now one controller on
  the list. Landmarks: `sidebar: N albums moved`, `sidebar: N tags moved` (0.7 ms and
  0.03 ms in the demo). Seen in the release build under Xvfb in the demo library, light and
  dark, with real drags (xdotool): album on album, tag into a folder, out on the heading,
  tag on tag in a folder, Ctrl+Z, the row's menu.
  Reviewed by gpt-6.2-astra (high), on the workstation, this machine's quota being empty: 1
  fixed (the rows' drop target now takes "move" for the rows dragged, so files dragged from
  an application offering only to move them were accepted, and that application could
  delete them once dropped: files are taken only when a copy is offered). Declined: undoing
  a move under a tag with nothing under it and no item removes that tag (the sidebar never
  moves a tag under one without tags under it: it makes a folder), and two moves of one
  album queued before the sidebar is read again undo to the wrong folder.
- 2026-12-10: "Set place…" gives a town's position to pictures and videos without one (#132,
  `ui_gtk/src/place_dialog.rs`, `library_store/src/locations.rs`, `places/src/names.rs`,
  `metadata_writer/src/sidecar.rs`; `docs/places.md` has the detail). Made like "Change
  date…": one dialog on the selection or the picture viewed (Ctrl+Shift+P, and the menu,
  under "Change date…"), one change, one Undo that gives each item back what it held, "no
  place" included. Type the first letters of a town, choose it ("Town, Region, Country"),
  Enter. A selection of both kinds changes only the items without a place, the dialog says
  so, and the places of the others are offered first ("Same place as a selected picture"),
  which is the issue's "same place as this photo". No header button: at 1000 px the
  selection's actions already fold into the header's menu.
  Search by name: `Places::named`, a prefix of the folded name (no case, no accents, a
  hyphen as a space), the index file unchanged; the folded names are sorted in memory at
  the first search. The file holds no population: namesakes come in the alphabetical order
  of their countries, the towns the library already uses first.
  The sidecar did not state positions at all: it now writes one set by hand as
  `exif:GPSLatitude` and `exif:GPSLongitude`, under the title's rule, with
  `sidecar_latitude` and `sidecar_longitude` (migration 7) recording what was written, and a
  library built again from the files reads it back. A library upgraded writes, at its next
  start, the position of the items already located by hand (a Shotwell import's) whose
  sidecar Glister keeps. Export keeps or removes these positions as any other (tested).
  Measured, release build, AC, `balanced`, load average 1.4–3.5: on the full index (69,987
  places) the first search, which sorts, 25 ms; then "s" (7,817 towns) 0.28 ms median, "sa"
  0.08 ms, "saint" 7 µs (`places_timing`). In the application, from the key to the answer
  in the window, library thread and the library's own places included: 33 ms for the first
  letter, then 0.1–1.5 ms; setting one item's place 1.2 ms. Landmarks:
  `places: N found for L letters in T ms`, `places: N items placed`, `N items put back`.
  Seen in the release build under Xvfb on the two synthetic videos, light and dark: the
  menu, the dialog empty, typed, the place set, "same place", Undo. There, one row of
  pixels of the towns no longer listed stays under the list until the next full redraw
  (gone with `GSK_DEBUG=full-redraw`: GTK's damage tracking, not the list's content); not
  seen on a real display yet.
  Reviewed by gpt-6.2-astra (high), on the workstation, this machine's quota being empty: 1
  fixed (Enter pressed before the towns of the name just typed were found set the place
  still listed from the letters before: nothing is selected until the answer comes).
  Declined: an item indexed before this version whose only position is in another
  program's sidecar is still without a place, and setting one replaces that position, as a
  date set by hand does (reading every file again at the upgrade is out of proportion); a
  position another program half corrected in the sidecar loses its other half at Undo; a
  video exported at its own size goes as the file is, without the place set by hand; a
  search by place keeps an item moved elsewhere until it runs again.
- 2026-12-10: the status pill's buttons and width (#139, `notifications.rs`, `style.css`,
  `folder_import_page.rs`). Its buttons are flat: the action (Cancel, Undo, Show in Files)
  filled with the accent as the application's suggested buttons, Close plain; 6 px from the
  pill's top, right and bottom edges, their radius the pill's less that margin. The pill
  eases from one text's width to the next's (a `gtk::Stack` of two faces interpolating its
  size, as Sustain); each face's label sits in a constant-size widget (`Text`), without
  which GTK measures the incoming face at the outgoing width and warns. "Show Imported"
  left the import page's header for the pill, as the result's action; a drop onto an album
  or a tag keeps Undo there instead. Nothing runs at rest: no timer, tick or draw function
  was added, the stack ticks only during its 200 ms transition, and a job's progress
  rewrites the face shown in place. Scrolling the 50k grid under the pill, release, AC,
  `balanced`, load average 1.5 to 4 (not idle), three runs each: 86.5 to 91.3 fps median
  before, 86.6 to 93.4 after; paint 1.2 to 1.4 ms before, 1.1 to 1.3 after.
  Reviewed by gpt-6.2-sol, on the workstation, with #140: 2 fixed ("Show Imported" clicked
  over the viewer left it open over the imported pictures: it closes; the pill's test
  held only before any test that installs the stylesheet: it installs it).
- 2026-12-10: the Export panel says less (#140, `export_dialog.rs`). No Metadata row and no
  note under the size bar; "on the long edge, never enlarged" stands on two lines, dim,
  to the right of the size list, the custom edge between the two when it shows. The bar's
  two texts now count in the panel's width, which the removed texts no longer set. Not a
  hot path: nothing measured. Reviewed by gpt-6.2-sol with #139: nothing found here.
- 2026-12-10: the Edit card shows nothing of the photo before while the next one opens
  (#146, `edit_card.rs`, `style.css`). Not reproduced as reported: on HEAD, and in the
  installed alpha.11, whose viewer follows the same way, the card is opened again on the
  photo the viewer moves to, a change still moving is stored for the photo it was made on
  first, and nothing made after the move is written to the photo before; a test over a
  real library (`crates/app/tests/edit_card_window.rs`) and one over the test library,
  with every key that moves, hold that. What was wrong is what the card showed meanwhile:
  the next photo is decoded for editing on its own thread, and until it was, the card kept
  the histogram and the sliders of the photo before, with controls that took no click but
  looked as if they did (the glass buttons keep the text's colour when disabled). The card
  is now empty, at rest and dimmed until its photo is open. With the card open the arrow
  keys, Page Up/Down, Home and End are the only ways to another photo: the filmstrip is
  hidden, the wheel zooms. New landmark `edit card: photo opened after`: 753 to 947 ms for
  a 50-megapixel JPEG, five moves, while the viewer shows it in 34 to 64 ms (release, AC,
  `balanced`, load average 3, a gate running: not idle).
- 2026-12-10: sidebar folders are made at once and named in place (#141, `sidebar.rs`,
  `main_window.rs`). An album dropped on an album, or a tag on a tag, makes the folder at
  once, named "New folder" ("New folder 2"… when the name is taken beside it, whatever the
  case), and its name is edited in its row (`Sidebar::name_folder`): a field in place of
  the name, with the focus, the text selected. Enter or the focus going elsewhere keeps the
  name typed, Esc or an empty name the one it has. Two steps to undo, the name then the
  folder: each is a whole change of its own (the folder is stored before its name is
  asked), where one step would have to hold its entry back until the field closes. An
  album folder being a name its albums share, naming it puts them all under the new name
  in one transaction (the existing `PlaceAlbums`, so Undo is exact even when the name is
  another folder's, which then takes them); a tag folder is renamed as any tag, its
  sidecars following. The field gives the focus back before it leaves its row: taken out
  with it, GTK moved the focus to the next row, which the list marked as the page shown;
  and it leaves once GTK is done moving the focus, not while it does. No popover is left
  for folders; nothing renames an existing row in place (F2, double click): that needs
  focusable folder rows and a way in, left to the rows' menu (#138). Looked at in the
  window with real drags and keys. Not a hot path: the existing landmarks, `sidebar: 2
  albums moved` in 1 to 11 ms.
  Review (astra, one round): 1 finding, declined (two drops made while a long write is
  still queued give both folders the same name; Undo takes it back).
- 2026-12-10: Shift with the keys that move extends the selection in the grid (#142,
  `layout.rs`, `timeline_view.rs`, `shortcuts.rs`). Shift+Left/Right/Up/Down, Shift+Page
  Up/Down and Shift+Home/End step from the picture last clicked (or last reached) and
  select from the anchor to where the step lands: a Shift+click there, by the same
  `Selection::select_to`, so stepping back towards the anchor shrinks the range and past
  it grows the other way. The step is pure (`Layout::step_from`): left and right follow
  the order across rows and months; up, down and a page take the nearest tile of the row
  reached (a mosaic's rows are uneven, so up after down may land beside where it started),
  a page as far as the view is high and at least a row. The view scrolls no further than
  it takes to show the tile reached. Plain arrows still scroll. With no picture clicked
  since the view's items were read, the keys do nothing. Eight rows in the shortcuts
  table. New landmark `selection: extended by the keyboard`: on `--demo` (50,000 items),
  Shift+End from the first picture takes 3.9 to 4.4 ms, the header's update included
  (three runs), Shift+Home back 2.2 to 2.5 ms, a single step 0.7 to 1.9 ms (release,
  Xvfb, AC, `balanced`, load average 2 to 3: not idle).
  Review (astra, one round): 1 finding, fixed (a click on a month's header moved the
  anchor but not where the keys step from, so Shift+Right selected from that month to the
  picture clicked before; the keys now go on from the month's last picture).
- 2026-12-10: two fingers turning on the viewer's picture turn it by quarter turns (#143,
  `picture_view.rs`, `viewer.rs`). A `gtk::GestureRotate` on the picture, grouped with its
  pinch: at 30° the picture turns a quarter, the way the fingers went, and once more for
  each further 90° (120°; GTK tells the angle within one turn, so two quarter turns are
  the most one gesture makes), never back. The turn is the header's button, clicked, as
  Ctrl+R and Alt+scroll do: one step to undo each, and nothing in the crop or the red-eye
  mode. Two fingers do one thing, whichever they did first (`Pinch`, pure and tested): the
  picture zooms with them from the start, as before; turned 30° before they spread or
  close by a quarter, they stop zooming and the zoom made on the way is taken back; spread
  first, they never turn. The rotate buttons' tooltip says it. New landmark `viewer: N
  quarter turns by two fingers`; no timing, the turn itself has its own. Not tried on a
  touchpad or a touch screen: the tests emit the gesture's signals. The direction (GTK's
  angle growing clockwise) and the two thresholds are to be felt on hardware.
  Review (astra, one round): 1 finding, declined (in a slideshow, a gesture held across a
  change of slide and turned past 120° turns the next photo too).
- 2026-12-10: "Shrink…" asks in the same frosted card as "Export…", no longer in a dialog
  of its own (#148, new `window_card.rs`; `export_dialog.rs`, `main_window/heavy.rs`). The
  window has one card (`WindowCard`: the scrim, the card, what closes it, the focus kept
  out of the rest of the window), which both fill in turn, with its parts: the bar that
  says a size and a smaller one in it (`SizeBar`) and the Cancel and action buttons. One
  check gates the window's shortcuts while it shows, whichever filled it. The Shrink card:
  the bar ("Now 213.1 MB", and in its accent part the size expected), a border-only badge
  for the rescaling Settings give (`rescaling_text`: "4,096 px" or "1080p" as Settings name
  them when one item at least is larger, "no rescaling" when all keep their size, the
  items' pixel sizes read by Export's query), the line that says the originals go to the
  Trash (and, for videos, that the sound is kept), Cancel and "Shrink 12 Videos". The size
  expected is the sum of the guesses that made the items heavy (`HeavyItem::saving`), no
  new estimate. Cancel has the focus, as in the dialog it replaces: Enter does not replace
  files. What shrinks, replaces and trashes is untouched.
  Wording, for Export too (maintainer, same day): the accent part of the bar says the new
  size alone ("52.2 MB"), without "Copies about"; that it is an estimate is in the bar's
  tooltip and its accessible name ("The copies will take about …, an estimate; the
  originals take …"; for Shrink, "… each file's real size is known only once it is made").
  Found on the way: GTK keeps a hidden widget's measured size when its children change, so
  the card opened for Export after Shrink kept Shrink's height and scrolled; the card now
  asks for a new size each time it is filled (test
  `the_card_takes_the_size_of_what_it_shows_each_time`).
  New landmark `heavy <kind>: card opened for N items`: 4.5 ms for 6 photos, 10 to 31 ms
  for 1 video as the session's first card, two queries included (release, Xvfb, synthetic
  library of 7 items, AC, `balanced`, load average 2 to 6: not idle). Export's panel
  opens as before (0.7 to 1.5 ms there).
  Review (astra, one round): 3 findings, none fixed. Declined: a selection changed in the
  few milliseconds between "Shrink…" and the card leaves the card on the items first asked
  (it says their count and size, and shrinks those; Export's panel waits the same way);
  files dropped on the window open the import page under the card, as under Export's. Filed
  as #151: the card has no accessible role or name, for Export as for Shrink.
- 2026-12-10: files dragged from another application and held among the sidebar's albums
  and tags, but over none of their rows, are refused (#131, #147; `sidebar.rs`
  `among_albums_and_tags`, the window's drop target in `main_window.rs`). From the "Albums"
  heading down, a heading, a folder's row, a smart album, "New album", the 2 px between two
  rows and the room under the last tag show the "no drop" pointer and take nothing: before,
  the window took the drop there and imported the files without the album or the tag just
  missed, which only the import page's title told. The rows of albums and tags take them
  as before; the pictures and the library's rows still offer a plain import.
  #131 itself (a picture dropped on a tag under a folder, imported without the tag, twice
  in the maintainer's hands) was not reproduced, again. Read: the whole path from the row's
  target to `add_tag_to_ids`; a row's target is made on every path that makes a row, and
  an import page read again keeps or replaces its `Then` as meant. Tried with real drags
  from Nautilus 51 under a headless Wayland shell, on a scratch library with faces scanned
  and the face models loaded: a tag under a folder made by a real drag of its row (the
  folder's name still edited, then named), a tag at the top, the sidebar scrolled, the
  pointer coming down the whole sidebar, the rows made again every 250 ms during the drag,
  a photo with faces (the scanner running after the import), Nautilus on another session
  bus. Each time the row took the drop and the item got its tag. What the code could lose
  in silence now says so: an import whose album or tag is gone, or that added nothing,
  ends its report with it ("The tag is gone: nothing was tagged with it."), and a drop on
  a row whose album or tag is gone imports nothing. Seen on the way, not Glister's: when
  the file manager and Glister run on two session buses that each have a document portal,
  GTK reads the drop through the portal, fails ("Failed to receive drop data" on stderr)
  and drops nothing at all.
  Tests: `files_held_among_the_albums_and_tags_on_no_row_are_refused`,
  `files_dropped_on_a_tag_or_an_album_in_a_folder_just_made_go_to_it`,
  `an_import_for_a_tag_deleted_meanwhile_says_nothing_was_tagged`, and the store test
  `sidebar_drop_window` with a tag and an album in folders. No landmark: no new path.
  Review (gpt-6.2-sol, one round over the four changes of the day): one finding, fixed:
  with the sidebar scrolled, files held over the header above it were refused too.
- 2026-12-10: the first person named gets a card laid out on the People page (#150;
  `people_pages.rs` `OverviewPage::show`). The overview hid the box of the people's cards
  while it was empty and filled it before showing it again. GTK forgets a box's size when
  its children change only while it shows: when the page had been laid out before its
  first read came (a read slower than a frame), the box had been measured empty, and the
  first card put in it hidden got no height and no width, its count drawn over the first
  unnamed face. The headings and boxes are now shown or hidden before the cards go in.
  Reproduced only with a slow first read: `the_first_person_named_gets_a_card_laid_out`
  (the fake source's overview takes 150 ms) fails before the fix, with GTK's warning of a
  button allocated -6 px high. In the application, on a scratch library of the NASA face
  photos under a headless Wayland shell, naming the first group showed the card well
  before and after (the read took under 3 ms there). No landmark: no new path.
  Review (gpt-6.2-sol, the same round): nothing found.
- 2026-12-10: the status pill's button centres its label, and its tick stands in the
  pill's corner (#139 again; `style.css`, `notifications.rs`). The rule that gave the
  pill's text its margins (`.notification-face label`) also matched the label inside a
  button: every button of the pill (Show Imported, Undo, Cancel) had 13 px more after its
  label than before it. The margins now belong to the text alone (`.notification-text`).
  The tick's circle was 18 px from the pill's start, the text's inset, and 7 px from its
  top: it is now 7 px from the start, the top and, beside one line, the bottom, and stays
  beside the first line when the text wraps; the text still starts 12 px after it, and
  18 px from the start without a tick. The pill keeps its height. Measured in the widget
  test (16 px lines under Xvfb); with a larger font the tick stays 7 px from the start and
  the top, and gets further from the bottom. Looked at enlarged, light and dark: a result
  alone, with its button, with its button and Close, a note, Undo, a job with Cancel.
  Test: `the_tick_follows_the_pills_end_and_a_button_centres_its_label`.
  Review (gpt-6.2-sol, the same round): nothing found.
- 2026-12-10: the size bar's new size stays readable when its part is narrow
  (`window_card.rs` `SizeTexts`). The expected size was always written at the bar's start:
  over a part narrower than it, it ran past the part's end ("26.8 MB" of 213.1 MB in
  "Shrink…"). It is now written in the part when the part holds it with its 10 px insets,
  else just after the part, in the same text colour. The bar asks for the width that
  leaves it room there before the size at the bar's end, so neither is ever cut: the
  narrowest card grows by the width of the new size and 20 px, which no card of today
  reaches (their buttons and options are wider). Follows the text direction, as the bar's
  fill does. Looked at enlarged, light and dark: a wide part, a narrow one, the narrowest
  bar, a part of a few pixels. Test:
  `the_parts_size_is_in_its_part_or_just_after_a_narrow_one`. No landmark: no new path.
  Review (gpt-6.2-sol, the same round): nothing found.
- 2026-12-10: files dropped on the photos of an album or a tag are imported for it (#131).
  What the maintainer reported from the start was this, not a drop on the sidebar's row:
  the tag open, the files dropped on its photos, imported without the tag. The window's
  drop, and a paste, now ask for the album or the tag of the page shown
  (`then_add_here`), exactly as a drop on its row does: the import page says "For the tag
  …", and the report says what was tagged. Any other page imports plainly, as before.
  Test: `sidebar_drop_window.rs`, a sixth photo dropped on the window with a tag shown.
  Landmark "window: files dropped".
  Review (gpt-6.2-sol, one round), four findings, all fixed: a paste read the page after
  the clipboard answered, not when asked; a smart album was offered though it takes
  nothing by hand; the tag's suggestions page counted as the tag; a drop over the sidebar
  outside the albums and tags (the Photos row) took the tag shown.
- 2026-12-10: a picture's facts show where it was taken on a small map of the world
  (#133; `docs/places.md`, "The world's outline"). Under the place's name and
  coordinates, in the hover card and the viewer's inspector: the land faint in the text's
  colour on a fainter ground the shape of the world, and a dot in the accent colour with
  a rim; hidden without a position. The outline is Natural Earth's 1:110m land (public
  domain), 20,318 bytes committed as `crates/places/data/land-110m.bin` and built into
  the executable; `cargo xtask fetch-outline` makes it again from the pinned,
  checksummed file. For the larger map of #145 the parts stand apart from the card:
  `glister_places::outline` (the rings, the Equal Earth projection; no toolkit) and
  `world_map.rs` (the path in map units, the widget). `ItemDetails` now carries the
  position as numbers (`position`), which the facts format, instead of its text.
  Measured under Xvfb, `--demo`, power-saver on AC, load average 3.7–4.6 from other
  jobs, parent commit against this one, three runs of seven cards each: the first card
  shown 384–511 ms after the pointer came to rest before and 382–384 ms after, the
  others 355–360 ms before and 355–358 ms after (the delay is 350 ms). New landmark:
  `world map: outline laid out`, once, by the first map drawn: 0.41–0.60 ms. Looked at
  enlarged, light and dark, at 1× and 2×, on the demo library and the approved pictures.
  Tests: `the_card_and_the_inspector_name_the_place_when_there_is_one` (the map and its
  dot), the outline's format, land and sea at known positions, the projection.
  Review (gpt-6.2-sol, one round): two findings, both declined: in a window about 300 px
  high, the inspector's last rows and a hover card that fits neither above nor below its
  thumbnail run past the edge, as any taller card would.
- 2026-12-10: the Shrink settings say less (maintainer's request). Photos and Videos: the
  warning is "The originals go to the Trash." and nothing more; the introductions and the
  lines under the format, the quality and the resolution are cut to one short sentence
  each. Texts only.
- 2026-12-10: the hover card and the viewer's inspector show the same facts (maintainer's
  report). The card left the tags out to stay short: `ItemFacts` no longer takes that
  switch, and both show the tags. Review (gpt-6.2-sol, one round, both changes): many
  tags widened the card, fixed (they wrap at 40 characters); a card left open through an
  undo keeps the removed tag until hovered again, declined (as for any fact, and rare).
- 2026-12-10: two view options show each picture's tags and its place over its
  thumbnail (#134). Two toggles in the header's view controls, after
  Square/Whole/Mosaic, off by default and remembered (migration 8: `grid_tags`,
  `grid_places` in `preferences`); they apply to every grid (Photos, an album, a tag, a
  person's photos). The labels are small dark pills at the bottom left of the picture,
  the place (its town, as the card's first line says it) above the tags, each cut with
  an ellipsis; the heart and a video's duration keep their room. Thumbnails under 80 px
  wide show none (`tile::LABELS_MIN_WIDTH`): only the smallest size, where a pill would
  hold three letters. `AGENTS.md` says the grid is bare by default and names the two
  options.
  No query per tile: once the rows are placed, the view asks for the labels of the tiles
  in view that have none, in one read (`LibraryStore::item_labels`, one statement over
  the ids), one read at a time; it keeps the labels of the tiles in view only. A tag
  given or removed, and a place named, read them again while the tiles keep what they
  show. With both options off nothing is read and no widget is made.
  Measured: release, `--demo` (50,000 items), headless GNOME Shell on the GPU at
  1920×1200 and 100 Hz, Mosaic, maximised, scrolled at about 1,250 px/s, 15 s a
  session, sessions interleaved; power-saver on battery, load average 2–6 from other
  jobs, so against the parent only. Median fps of each session: parent 88.0, 86.0, 90.0,
  90.7, 85.4, 86.8; options off 85.2, 87.4, 85.7; tags 88.8, 87.9, 87.9; places 85.8,
  86.0, 87.1; both 85.6, 83.5, 89.2, 84.8, 83.8, 86.9. The median worst frame of a second
  is 23–24 ms in all of them. Off is within the noise of the parent; both options on cost
  about 0.4 ms of layout and 0.5 ms of painting a frame (parent 0.49 and 1.8 ms, both
  0.88 and 2.4 ms), two to three frames a second in this throttled state. To measure
  again on AC in `balanced`. New landmark `labels: N items read`: about one read for
  each new row while scrolling, 6 items and 2.0–2.6 ms at the median in the demo
  (p95 4.8 ms), off the UI thread. `item_labels` on the real store, 600 items among
  50,000 (`tests/scale.rs`, release): 0.43 ms.
  The header is 80 px wider: with a selection the window's minimum width goes from about
  1,050 to 1,130 px; two header tests were given the wider window.
  Looked at with the approved pictures, light and dark, the three styles, 72 to 236 px.
  Tests: `widget_tests/labels.rs` (one read for the screenful, the options as last
  chosen, a new tag, the smallest size), the store's query, the preference, the upgrade
  from version 7.
  Review (gpt-6.2-astra, high, one round, for the migration): four findings, all
  declined: a place named in the background after the labels were read shows once the
  tile is bound again (#153); the wider header, a cost stated above; a toggle clicked
  before the library has answered at start-up is put back to the stored choice; in
  Whole, a selected panorama under 40 px high has its tags over the selection mark.
- 2026-12-10: the research for browsing by place is in (#135; `docs/research/places.md`,
  mockups in `docs/research/places-mockups.html`). Nothing is built. Three concepts: A,
  the place of a photo as links plus "Photos nearby"; B, a Places page listing countries,
  regions and towns; C, an outline map as the browser. Recommended: A, then B, then C as
  the Map side of B's page once #145's offline map exists and has passed the maintainer's
  gate, drawn by that same widget (section 7 reconciles the research with #133 and
  #145). The maintainer read the mockups and finds the direction sensible; the eight
  questions at the end of the research stay open on the issue.
- 2026-12-10: the tags and places over the pictures are asked for in the main menu, and
  are plain text (#134, maintainer's correction the same day). The two toggles left the
  header, which is as narrow as before (the test windows are back at 1,100 px): the main
  menu opens with "Show Geolocation" and "Show Tags", each with its check mark (window
  actions `show-places` and `show-tags`), remembered as before. Over a picture the place
  and the tags are white: each its icon (the marker, the tag) before bold text, with a
  shadow and no ground, as the heart and a video's duration are, stacked from the bottom
  right corner, the lower one ending beside the heart. Looked at on a scratch copy of the
  preview library, light. Review (gpt-6.2-sol, one round): two tests still looked for the
  toggles or read the menu without its sections, fixed. Seen on the way:
  `the_viewer_sets_the_date_and_time_of_its_picture` fails on the laptop in power-saver
  (the viewer's header hides after its second before the test reads its title), on the
  parent commit too; it passes in the gate.
- 2026-12-10: the map among a picture's facts can show the land around the place rather
  than the whole world (#154, maintainer's request; `docs/places.md`, "A closer view").
  Settings → Browsing → Places, "Map of a picture's place": "The whole world" (the
  default), "3,000 km across", "2,000 km across" or "1,000 km across", kept in the library
  (migration 9: `place_map_width_km` in `preferences`); the hover cards and the viewer's
  inspector follow at once. The maintainer spoke of a radius of 500 to 1,500 km: the
  choices are those, named by the width shown, because the map is half as high as wide
  and "within 1,500 km" would be false to the north and south. A closer view has the
  place in its middle, in a rounded rectangle, with longitudes and latitudes straight
  and true to scale at the place (Equal Earth slants a small part of the world).
  The 1:110m outline is too coarse for it, so Natural Earth's 1:50m land is built in
  too: 239,834 bytes (`crates/places/data/land-50m.bin`), made by `cargo xtask
  fetch-outline` from the pinned, checksummed file, which now reads its one
  MultiPolygon. Land only; borders, rivers and towns are #145's.
  Edges: past 180° the land goes on (Fiji shows Vanua Levu and Vanuatu); past a pole
  there is only ground (the South Pole is land above, ground below); nearer a pole than
  80° the land is drawn as wide as at 80°. A place far inland in the closest view is a
  dot on plain land (Prague at 1,000 km), until #145 draws borders.
  Measured under Xvfb, `--demo`, power-saver on AC, load average 3.8–8.8 from other
  jobs, parent commit against this one, six runs of seven cards each, interleaved: the
  first card shown 491–611 ms after the pointer came to rest before and 482–528 ms
  after, the others 355–360 ms before and 355–361 ms after (the delay is 350 ms); with a
  closer view, 374–523 ms and 355–363 ms. New landmark `world map: N points around the
  place laid out`: once for each place shown, in the card's first frame, 0.41–0.75 ms
  (1.13 once) for 45 to 1,647 points of the outline's 59,247, nearly all of it reading
  the outline through; filling them takes 0.1–0.9 ms at 2×, against 1.3 ms for the
  world's (cairo, same conditions). Looked at enlarged, light and dark, at each choice,
  in Brittany, Prague, Tokyo, Fiji, the North Cape, Svalbard and both poles.
  Tests: `a_closer_map_has_the_place_in_its_middle_in_the_card_and_the_inspector`,
  `the_map_of_a_place_is_a_setting_the_whole_world_by_default`, the land around Paris,
  across 180° and at the poles (`world_map.rs`), the detailed outline, the preference,
  the upgrade from version 8.
  Review (gpt-6.2-astra, high, one round, for the migration): one finding, declined: two
  choices made in a row while the library is busy, the first failing to be stored and
  the second stored, leave the list and the maps on the choice before both until the
  next start; the processors' slider has the same limit, and it takes a failed write.

- 2026-12-10: Auto crops a scanned print to its picture, without border, and levels it
  (#121, `crates/edits/src/framing.rs`, `crop_mode.rs`, `shortcuts.rs`). The print's rule of
  #116 asked too much of a scan (a bed even to 10 levels all around, a print clear of the
  scan's sides and filling its box to 97 %) and stopped at the paper, border included. The
  new one (`sheet`) reads the ground from the rim of a region (60 % of it must agree, so a
  lid's shadow along one side passes), takes as ground what is as close to it as the rim
  itself is (an even bed is then told from a pale sky), drops marks thinner than 5 px
  (the sheet's shadow, dust, scratches), and keeps the largest thing the ground does not
  reach. Its angle is the one at which its rows and columns are fullest (from its runs of
  pixels, a degree apart then by tenths); its sides are its outermost rows and columns at
  least half full; it must fill that rectangle to 85 % with 3 % past it at most. A side
  past the scan is moved in (two at most: three is the land under a white sky), and the
  rectangle is taken 1.5 px inside its sides, of the 640 read: no bed shows. The same rule
  then runs once more within the paper, whose plain border is left out the same way; when
  the picture cannot be told from the border (a white sky against a white border), the
  crop stays the paper's. A photo that is no scan keeps #116's rule: an angle alone, and
  the mode's largest box inside the turned photo.
  Shift+Ctrl+C runs Auto (`Command::AutoCrop`): in the crop mode it is the button; from
  the viewer, or the grid with one photo selected, it opens the mode on the proposal, for
  Enter to store as one step to undo, or Esc to drop. The pair follows the table's
  (Ctrl+E edits, Shift+Ctrl+E exports); the Auto button's tooltip tells the key.
  Measured on 180 synthetic scans (20 of the approved demo pictures laid on nine beds,
  turned -7° to 5.5°, as a scanner's JPEG, read at 640 px) and on the 59 pictures
  themselves: the rule of #116 found 135 prints and left a border on 47 of them (every
  print with a border on a dark bed); the new one finds 175, levels them within 0.2°
  (0.6° for one), leaves a border on 6 (the picture as pale as its border along a side)
  and cuts into 2 pictures whose own edge is a white band. No picture of the 59 is taken
  for a print, before or after. The detection alone takes 16 ms on a scan (median; 30 ms
  at most) against 7 ms before; the landmark `crop auto`, which also scales the stored
  pixels, reads 82 to 85 ms on a 12 MP scan and 195 ms on a 50 MP one (release, on AC,
  `power-saver`, load average 5 with other jobs running: not budget numbers). Seen in the
  release build under Xvfb with the real key (xdotool) on five scratch pictures: three
  scans on light and dark beds, cropped to their pictures and levelled, one whose picture
  is half as white as its border, cropped to its paper, and a tilted photo, levelled.
  Not measured: the scene's rule, which this change leaves as it was, proposed an angle
  for 12 of the 59 demo pictures turned 4°, and 5 of those angles are more than 2° from it.
  Review (gpt-6.2-astra, high, one round): fixed, a light part of a dark picture (a
  window in a wall) was taken for the picture on a print with a thin border or none: the
  picture must now cover 60 % of its paper. Declined: of two prints, the smaller one
  lying against the scan's side is ignored and the other cropped (as a lid's shadow is,
  and the proposal is shown before anything is stored); Enter before the photo has
  opened closes the mode, as it did, and the Auto asked for goes with it.
- 2026-12-10: Shift+Ctrl+C stores what Auto proposes at once (#121, the maintainer's
  answer the same day: a crop is undone as any edit is, so nothing needs confirming). From
  the grid with one photo selected, or the viewer: the crop mode opens, Auto runs, its
  proposal is stored as one undo step and the mode closes on the cropped photo
  (`CropMode::auto_and_apply`); when Auto finds nothing the pill says so and the mode
  closes. In the mode the key stays its Auto button, stored by Apply or Enter. Review
  (gpt-6.2-astra, one round): when Auto found nothing the mode's opening box was stored
  on a photo straightened but not cropped, fixed (nothing is stored then).

## Next (M0)
1. Scrolling misses 90 fps when maximised and at scale 2 (idle figures above, on battery), and
   has single 35–64 ms frames at every size: re-measure on AC, then profile the frame drops.
2. Face scan decode (#50): measured, not adopted (`docs/research/faces.md` §3.4). A scaled decode
   is 1.5–2.7× faster on photos without faces but moves YuNet's landmarks, so embeddings drift
   (minimum cosine 0.922). Options there wait on the maintainer.
- 2026-12-04: People corrections in a row (#56, branch `people-confirm`), no migration. After a
  correction, the change thread ran the recompute itself, under the write lock: the next Confirm
  waited for it (n², 5-6 s at 26,642 synthetic faces, more under load), and each read of People
  rebuilt the hidden overview (2,000 group cards) and re-spliced the whole face grid on the main
  loop. Now `recompute_faces` computes from a snapshot and takes the write lock only to write,
  if the faces are unchanged; otherwise it writes nothing, and the change that came in between
  is followed by a recompute of its own. The app runs it on its own thread, requests coalesced;
  scanner batches store their scans, then recompute the same way. The overview is rebuilt only
  when shown, and a face grid replaces only the faces that changed. Measured (release, on AC,
  power-saver, load average 5.6-9.8): Confirm stored after 113-126 ms each, one second apart,
  instead of 134 ms then 4.8-4.9 s each (`correction_latency_at_scale`); longest main-loop stall
  after each Confirm at 3,000 faces and 2,000 groups 6-7 ms instead of 247-262 ms, and 65 ms
  instead of 368 ms once the recomputes land (`main_loop_while_confirming_at_scale`, Xvfb).
  Open: a correction still loads the whole face set (about 0.1 s at 27k faces); while the user
  keeps correcting faster than a recompute, recomputes are dropped and the machine's guesses
  update only once they pause.
- 2026-12-04: header review (#64, branch `header`). Photos: no Open in the header (double click,
  menu), "Change date…", one "Add" dropdown (To album…, Tag…, Ctrl+T unchanged), "Faces in this
  photo" as the viewer's `auth-face-symbolic` icon. Faces: Confirm and Use as main face in the
  accent; Not them / Not a face / Ignore and Rename / Merge / Hide as linked groups, a separator
  before the person's actions. `HeaderActions` folds a linked group whole, never split. The
  thumbnail slider stays on faces (style switch hidden) and sizes face circles 64-200 px (96 at
  the default), on a person's and a group's faces. A person's page opens on the view last chosen,
  stored in schema v22 (`preferences.person_page_faces`). Search is a button (Ctrl+F) that opens
  the field beside it, or in a popover without room, and closes on Esc in the empty field or on
  the button again; a query keeps it open. The slider has 100 px of track. In Xvfb's fonts, at
  1440 px every action on one photo shows; on faces "Use as main face" folds below 1488 px.

- 2026-12-03 (branch scroll-perf): scrolling re-measured on AC (balanced, idle, load average
  1.3–2.1 before each run, same harness, 2 runs each), median fps: default window 96–99 in every
  style; maximised Mosaic 92–95, Square 80–83, Whole 91–93; scale 2 (120 Hz) Mosaic 105–108,
  Square 92–93, Whole 100–104. Missed frames follow the main thread's render time (4–8 ms instead
  of 1.5 ms) in the frames that first draw a row of thumbnails: GTK widened each 3-byte texture
  on the CPU there, and drew every scaled-texture node through an offscreen at scale 2 and in
  the header's mirrored backdrop. The pool's workers now pad thumbnails to 4-byte pixels, drawn
  as plain texture nodes (#53). Interleaved A/B, same conditions: maximised Square 81 → 94–96, scale 2 Square 91 →
  104–111. Without the blur or its mirrors nothing measurable changed after that. The 30–55 ms
  single frames come from the headless GNOME Shell: a trivial GTK client shows them at the same
  moments. Cold cache, default window, 3 interleaved runs each (load 1.84-1.98 before, 4.8-7.6
  after from rendering): median 63-76 (median 65) before, 66-77 (median 75) after; worst window
  50-53 before, 49-52 after. Not re-measured after the change: the full matrix.
- 2026-12-10: `v0.1.0-alpha.12` released (#154, #121, #134, #133): the closer map, Auto
  crop for scanned prints, the tags and places over the pictures.
- 2026-12-10: three fixes from the maintainer's first evening on alpha.12, released as
  `v0.1.0-alpha.13`.
  - Heavy pictures: a lossy result under the SSIMULACRA 2 gate is no longer refused but
    made again at a finer setting (`JPEG_XL_DISTANCES` 0.5, 0.35, 0.25; `JPEG_QUALITIES`
    90, 94, 97), and refused only if none passes or the result saves under 10 %. The
    case: a grainy scan under the long edge, so not resampled, scored 84.5 to 88 on every
    tile at distance 0.5 (gate 85): grain, not damage. It now shrinks to a fifth of its
    size at score 88.7 (JPEG: a quarter, 83.6). The pixels are decoded again for each
    setting, so the gate's memory is what it was.
  - A file made of the item's own (a picture shrunk, a video re-encoded) is the same
    picture (`NewPicture::Same`): the item keeps its face scan, signature and themes,
    so its faces are not looked for again, and its edits, which went to the Trash with
    the old file, stay with it, restated in the new file's pixels when it is downscaled
    (`Edits::resampled`). The old file keeps its edits for the day it is put back. A
    new file whose stored pixels are not the old ones resampled (a scan stored turned,
    which JPEG XL gives upright) refuses the replacement when the photo has edits: it
    is kept, and said. "Replace with…" and a video trimmed or turned stay another
    picture. Putting the original back still has its faces looked for again.
  - The pill's action (Cancel, Undo) is glass tinted with the accent, under the theme's
    text, instead of an opaque accent button.
  Review (gpt-6.2-astra high, one round, 8 findings): 3 fixed (a cancel during the
    lossless comparison was no longer seen; the lossless gate held the pixels a third
    time; a crop edge at the largest number overflowed), 1 filed (#155: a scan stored
    turned, also rotated in Glister, shrunk to JPEG XL), 4 declined (a two-pixel crop
    and a 100:1 panorama rounded away, a failed face scan kept as failed, colour-only
    edits refused with the others on a scan stored turned).

- 2026-12-11: shrinking heavy pictures, after the maintainer's first bulk run (three complaints:
  turned pictures refused, no quality to choose, 5 to 10 s a picture in JPEG XL).
  - The perceptual gate is gone (maintainer's decision: "not the right tool for bulk shrink"), and
    with it the finer-setting retry of alpha.13 and the `ssimulacra2` dependency. It was 5.5 s of
    the 6.7 s a picture took (one thread, 1,024-px tiles); `cjxl` was 0.8 s. A lossy result is now
    checked to decode, as shown, at the size it was made (a decoder accepts a JPEG cut short: not a
    proof it is whole); the saving, metadata and lossless bit-exact gates are unchanged.
    `docs/plan.html` says so.
  - Quality is the user's: schema v10 adds `preferences.photo_quality` (70-99, default 90),
    Settings → Rescaling → Photos has a Quality slider under the long edge (stored once it rests,
    insensitive in lossless). JPEG takes it as it is; JPEG XL takes it through `cjxl -q` (libjxl's
    JPEG-like scale: 90 is distance 1.0, where alpha.13 used 0.5, about 95). The saving guessed in
    the Shrink card does not follow the quality.
  - A picture stored turned is no longer refused when it has edits (#155 fixed with it). JPEG XL
    holds upright what a JPEG or TIFF holds as its EXIF orientation turns it: the replacement reads
    both files' own orientations, and the same picture made again takes that turn into its edits
    (`Edits::turned`: red eyes, crop box, a straightening's sign in a mirror) and out of a
    rotation made in Glister (`Orientation::then`, `inverse`), then the downscale as before. Tests:
    the eight turns pixel for pixel on crop and red-eye, the composition against the EXIF
    matrices, and a TIFF stored a quarter turn, cropped and rotated, shrunk to JPEG XL end to end.
    A straightened crop turned is exact to the canvas's rounding (a pixel). The rotation rule
    holds for every replacement and for putting a file back (`keep_rotation`): a rotated photo
    keeps the user's turn on top of what its file says, so "Replace with…" a file that states
    another orientation than the old one now follows the new file's upright, where it kept the
    number before. A file that cannot be read counts as upright.
  - Measured (laptop, AC, `power-saver`, not idle: builds had just run; synthetic 3,000 × 2,200
    grainy 8-bit TIFF of 20 MB in `/dev/shm`, 8 threads, release): JPEG XL 6.7 s → 1.4 s, JPEG
    12.3 s (two settings tried) → 0.4 s, lossless 2.0 s unchanged.
  Review (gpt-6.2-astra high, one round, run on the workstation, 4 findings): 1 fixed (the turn
    was read from videos too, two GStreamer discoveries under the files lock for an undo), 3
    declined (a TIFF over 512 MiB, whose EXIF is not read, refused with edits; a shrink made
    under alpha.13 of a photo both stored turned and rotated, put back after the upgrade;
    "Replace with…" a file whose orientation tag was stripped without turning its pixels).
- 2026-12-11: `v0.1.0-alpha.14` released with the above. Releases are now published as the
  latest, not as pre-releases, so the repository's Releases card offers them (GitHub never
  shows a pre-release there). #156 fixed: the test reads the viewer's title whether or not
  the header has hidden itself.
- 2026-12-11: reading a phone no longer shows a partial count. The maintainer saw "Reading:
  9 photos and video found" stay for a long time: the listing reported its count once per
  folder, and a phone sends the list of its large camera folder slowly, in one go. Nothing
  knows the total before the listing ends, so while listing the import page shows a spinner,
  "Listing the photos and videos on NAME…" and "This can take a few minutes." (a folder:
  "Reading the folder…"), and the pill the same with a spinner. Comparing keeps its "N of
  TOTAL" and fill. The pill shows a spinner for any job until its first progress, in place
  of an empty fill. "Look for New Files" in Settings keeps its "N so far": a local folder,
  and it says "so far".

- 2026-12-12: shrinking a JPEG to JPEG XL no longer refuses APP segments JPEG XL cannot hold
  (extended XMP, IPTC and Photoshop resources, makers' and debug segments, JUMBF): the
  maintainer chose to leave them behind, as what follows the image already is; a JPEG result
  still copies them. A JPEG comment still refuses both formats. "Add to tag" in a tag's
  suggestions hides while nothing is selected, like the other selection buttons (#157).

- 2026-12-12: `v0.1.0-alpha.15` released with the above and the phone listing's spinner.

- 2026-12-13: performance and idle-power pass with gpt-6.3-astra (low) as co-investigator: it
  audited the source (12 findings), and each one worth it was then measured. Setup for every
  number: release, laptop, on AC, `balanced`, load average 2 to 5 from other agents (not idle),
  at `nice 19`; `tools/isolated` with a headless GNOME Shell on the GPU, 1920x1200@120, Glister
  native on Wayland in its default window, driven by pointer and keys through Mutter's
  RemoteDesktop API; a real library of 400 synthetic photos (12 MP JPEGs mostly) and 16 videos
  in `/dev/shm`.
  - Idle. With the window open and nothing touched for 30 s: `--demo` 0 ms of processor and
    under 3 wake-ups; the real library, once its start-up jobs ended, about 2 wake-ups a second
    and under 10 ms, all of them one resting thread of the `blocking` crate (glycin's
    dependency: it wakes every 500 ms). No timer, tick callback or polling thread of Glister
    runs at rest. Left alone.
  - Fixed: a video paused or ended in the viewer kept its thread asking the pipeline for its
    position every 200 ms, and the controls set again with it. The thread now waits for the
    next step once the pipeline is paused on its frame (`run`, `at_rest`). 20 s after a video
    ended: 12.6 wake-ups a second and 72 ms of processor before, 2.3 and 6 ms after.
  - Measured and not changed: decoding the next picture sooner. The viewer decodes the
    neighbours once the picture shown is decoded and copied to the screen's size. Starting
    them with it (astra's first finding) brings Right pressed just after opening from
    162-198 ms to 71-99 ms and the last of eight quick steps from 75-102 ms to 15 ms, but
    opening itself goes from 115-159 ms to 175-179 ms (three sessions each, in turn): two
    glycin decodes at once each take two to three times longer. Starting them once the picture
    is decoded, while its copy is made: opening 130-154 ms before, 146-176 after, and no
    gain on the quick steps beyond the noise (four sessions each). Opening is the budget: both
    are regressions, neither is in. To be measured again on an idle machine before it is
    given up: at `nice 19` beside other agents, two jobs at once cost more than they would.
    (Measured again the same day on an idle machine, below: these numbers did not hold.)
  - Seen on the way: of the 135 ms a 12 MP picture takes to open here, the decode is 52-68 ms
    and the Lanczos3 copy to the screen's size 26-75 ms on one thread. Unhurried steps are
    prefetched: 8-19 ms. One 12 MP picture of the three opened takes 195-223 ms, at the edge
    of the budget (#63 is about 48 MP). The first frame of an open comes after 4-14 ms, and
    after 37-55 ms on some first opens of a session. The first start in a fresh home takes
    1.4 s, 0.8 s of it before the stylesheet (font and shader caches). The synthetic videos
    played through `avdec_h264` in this headless session, not the hardware decoder: not looked
    into.
  - Astra's other findings, not acted on: phone previews already skip the requests of tiles
    scrolled away, so cancelling the one being read saves one file at most, and no phone was
    at hand to measure it; a video tile under a resting pointer plays in a loop for as long
    as the window has the focus (#158, a decision); a paused "Keep my library organised" job
    wakes every 100 ms (ten wake-ups a second, only while the user paused it); opening a
    picture copies the timeline's 50,000 items before the landmark starts (not measured).
    Scrolling was not measured in this pass.
  Review: gpt-6.3-astra low, one round, no finding.

- 2026-12-13: the viewer's prefetch measured again on an idle machine, as the maintainer asked:
  the laptop numbers above were taken beside other agents and did not hold. Ulmus (Ryzen 9
  9950X3D2), a throwaway unprivileged container (Debian sid, 12 cores, destroyed since), load
  average 0.1 to 0.4, nothing else running; headless GNOME Shell 51 on the integrated Radeon
  (the RTX 4090 untouched), 1920x1200@120, the same 400 synthetic photos, the same pointer and
  key sequence; three builds in turn, five sessions each, every session checked for its
  library and its counts. Times end on a frame (8.3 ms).

  | | Before | Neighbours with the picture | Neighbours once it is decoded |
  |---|---|---|---|
  | Open, full resolution (five pictures) | 35-67 ms | the same, a frame later in 4 opens of 25, a frame sooner in 2 | the same in all 25 |
  | Step, unhurried or every 80 ms | prefetched, 4-10 ms | the same | the same |
  | Held key (a step every 40 ms or so): steps 3 to 8 | 31-45 ms each | 9-10 ms, prefetched, two at 17 | 44, 36, 33, 15, 9, 9 |
  | Held key: the picture it ends on | 68-79 ms | 52-54 ms | 55-60 ms |

  In: the neighbours start once the picture shown is decoded, while its copy to the screen's
  size is made (`Viewer::decode`), which costs an open nothing here. Not in: starting them with
  the picture, which makes a held key sharp within a frame but an open sometimes a frame later;
  the laptop, not measured idle, decides that one. Review: gpt-6.3-astra low, one round.

- 2026-12-13: a video with Apple's timed metadata tracks is trimmed (the maintainer could not
  trim an iPhone video: "its Apple metadata tracks cannot be written again"), and re-encoded
  into a file that plays (#112). These tracks (`mebx`: what an iPhone notes along a video, in
  a table of keys ffmpeg does not write again) are left out of what a trim or a re-encode
  writes (`Probe::rewritten`, `Probe::map_streams`); the movie's own metadata (dates, place,
  make and model) is not in them, and is carried and gated as before. The gates compare the
  streams kept, each read where its own file has it, instead of at the same number in both
  files. Heavy videos also re-encodes such a video to AV1 now: MP4 could not hold the tracks.
  Tests on a clip with such a track (a timecode track ffmpeg writes, renamed): a trim copied,
  a trim re-encoded, a re-encode to HEVC and to AV1. On a random sample of QuickTime videos
  from a real library, many of them with these tracks, each trimmed to its middle third
  (`trim_survey`, counts only, originals only read): all trimmed but one, kept (motion JPEG
  with uncompressed sound, no such track: its sound fails the in-step gate, as before).
  Review: gpt-6.3-astra high, one round, no finding (the viewer's prefetch with it).
- 2026-12-13: issue pass before the beta, with gpt-6.3-astra (medium) triaging the 37 open
  issues against the code. Closed as done: #64, #82 (astra said to do it; the shrink rework
  already restates a photo's edits in the new file). Closed as not worth their complexity,
  each with its reason in the issue: #43, #44, #50, #61, #102, #113, #122, #153. Done:
  - #114: Heavy videos keeps a video whose file holds a top-level box a re-encode would not
    write again (a `uuid` box of XMP, for one), as a trim already refused it; one rule for
    both (`movie::lost_box`).
  - #137: an AVCHD video (an MPEG transport stream, where a camcorder with GPS writes the
    place inside the H.264 stream) is not copied as it is by an export without location or
    without metadata: it is refused, saying why. A smaller copy is re-encoded and does not
    carry it.
  - #136: with "Remove location" on, Share (e-mail, Open with…) sends videos as copies
    without their location, made by the export as the photos' are, instead of leaving them
    out. The test library's export now copies videos too, as the real one does.
  - #151: the window's card (Export, Shrink) has the dialog role and is named by its action
    button.
  Review: gpt-6.3-astra medium, one round: one finding taken (the AVCHD refusal advised a
  smaller copy, which an interlaced video cannot have; the message now only says why).
- 2026-12-13: beta. The maintainer has used Glister daily, at home and at the office, since
  its first version: the version is `0.1.0-beta.1`, the README and the website say beta, and
  the labels `alpha` and `alpha-nice` are now `stable` and `stable-nice` (what the stable
  release needs or may include). The website's six captures and its social preview were taken
  again on this version (`website/README.md`, updated with what the capture needs now): the
  header's centred actions, the viewer's blurred surround, the export card inside the window,
  eight groups in People. The demo copies showing a person were left out; 19 of the 24
  public-domain photos were fetched (Wikimedia throttled the rest). People was captured on
  the workstation: the face scan pauses on battery.
- 2026-12-14: `v0.1.0-beta.1` released: its version commit had not been tagged, so GitHub
  still offered alpha.15 among fourteen alphas. The release workflow now deletes every
  release but the one it publishes, keeping their tags: GitHub lists the latest version
  alone. AGENTS.md says a version commit is tagged and the tag pushed with it.
- 2026-12-14: Settings' tabs hold their title in the middle, as much room above it as below
  (#160): 6 px each side, centred, where it had 10 px above and 2 px below.
- 2026-12-14: the test `a_date_change_reaches_the_timeline_at_once` no longer fails now
  and then (#152). Its files were not pictures while their items carried a 2012 date: when
  the indexer's first read of them came before the undo, it kept that date as the user's
  correction (a first read keeps a stored value the file lacks, by design), and an edited
  date is mirrored to a sidecar, which then stayed. The files are now JPEGs stating their
  dates, as the rotation test's are, and the test checks their bytes at the end. No
  product code changed. Left as is: a date undone on a file never read yet, in the moment
  between a batch of sidecars being written and recorded, can leave one sidecar of the same
  date; it takes an unread file and that exact moment, and costs a sidecar, not a picture.
- 2026-12-14: Trim keeps uncompressed sound (PCM) in step with motion JPEG (#159). ffmpeg's
  QuickTime reader cuts PCM into packets counted from each stored chunk, and its writer
  stores the copy's sound in chunks of its own, so a copy's packets need not be the
  original's (a 29.97 fps clip with half-second chunks: 23 × 1024 + 448 samples a chunk
  against 24 × 1024 + 448), and the gate, which compared packets by their hash, refused a
  faithful cut. For PCM it now compares samples: each copied packet must start where the
  original shows the same sample, found by counting bytes, hold the original's bytes from
  there, and where it spans several of the original's packets, these must follow each other
  without a gap. Tested on a synthetic camera clip (MJPEG, `lpcm` at 96 kHz); not on the
  issue's own clip. The Heavy videos re-encode gate compares packets the same way and likely
  refuses such clips too: filed separately.
- 2026-12-14: the sidebar's albums, tags and album folders have a menu (#138), on a
  secondary click or the menu key: "Move to" each folder they can go into, "Move to the
  top", and "Delete…"; an album folder offers "Rename…" and "Ungroup", which puts its albums
  back at the top. The moves are the drags' own, so undo and the status line come with them.
  The menu key opens the menu of the focused row in the sidebar and of the picture in a
  timeline (shortcut scope `Menu`). Album folder rows take the keyboard focus, and Delete
  on one does nothing rather than trash the selected pictures. Reviewed by gpt-6.3-astra
  (low): both findings fixed (Delete on a folder row, `_` read as a mnemonic in names).
- 2026-12-14: pictures whose colours a file states by CICP (AVIF, HEIF, JPEG XL, a PNG's
  `cICP`) are converted to sRGB on every glycin reading path (#118): thumbnails, the viewer,
  exported copies and what edits apply to. glycin converts ICC profiles itself but hands
  CICP frames over as decoded (Display P3, linear light). `moxcms` converts them, as it
  converts the JPEG fast path's profiles; sRGB frames are still read in the decoder's own
  memory, not copied. HDR signals (PQ, HLG) are left as decoded: mapping their peak to
  sRGB's white would darken the picture, and the right mapping is a feature of its own.
  Thumbnails already cached keep their old colours until they are made again.
- 2026-12-14: the Edit card scales a photo once when it opens it, not twice (#149,
  `editor.rs`). Where the time went, on a synthetic 50-megapixel JPEG: the full-size decode
  in glycin about 55 % (and 50 to 200 ms of it copying the frame), the photo with its
  geometry scaled to the screen 25 %, the original scaled again for the compare button
  17 %. A photo with no red-eye, straightening or crop is its original: it is now scaled
  once for both, and its full-size pixels are no longer copied first. Landmark `edit card:
  photo opened after`, 44 openings each, interleaved, release, on battery, `power-saver`,
  load average 4 to 6 (other builds running, not idle): median 1297 ms before, 1051 ms
  after (846 to 1263). The viewer's moves are the same (median 107 and 127 ms, 53 to 210).
  Not measured on AC. The decode is what is left, and nothing small removes it: glycin's
  JPEG loader does not scale while decoding (asked for a reduced frame, it takes longer
  than for the full one), the in-process JPEG decoder does (a screen-size copy in about
  240 ms) but is approved for thumbnails only and a cropped photo would need its full-size
  pixels again, and the viewer's picture has the edits made and is turned. #149 stays open.
- 2026-12-14: People thresholds calibrated (#51) on the aggregate statistics of a family
  library's own corrections (rates only). A face serves as an exemplar from a detector
  score of 0.80 (was 0.85) and a frontality of 0.25 (was 0.4): below 0.80 the share of
  non-faces among reviewed faces rises from 2 % to 11 % and more, while turned faces down
  to 0.25 prove as reliable as frontal ones. Automatic names were wrong about 1 % of the
  time, but 22 % when the best person led the next by under 0.10 (under 0.3 % from 0.20):
  the margin is now 0.10 (was 0.05), which lets a face be named from a similarity of 0.53
  (was 0.55) for an estimated error still about 1 %. Faces group from 0.72 (was 0.74);
  suggestions stay at 0.36. The people are computed again at the next start, with no scan.
- 2026-12-14: "Set place…" ranks towns of one name by population, largest first (#144):
  "Paris, France", then Texas's, then Canada's, the towns the library already uses still
  first. The place index is format v2, one `u32` population per place (2,900,160 bytes,
  280 kB more); the reader refuses v1, so a checkout's `places/places.bin` must be built
  again (`cargo xtask fetch-places`), and a library names its places again once (52 ms
  clearing, about 310 ms naming 47,000 items in the background). Only namesakes are
  ranked: ranked all by population, 250 towns whose whole name begins twenty larger towns'
  names (Bra, Barr, Ham) could not be listed unless already used. Of towns one cannot tell
  apart (one name, region and country), the largest is listed. The first search, which
  sorts, 28–29 ms against 30–31 ms before (battery, power-saver).
  Reviewed by gpt-6.3-astra (low): no findings.
- 2026-12-14: "Show pictures nearby" (#135, the maintainer's simpler design of the same day:
  no Places page, no links in the inspector, no sidebar row). In the menu of one located
  picture that is neither hidden nor in the Trash, it opens a page in the timeline layout of
  the pictures taken near it, the picture among them and hidden ones left out, titled "Near
  <place>" (or "Nearby" when its place has no name); Esc and the back button go back. A
  slider among the header's view controls, before the thumbnails', sets the distance in ten
  steps from 100 m to 100 km, 1 km at first, its value shown beside it; it keeps its choice
  while Glister runs. The store finds the items in one query (`LibraryStore::items_near`): a
  box of latitudes and longitudes in SQL (every longitude when a pole is within reach,
  wrapped across the antimeridian), then the great-circle distance. The timeline now says
  which items are located, read again after a place is set or restored. Measured (release,
  52,000 synthetic items, battery, `power-saver`, load average 4 from the desktop: not budget
  numbers): 4.4 ms for 100 m to 100 km, 11.5 ms when every located item (46,278) is within
  the distance. In the 50,000-item demo (release, Xvfb's software rendering, same power
  state), the page holds its pictures 4.8 to 7.1 ms after the menu entry or the slider
  (landmark `nearby: … shown`); its first paint, 73 to 212 ms, is Xvfb's painting, as the
  collection switch's own landmark in the same runs (167 and 220 ms). Not measured: the page
  on the maintainer's library or on a real session.
  Reviewed by gpt-6.3-astra (low): one finding declined (a failed query leaves the
  previous distance's pictures shown, its error told).
- 2026-12-14: mockups of a map for "Set place…" (#145),
  `docs/research/place-map-mockups.html`: the dialog with the map, what it shows from a
  country down to a town, the marker, measured data sizes, open questions with a
  recommendation each, and what building it costs; light and dark, drawn from Natural
  Earth 1:10m. For the maintainer's decision; nothing built.

- 2026-12-14: `v0.1.0-beta.2` released with the above: "Show pictures nearby", the
  sidebar's row menus, towns ranked by population, CICP colours in sRGB, calibrated People
  thresholds and Trim's PCM gate.
- 2026-12-14: the status pill shows how far a job is in a bar between its text and its
  button, 200 px long, the nested style of #124's comparison (`docs/mockups/status-pill.webp`)
  that the maintainer prefers, in place of the accent filling the whole pill. The pill is now
  the stack of its two faces, without the overlay the fill needed. The text's margin after a
  tick or a spinner is now a class the face sets: the sibling selector it replaces kept the
  tick's margin once the tick hid behind the hidden spinner, which the overlay had hidden.
  Reviewed by gpt-6.3-astra (low): no findings.
- 2026-12-14: "Set place…" is a map (#145, the mockups' layout and every recommendation of
  their section 5): the map fills the dialog, the town search floats over it on a frosted
  panel, a chosen town drops the marker and brings the map there, and a click or a drag
  puts the marker anywhere; the items get its exact position, named after the nearest
  town, which a frosted line under the map gives live with the coordinates. Keyboard as
  recommended (Tab: field, list, marker, buttons; arrows 10 px, Shift 1 px, `+` `-`).
  Opens on the item's place, else the selection's, else the last one set this session,
  else the world. The map is Glister's own: `cargo xtask fetch-map` packs 13 pinned
  Natural Earth files into `places/map.bin` (10.1 MB, Mercator, three levels of detail,
  installed as `/usr/share/glister/map.bin`), read beside the place index off the UI
  thread. Towns and the names of countries, regions and lakes get their zoom once, at load
  (290 ms on the places thread), all together so that none covers another: no new index
  version. The outlines are drawn into tiles on three threads, the names and dots once
  into pictures (`docs/places.md`). Measured with the ignored test
  `panning_the_map_frame_times` (release, real data, headless GNOME Shell at 120 Hz on
  the GPU; power-saver on AC, load average 1.7–2.6 from the desktop: not budget numbers):
  opening paints in 24–31 ms, once 45 (127–178 ms with an empty shader cache, 28 ms with
  Mesa's cache warm), its tiles 37–55 ms after; panning 107–120 fps at 120 m a pixel,
  93–120 at 538 m, 94–120 at 2.2 km, 105–120 at 9 km, 116–120 on the world (83 fps at
  worst at 2.2 km under a load average of 4 to 5). The first version drew the outlines as
  paths each frame: 700 ms to open, 5–50 fps. Reviewed by gpt-6.3-astra low: 1 fix (a
  name typed after the marker was put by hand left that spot to Enter while the search
  ran), 1 declined (a click on the map within a search's few milliseconds).
- 2026-12-15: `v0.1.0-beta.3` released with the above: "Set place…" as a map with a
  marker placed exactly, from Natural Earth data installed with the package, and the status
  pill's progress bar beside its text.
- 2026-12-15: zooming the map of "Set place…" is fluid. The tiles are drawn at each half
  zoom and shrunk by the GPU in between (by √2 at most), so a zoom under way asks for new
  tiles only at each step, and the tiles of other steps stand in only where they show; a
  notch of the wheel, the zoom buttons and `+` `-` ease in 200 ms, notches adding up, while
  a pinch and a touchpad stay direct. Measured with the ignored test
  `zooming_the_map_frame_times`, old and new interleaved, on battery, power-saver, load
  average 1.5–2.5: a pinch at two zooms a second 13–50 fps → 84–105 fps (paint 8–47 →
  3–4 ms on average); the wheel, a notch each 250 ms, a jump each → 72–90 fps easing; a
  wheel spun 45–50 → 61–70 fps; panning unchanged (94–117 fps). Between two steps the
  outlines' lines are up to 30% thinner. Reviewed by gpt-6.3-astra low: 1 fix (notches
  each frame restarted the easing at its start, so the zoom stood still while the wheel
  turned).
- 2026-12-15: the map of photos (#41): "Map" in the sidebar after Events shows where the
  timeline's pictures were taken, on the map of "Set place…", under the frosted header.
  Pictures close together share a round accent marker that counts them, a picture alone a
  smaller dot; the groups are made once for every half zoom, from the closest to the widest,
  each from the heaviest group (`photo_map/groups.rs`), so a pan never moves one. A click on a
  marker eases the zoom in on its pictures while a closer zoom separates them; else it opens
  them as a page in the timeline layout, "Near <town>" or "12 photos", which back leaves for
  the map as it was. The arrows pan, `+` `-` zoom; markers take no focus. The map first
  shows every located picture, then keeps its view while the window lives; without any, the
  world and a line saying so. One query reads the located items (`located_items`) whenever
  the page shows or the timeline changes; hidden ones are left out with the timeline, and
  the grouping runs off the UI thread. `MapView` gained a layer drawn over the names, a click
  told without the marker, and `zoom_into` (`docs/places.md`). Measured with the ignored test
  `panning_the_map_of_photos_frame_times` (release, real map, 50,000 synthetic located
  pictures, headless GNOME Shell at 120 Hz on the GPU; power-saver on AC, load average
  2.7–2.9: not budget numbers): the page paints in 14–29 ms, its markers 36–58 ms after it is
  chosen (grouping 20–36 ms off the UI thread, plus the query's 10–13 ms on the library
  thread in the real application); panning 107–115 fps on the whole world (68 markers),
  116–120 at 2.2 km and at 120 m a pixel. Reviewed by gpt-6.3-astra low: 1 fix (the map stayed
  where it was once the last located picture was hidden or deleted), 1 declined (the marker's
  page scans the timeline twice when it opens, about a millisecond).
- 2026-12-15: resizing the window on the Events page is fluid. The page held its rows in a
  `GtkListView` whose model it rebuilt whenever a row held one card more or fewer (each
  204 px of width). GTK keeps up to 200 rows bound, not only those in view, so each change
  rebuilt about 1,000 cards (8,000 widgets) in a 90–195 ms idle, whose CSS and layout took
  another 100–180 ms the next frame, and asked for 1,000 covers; the first show did the
  same. The page now places its cards itself (`EventsGrid`, a `gtk::Scrollable` as the
  timeline is): the rows are geometry, computed for a width in under a millisecond (839
  rows in 0.65 ms) during the window's own layout, so the frame at a new width shows them;
  only the rows in view, and 320 px past it, have cards, recycled by event as they scroll.
  The focused card keeps its event wherever it scrolls, and the view keeps where it
  stands (the first event of its top row, and how far down that row) through any number
  of widths, until it scrolls. Measured with the ignored test
  `resizing_and_scrolling_frame_times` (demo library, 50,000 items and 4,146 events,
  headless GNOME Shell at 1920x1200@120), parent and change interleaved twice, then the
  final change once, power-saver on AC (so against the parent, not the budget), load
  average 2.4–3.0: resizing between 1,000 and 1,600 px without a pause, Events 4–8 fps
  (layout 90–200 ms a frame) → 54–83 fps (layout 1.1–2.9 ms, paint 1.8–3.7 ms on
  average), as Photos (58–79 fps before, 53–79 after). An empty window resizes at
  93–120 fps in the same shell (load 6–7), so the 60–80 fps is the main window's, on every
  page. Scrolling at 1,250 px/s: Events 109–120 → 117–120 fps, Photos 113–120 →
  116–120 fps (102–110 in the last run). First frame after switching to Events
  12–26 ms → 9–24 ms, to Photos 16–111 ms → 10–14 ms; `events: N shown` 23–25 ms →
  0.09–0.12 ms. New landmark `events: layout of N rows at Wpx`, the first time and
  whenever it takes 1 ms or more. Tests: the frame at a new width shows full rows with the
  top event still in view; only the events in view have cards and ask for covers, through
  2,000 events, a resize and 20 pages of scrolling; the focused card keeps its event;
  resizing back and forth comes back to the same pixel.
  Reviewed by gpt-6.3-astra low: 1 fix (every width change aligned the top row with the
  top of the view, and widths back and forth crept up the events, as the list did at
  each change of the number of columns).
- 2026-12-15: a device read and not imported yet shows again as it was when its row is
  chosen after another page: the row listed the phone and compared it with the library
  again, which takes minutes, whenever the page was not reading or importing. It is read
  again once plugged in again (a new device id), and after an import, to show what is
  left. Test: the device's row, chosen after Photos, shows the page at once without
  opening the device again.
- 2026-12-15: `v0.1.0-beta.4` released with the above: the map of photos, the map's fluid
  zoom, fluid resizing of the Events page, and a device read once while it stays plugged in.
- 2026-12-15: faces of a HEIF, AVIF or JPEG XL photo rotated or edited in Glister follow
  the picture as shown. Their boxes were not moved there (the reader gives these formats'
  displayed size), so their crops were cut from the file's own orientation, a quarter turn
  off, "Faces in this photo" left them out and refused a face drawn there. Measured: glycin
  turns these formats by the file's own rotation even for the stored pixels the edits start
  from, so their stored and displayed frames are one, as the reader already says. Crops of
  edited photos are keyed anew, so the wrong ones are cut again. Test: a JPEG XL and an AVIF
  turned by their file, rotated in Glister, have their face box on the square both ways.
- 2026-12-15: `v0.1.0-beta.5` released with the above: faces of HEIF, AVIF and JPEG XL
  photos rotated in Glister.
- 2026-12-15: the test suite audited (gpt-6.3-astra, medium) and its findings acted on.
  The GTK widget tests take 259 s instead of 393 s (one test at a time, debug build,
  `power-saver` on AC, load average 2.4 to 4.5): `settle()` waits until each window has
  drawn instead of a fixed 50 or 200 ms after it opens or closes, Esc waits until the
  picture has closed, search, map clicks and the People recompute wait for what they
  wait for, and the stylesheet is installed once per display, not once per window.
  Stronger tests where user files are at stake: a video rotated then trimmed in the
  viewer is checked in its file (turned, and within the trim's keyframe bounds); the
  re-encode gate's short-video case must be refused for its frame count; a library
  whose backup cannot be made is not upgraded, and pruning keeps the three newest
  backups and leaves other files alone. The face scanner tests wait for the worker's
  answers instead of sleeping, and the reduced-animation test restores the setting it
  found. Review (gpt-6.3-astra, medium, one round), three fixed: the People recompute
  test now waits out the pause before People is read again, the battery test checks
  that the worker was asked nothing (it answers every request before it exits), and
  the stop test waits for a second answer so the scanner has taken the first. Weak
  screen-only checks and the slideshow and hover timers: #166.
- 2026-12-16: Glister no longer copies the library database before upgrading it. The
  copy (`library.db.before-vN-…`, three kept beside the database) was a development
  safety net that shipped by mistake, and refused to upgrade when it could not be
  made. Connections of one process still upgrade in turn. Copies left by earlier
  builds stay where they are until removed by hand.
- 2026-12-16: `v0.1.0-beta.6` tagged with the above: no copy of the library database
  before an upgrade, and a faster, stronger test suite. Its amd64 package was never built:
  the GeoNames download from the Internet Archive failed twice (cannot connect, then a
  timeout), so it has no release.
- 2026-12-16: a build depends on GitHub alone. Every pinned file the `fetch-*` tasks
  downloaded from another host (the GeoNames captures on the Internet Archive, Natural
  Earth's files, YuNet from OpenCV Zoo's Git LFS, the NASA test photos on Wikimedia) is
  kept unchanged in release `2` of `open-glister/glister-models`, with its source and
  licence in that repository's README (YuNet's MIT licence beside it). The hashes are the
  ones pinned before. Checked in a clean copy: every task downloads from there, and
  `places.bin`, `map.bin` and the committed land outlines come out byte for byte the same.
- 2026-12-16: `v0.1.0-beta.7` released with the above: what beta.6 held, built from the
  mirrored files.

## Next (M0)
1. Scrolling: the maintainer checks it on his session (#53); the full matrix was not
   re-measured after the texture change.
2. Thumbnail rendering throughput (about 30/s cold with 8 renderers) dominates the cold first
   screen: #2.

## Known limits (declined at review, M0 scope)
- Importing from Shotwell a second time adds only the items the library does not hold (#119):
  nothing else changes. A new photo of an event imported before gets an event of its own, and
  an item deleted for good in Glister that Shotwell still lists comes back, its file missing.
- A running window does not see a Shotwell import made by another `glister` process.
- Importing a database onto itself (`--import-shotwell` pointing at Glister's own database).

## Backlog
GitHub issues on open-glister/glister (milestones M0–M5, labels `alpha`, `alpha-nice`, `later`,
`decision`). Research behind them: `docs/research/`.

## Blockers / waiting on the maintainer
- Org avatar: upload docs/logo/logo-512.png in the GitHub web UI (API cannot set it).

## Later: README and website screenshots
- Agents take the screenshots themselves, never from the maintainer's library.
- Build a showcase library from public-domain or CC0 photos only (for example Wikimedia Commons
  public-domain/CC0 files, or other explicitly CC0 sources), keeping a `docs/showcase-sources.md` with
  each file's source URL and licence. Avoid licences with extra conditions (Unsplash, Pexels) so the
  screenshots can ship with the GPL repository and website without doubt.
- Do it once the real-file pipeline (import, thumbnails, viewer) is merged.
