# Feature survey: what a family photo library is expected to do

Research note, 2026-12-03. Input for the first public alpha's scope. Not a decision: `docs/plan.html`
stays authoritative. Product facts come from official docs where available (see Sources); cells marked
`?` could not be verified and are excluded from counts. Versions drift: this is a dated snapshot.

Products: **AP** Apple Photos (macOS), **GP** Google Photos, **LrC** Lightroom Classic, **dK** digiKam,
**Sw** Shotwell, **gT** gThumb (Flathub: "Thumbnails"), **dt** darktable (lighttable/map side only),
**Im** Immich, **PP** PhotoPrism, **Ly** Lychee, **My** Mylio Photos, **Ex** Excire Foto.

Legend: ✓ has it · ~ partial or indirect · — absent · ? unverified. Last column: ✓ count + ~ count of 12.
"Glister plan" gives the milestone in `docs/plan.html` (— = not planned).

## 1. Matrix

| Feature | Glister plan | AP | GP | LrC | dK | Sw | gT | dt | Im | PP | Ly | My | Ex | ✓+~ /12 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| **Browsing and organisation** | | | | | | | | | | | | | | |
| Timeline with date headers and scrubber | M0 | ✓ | ✓ | ~ | ✓ | ✓ | ~ | ~ | ✓ | ✓ | ✓ | ✓ | ~ | 8+4 |
| Automatic events / moments | M0 | ✓ | ~ | — | — | ✓ | — | — | — | ✓ | — | ~ | — | 3+2 |
| Manual albums | M2 | ✓ | ✓ | ✓ | ✓ | — | ✓ | ~ | ✓ | ✓ | ✓ | ✓ | ✓ | 10+1 |
| Nested albums / album folders | — | ✓ | — | ✓ | ✓ | — | ✓ | — | — | — | ✓ | ✓ | ? | 6+0 (1?) |
| Smart albums / saved searches | — | ✓ | ~ | ✓ | ✓ | ✓ | ✓ | ✓ | — | — | ✓ | ? | ? | 7+1 (2?) |
| Tags / keywords (✓ = hierarchical) | M2 (hierarchy open) | ~ | — | ✓ | ✓ | ✓ | ~ | ✓ | ✓ | ~ | ~ | ? | ✓ | 6+4 (1?) |
| Star ratings | — | — | — | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | — | ✓ | ✓ | ✓ | 9+0 |
| Pick/reject flags, colour labels | — | — | — | ✓ | ✓ | ✓ | — | ✓ | — | — | — | ✓ | ✓ | 6+0 |
| Favourites | M2 | ✓ | ✓ | ~ | ~ | ~ | — | ~ | ✓ | ✓ | ✓ | ~ | ~ | 5+6 |
| Hidden / archive / locked | — | ✓ | ✓ | — | — | ~ | — | ~ | ✓ | ✓ | ~ | ? | — | 4+3 (1?) |
| App trash with retention | M2 | ✓ | ✓ | ~ | ✓ | ✓ | ~ | ~ | ✓ | ~ | ~ | ? | ? | 5+5 (2?) |
| People / faces | M5 | ✓ | ✓ | ✓ | ✓ | ~ | — | — | ✓ | ✓ | — | ✓ | ✓ | 8+1 |
| Map | M5 (maybe) | ✓ | ✓ | ✓ | ✓ | — | ~ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | 9+2 |
| Place names (reverse geocoding) | mocked in inspector | ✓ | ✓ | ✓ | ✓ | — | — | — | ✓ | ✓ | ? | ~ | — | 6+1 (1?) |
| Memories / on this day | — | ✓ | ✓ | — | — | — | — | — | ✓ | ~ | — | ? | — | 3+1 (1?) |
| Stacks (RAW+JPEG, bursts, similar) | — | ~ | ✓ | ✓ | ✓ | ~ | — | ✓ | ✓ | ✓ | — | ? | — | 6+2 (1?) |
| **Search** | | | | | | | | | | | | | | |
| Metadata filters (date, camera, type) | M2 | ~ | ~ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ✓ | ✓ | 9+3 |
| Text (caption, tag, file name) | M2 | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | 12+0 |
| Semantic / object search | M5 | ✓ | ✓ | ~ | ~ | — | — | — | ✓ | ~ | — | ✓ | ✓ | 5+3 |
| Similar-image search | — | — | — | — | ✓ | — | — | — | ~ | — | — | ? | ✓ | 2+1 (1?) |
| **Import** | | | | | | | | | | | | | | |
| Phone (MTP/PTP or companion app) | M1 | ✓ | ~ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ~ | — | ✓ | — | 7+3 |
| Camera / SD card | M1 | ✓ | — | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ~ | ~ | ✓ | ~ | 7+4 |
| Folder import | M1 | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | 12+0 |
| Watched folders / auto-import | — | — | ~ | ✓ | ~ | ✓ | ~ | — | ✓ | ~ | ~ | ✓ | ~ | 4+6 |
| Skip duplicates at import | M1 | ✓ | ✓ | ✓ | ~ | ✓ | ? | — | ✓ | ✓ | ✓ | ✓ | ? | 8+1 (2?) |
| Duplicate review (exact or near) | M5 | ✓ | ~ | ✓ | ✓ | — | ✓ | — | ✓ | ~ | ✓ | ✓ | ✓ | 8+2 |
| RAW+JPEG pairing | — | ✓ | — | ✓ | ✓ | ~ | — | ✓ | ~ | ✓ | — | ✓ | ? | 6+2 (1?) |
| Live / Motion Photo playback | M5 | ✓ | ✓ | — | — | — | — | — | ✓ | ✓ | ~ | ? | — | 4+1 (1?) |
| **Viewing** | | | | | | | | | | | | | | |
| Zoom to 1:1 and pan | M2 | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | 11+1 |
| Side-by-side compare / culling | — | — | — | ✓ | ✓ | — | — | ✓ | — | — | — | ? | ~ | 3+1 (1?) |
| Slideshow | M5 | ✓ | ~ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | 10+2 |
| Video playback | M2 | ✓ | ✓ | ~ | ✓ | ~ | ✓ | — | ✓ | ✓ | ✓ | ✓ | ~ | 8+3 |
| **Editing** | | | | | | | | | | | | | | |
| Basic adjustments (crop, straighten, exposure, colour) | M3 | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | — | — | ✓ | — | 8+1 |
| Non-destructive / revert to original | M3 | ✓ | ✓ | ✓ | ~ | ✓ | — | ✓ | ✓ | — | — | ✓ | — | 7+1 |
| Copy/paste adjustments | — | ✓ | — | ✓ | ✓ | ✓ | — | ✓ | — | — | — | ? | — | 5+0 (1?) |
| Open with external editor | M2–M3 | ✓ | — | ✓ | ✓ | ✓ | ✓ | — | — | — | — | ✓ | ✓ | 7+0 |
| **Metadata** | | | | | | | | | | | | | | |
| Title / caption | M2 | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | 12+0 |
| Full EXIF/IPTC/XMP field editor | — | — | — | ✓ | ✓ | — | ~ | ~ | ~ | ~ | — | ✓ | ~ | 3+5 |
| Write metadata to file or sidecar | M3 | ~ | — | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | — | ✓ | ✓ | 8+2 |
| Batch date/time shift | M3 (implied by "date fixes") | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | — | ✓ | ? | 9+1 (1?) |
| Time-zone correction | — | ✓ | ~ | ✓ | ✓ | — | ~ | ✓ | ✓ | ~ | — | ? | — | 5+3 (1?) |
| Set location by hand / on a map | — | ✓ | ✓ | ✓ | ✓ | — | — | ✓ | ✓ | ✓ | — | ✓ | — | 8+0 |
| Geotag from GPX track | — | — | — | ✓ | ✓ | — | — | ✓ | — | — | — | ? | — | 3+0 (1?) |
| **Sharing and output** | | | | | | | | | | | | | | |
| Export resized copies | M5 | ✓ | ~ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ~ | ~ | ✓ | ~ | 7+5 |
| Strip location on export | — | ✓ | ~ | ✓ | ✓ | ✓ | ? | ✓ | ~ | ? | ? | ✓ | ? | 6+2 (4?) |
| Send by e-mail / system share | — | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | — | — | — | — | ✓ | — | 6+1 |
| Print | — | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | — | — | — | ✓ | — | 8+0 |
| Set as wallpaper | — | ✓ | ~ | — | ✓ | ✓ | ✓ | — | — | — | — | ? | — | 4+1 (1?) |
| Public links / web albums | — | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ~ | ✓ | ✓ | ✓ | ~ | — | 8+3 |
| **Platform** | | | | | | | | | | | | | | |
| Multi-device sync / backup | — | ✓ | ✓ | ~ | — | — | — | — | ✓ | ~ | ~ | ✓ | — | 4+3 |
| Undo for library actions | — | ✓ | ~ | ✓ | ~ | ✓ | ~ | ✓ | ~ | — | — | ? | ? | 4+4 (2?) |
| Keyboard rating/culling workflow | partial (principle) | ✓ | ~ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ✓ | ✓ | ~ | 9+3 |
| Multiple libraries | — | ✓ | — | ✓ | ✓ | ~ | ~ | ✓ | ~ | ~ | ~ | ~ | ? | 4+6 (1?) |
| RAW decoding | — | ✓ | ✓ | ✓ | ✓ | ✓ | ~ | ✓ | ✓ | ✓ | ~ | ✓ | ✓ | 10+2 |
| HEIC + AVIF + JXL | — | ~ | ~ | ~ | ✓ | ~ | ✓ | ✓ | ✓ | ~ | ? | ~ | ? | 4+6 (2?) |

Notes on cells that are easy to misread:

- Google Photos edits date and location only in its database; camera-recorded locations cannot be
  changed, and downloads keep the old values ([GP location help](https://support.google.com/photos/answer/6153599)).
- Lightroom Classic's duplicate view arrived in 15.4 (June 2026), finds pixel-identical files only, and
  15.4 shipped a bug that deleted every photo in the view; 15.4.1 fixed it. A data-loss lesson for Glister's
  own duplicate review.
- Immich's editor (crop, rotate, mirror) is new: web in v2.5 (Jan 2026), mobile in v3.0 (Jul 2026),
  still called experimental. Its exact-duplicate check is per library, not global.
- Shotwell's RAW+JPEG pairing exists but its own developers called it broken; Shotwell has no albums
  (events + tags only) and hides "rejected" photos instead of an archive.
- Google Photos lists JPEG, HEIC/HEIF, PNG, WebP, GIF, AVIF and RAW, not JPEG XL. digiKam reads HEIF, AVIF
  and JXL; gThumb reads JXL but cannot write it.
- Accessibility (screen-reader support) is not documented per feature by most products, so it is not in
  the matrix. Apple's guide documents keyboard shortcuts; digiKam, darktable and Shotwell publish shortcut lists.
- Performance claims are rare and unbenchmarked: digiKam says it "can easily handle more than 100,000
  images" (repeated by third parties); Immich and PhotoPrism give no budgets. Glister's published budgets
  (225 ms cold start, ≥ 90 fps at 50k items) would be unusual in this field.

## 2. Proposed backlog

Effort: **S** ≤ 3 days, **M** ≤ 2 weeks, **L** more, for one agent-assisted developer, including tests.
"Apps" = ✓+~ of 12 from the matrix; "n/s" = baseline behaviour not surveyed per product.
Recommendations: **must** = alpha must-have, **nice** = alpha nice-to-have, **later**, **skip** (out of
scope for a family library).

### Already planned (kept as is unless a decision below moves it)

| Item | Why users expect it | Apps | Effort | Rec | Plan |
|---|---|---|---|---|---|
| Timeline, year scrubber, three grid styles, hover card | Primary way families browse | 12 | — | must | M0 |
| Automatic events, merge/split | Shotwell users rely on 5,266 events | 5 | — | must | M0 |
| Shotwell import (events, tags, flags, edits) | The migration path | n/s | — | must | M0 |
| Phone, SD/camera and folder import, new files only, verified phone deletion | First thing a new user does | 10–12 | — | must | M1 |
| Full-screen viewer, zoom, filmstrip, inspector | Baseline | 12 | — | must | M2 |
| Video playback | Phones mix photos and videos | 11 | — | must | M2 |
| Favourites, albums, tags, text + metadata search | Baseline organisation | 11–12 | — | must | M2 |
| App Trash, 30-day auto-empty | Apple 30 d, Google 60 d; safety net for deletion | 10 | — | must | M2 |
| Metadata mirror to EXIF/XMP | Portability, survives the app | 10 | — | must | M3 |
| Basic editor, Preserve originals, "Open with…" | Crop/rotate/fix exposure is the 90 % case | 8–9 | — | must | M3 |
| Heavy-video HEVC re-encoding | Maintainer storage need, rare elsewhere | 0 | — | later (not alpha-gating) | M4 |
| Duplicate review | Libraries merged from several phones | 10 | — | see D6 | M5 |
| Export resized copies | Most common way photos leave the library | 12 | — | **must** (pull from M5) | M5 |
| Slideshow | Showing photos on the TV is a family ritual | 12 | — | **must** (pull from M5) | M5 |
| Motion Photo playback | Pixel is the main source; badge already detected | 5 | — | see D8 | M5 |
| Ultra HDR display | Pixel gain maps; needs HDR-capable compositor | n/s | — | later | M5 |
| Local AI search, faces | 8–9 apps, the top cloud-photo features | 8–9 | — | later | M5 |
| Map | 11 apps | 11 | — | later (see D7) | M5 (maybe) |

### Not in the plan

| Item | Why users expect it | Apps | Effort | Rec | Plan |
|---|---|---|---|---|---|
| Multi-select: click, Shift-range, Ctrl-toggle, rubber band, select a whole day/event from its header | Every batch action depends on it | n/s | M | must | — |
| Batch actions on selection: favourite, add to album, tag, trash, rotate, date fix | Organising 50k items one by one is impossible | n/s | S (given selection) | must | — |
| Batch date/time shift + set date for undated items, with time zone | 2,566 photos in the reference library have no capture date; travel offsets | 10 | M | must | implied M3 |
| "No date" and "Recently imported" views | Find what needs fixing; Recently imported is already in the sidebar mock | n/s | S | must | partial |
| Undo for library actions (favourite, album/tag change, date shift, trash) via the single notification path | 8 apps; mistakes on batches are costly | 8 | M | must | — |
| Strip location (and optionally all metadata) on export | Children's photos sent outside the family; privacy default | 8 | S | must | — |
| Keyboard map for every action + shortcuts window | "Keyboard-friendly" principle; 12 apps have shortcuts | 12 | S | must | partial |
| Accessibility baseline: labelled icon buttons, focus order, reduced-motion, text scaling, contrast in both themes | GTK4 exposes AT-SPI only if widgets are labelled; frosted glass risks low contrast | n/s | M | must | — |
| HEIC, AVIF, JXL, WebP display | iPhones produce HEIC; web downloads and messengers bring WebP and AVIF | 10 | S (verify glycin loaders on Debian) | must | — |
| Drag and drop out (to Files, browser upload, mail) and copy to clipboard | Fastest way to share one photo on Linux | n/s | S | nice | — |
| Send by e-mail through the XDG Email portal | 7 apps; family sharing without a cloud | 7 | S | nice | — |
| Print through the GTK print dialog (fit/fill, paper size) | 8 apps; family prints still happen | 8 | M | nice | — |
| Set as wallpaper through the XDG Wallpaper portal | 5 apps; trivial | 5 | S | nice | — |
| Place names from an offline dataset (city, region, country) in inspector and search | Mocked already; "where was this" is the second question after "when" | 7 | M | nice (see D7) | mock |
| On this day / memories view (same day in previous years) | 4 apps; strongest emotional hook of consumer apps | 4 | S (one indexed query) | nice | — |
| Hide / archive (screenshots, receipts off the timeline, still searchable) | 7 apps | 7 | S | nice (see D4) | — |
| Smart albums / saved searches | 8 apps; the Shotwell import has none worth migrating but power users expect it | 8 | M | nice (after search) | — |
| Hierarchical tags (parent/child, written to `lr:hierarchicalSubject`) | Shotwell has hierarchical tags; LrC, digiKam, darktable, Immich use them | 6 (10 with flat tags) | S–M | must in the model (see D2) | — |
| Exact duplicates across the whole library at import (content hash), not only phone "already imported" | 9 apps skip duplicates; folders and SD cards repeat the same files | 9 | S | must | partial (M1) |
| Album cover, sort order, manual ordering | Albums feel unfinished without them | n/s | S | nice | — |
| Library integrity check: files missing/changed on disk, thumbnail rebuild | The app owns the folder; external tools still touch it | n/s | M | nice | — |
| Bursts and RAW+JPEG stacks | 8 apps; Pixel bursts and RAW cameras | 8 | L | later | — |
| Watched folders / auto-import | 10 apps, mostly power-user | 10 | M | later | — |
| Set location by hand (needs a map or a place picker) | 8 apps | 8 | M | later (with map) | — |
| Google Takeout / Apple export import (dates from JSON sidecars) | Typical migration for families leaving the cloud | n/s | M | later | — |
| Copy/paste adjustments | 5 apps, mainly RAW workflows | 5 | S | later | — |
| Similar-image search | 3 apps | 3 | M (with AI) | later | — |
| Star ratings | 9 apps, but mostly pro tools; Shotwell library rates 2 photos | 9 | S | skip (see D1) | — |
| Pick/reject flags, colour labels | Culling pros; ~80 Shotwell flags | 6 | S | skip (see D1) | — |
| Side-by-side compare / culling view | Pro culling | 4 | M | skip | — |
| Full EXIF/IPTC field editor | Archivists and pros | 8 | M | skip (caption, date, tags, place cover family needs) | — |
| Geotag from GPX track | Phones geotag already | 3 | M | skip | — |
| RAW decoding | 12 apps, but the reference library has 0 RAW | 12 | M (glycin coverage unknown) | later | — |
| Multiple libraries | 10 apps (Apple: one at a time) | 10 | M | skip (single primary user, AGENTS.md) | — |
| Multi-device sync, public links, web albums, partner sharing | Server products' core | 7–11 | L | skip (local-first; point users to backups) | — |
| Video editing/trimming | — | n/s | M | rotate and trim only, without re-encoding (decided: #109, #110) | decided |

## 3. Decisions for the maintainer

1. **D1 Ratings and flags.** Keep favourites only. The Shotwell import makes a flagged or
   five-star photo a favourite and hides a rejected one; Shotwell's flags and rating stay
   verbatim in the import mapping, so nothing is lost and no file tag is invented.
2. **D2 Tag hierarchy.** Yes in the data model now (parent id), flat display at first; mirror as
   `dc:subject` leaf + `lr:hierarchicalSubject` path, the de-facto standard read by LrC, digiKam, darktable.
3. **D3 Alpha definition.** Alpha = M0–M3 plus export (with strip-location), slideshow, batch date/time fix,
   multi-select batch actions, undo, and the accessibility baseline. M4 and the rest of M5 follow the alpha.
4. **D4 Hide/archive.** Add one "Hidden" state (off the timeline, visible in search and its own view), no
   password lock. Locked folders protect against device sharing, which a desktop session already handles.
5. **D5 Time model.** Keep capture time as local wall-clock + UTC offset (as the store already does); the
   date-fix dialog shifts by duration or sets a value, and offers a time zone, writing `OffsetTimeOriginal`.
6. **D6 Duplicates.** Alpha: exact content-hash detection at every import and a "same file" view. After
   alpha: near-duplicate review with a perceptual hash, kept-item metadata merge, and results going to Trash
   only (Lightroom 15.4's delete-all bug is the cautionary case).
7. **D7 Places and map.** Alpha: offline reverse geocoding to city/country from a bundled public dataset,
   shown in the inspector and searchable. Map after alpha, only with a tile source that works offline or
   that the user configures; no default third-party tile requests.
8. **D8 Motion Photos.** Play the embedded clip in the viewer in the alpha (press-and-hold or hover
   on the badge): it is the Pixel's default capture and the bytes are already preserved. Effort M.
9. **D9 Sharing on Linux.** Use XDG portals (Email, Wallpaper, OpenURI) and drag-and-drop rather than
   building per-service uploaders; skip public links and sync.
10. **D10 Formats.** Commit to JPEG, PNG, TIFF, BMP, WebP, HEIC, AVIF, JXL and GIF (still) for alpha, gated
    by what Debian's glycin loaders decode; declare RAW "later" until glycin's RAW coverage is measured.

## Sources

- Apple Photos User Guide: [contents](https://support.apple.com/en-gb/guide/photos/toc),
  [collections](https://support.apple.com/guide/photos/browse-photo-collections-phtf6b8c37c3/mac),
  [date, time and time zone](https://support.apple.com/guide/photos/add-titles-captions-and-more-phta4e5a733f/mac),
  [duplicates](https://support.apple.com/guide/photos/pht5a3157c1d/mac),
  [memories](https://support.apple.com/en-gb/guide/photos/pht96259d626/mac).
- Google Photos Help: [file types](https://support.google.com/photos/answer/6193313),
  [stacks](https://support.google.com/photos/answer/14169846),
  [locations](https://support.google.com/photos/answer/6153599).
- Lightroom Classic: [15.4 announcement](https://community.adobe.com/announcements-673/lightroom-classic-v15-4-is-live-cull-people-shots-faster-auto-detect-duplicates-sync-keywords-everywhere-1627070),
  [Lightroom Queen 15.4](https://www.lightroomqueen.com/whats-new-in-lightroom-2026-06/),
  [import duplicates and RAW+JPEG](https://community.adobe.com/t5/lightroom-classic/raw-jpg-issues-on-import/td-p/9782547).
- digiKam: [manual](https://docs.digikam.org/en/index.html),
  [image formats](https://docs.digikam.org/en/supported_materials/image_formats.html),
  [features](https://www.digikam.org/about/features/),
  [8.0 release](https://www.digikam.org/news/2023-04-16-8.0.0_release_announcement/).
- Shotwell: [help](https://shotwell-project.org/doc/html/index.html),
  [shortcuts](https://shotwell-project.org/doc/html/keyboard-shortcuts.html),
  [RAW+JPEG pairing thread](https://mail.gnome.org/archives/shotwell-list/2012-April/003845.html).
- gThumb: [Flathub](https://flathub.org/en/apps/org.gnome.gThumb), [Wikipedia](https://en.wikipedia.org/wiki/GThumb).
- darktable: [lighttable](https://docs.darktable.org/usermanual/development/en/lighttable/overview/),
  [map and geotagging](https://docs.darktable.org/usermanual/development/en/map/overview/).
- Immich: [features](https://immich.app/features), [README table](https://github.com/immich-app/immich),
  [duplicates utility](https://docs.immich.app/features/duplicates-utility/),
  [XMP sidecars](https://docs.immich.app/features/xmp-sidecars/),
  [external libraries](https://immich.app/docs/features/libraries/),
  [v2.5 editor](https://immich.app/blog/v2.5.0-release), [v3.0](https://immich.app/blog/v3.0.0-release).
- PhotoPrism: [user guide](https://docs.photoprism.app/user-guide/),
  [search filters](https://docs.photoprism.app/user-guide/search/filters/),
  [stacks](https://docs.photoprism.app/user-guide/organize/stacks/),
  [edit dialog](https://docs.photoprism.app/user-guide/organize/edit/).
- Lychee: [site](https://lycheeorg.dev/), [smart albums](https://lycheeorg.dev/docs/features/smart-albums/),
  [releases](https://lycheeorg.dev/docs/getting-started/releases/),
  [settings](https://lycheeorg.dev/docs/getting-started/settings/).
- Mylio: [what is Mylio](https://support.mylio.com/what-is-mylio-photos),
  [flags, stars, labels](https://manual.mylio.com/24.3/en/topic/flags-stars-and-color-labels),
  [keywords](https://manual.mylio.com/24.3/en/topic/working-with-keywords),
  [search](https://manual.mylio.com/24.3/en/topic/custom-search-and-filter-expressions).
- Excire: [Excire Foto](https://excire.com/en/excire-foto/),
  [PhotoWorkout review](https://www.photoworkout.com/excire-foto-review/).
