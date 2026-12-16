# Place names (offline reverse geocoding)

Issue #26. `glister-places` names the populated place nearest to a GPS position, with
its first-level region and its country, entirely offline. The hover card and the viewer's
inspector show "Place, Region, Country" over the coordinates, and search matches the place,
region and country names (see [In the application](#in-the-application)).

Neither the GeoNames files nor the index are committed. `cargo xtask fetch-places`
downloads the pinned files into `places/` (git-ignored), checks each SHA-256, and builds
the index `places/places.bin`. The build is deterministic: the same files give the same
bytes. The application itself never downloads anything.

## Data

| File | Size | SHA-256 |
|---|---|---|
| `cities5000.zip` | 5,726,161 B | `8fa2f61e0fbe6ab023181a7b7dd19ad7994a895aed94a9ef4d301d95ea18fcf5` |
| `admin1CodesASCII.txt` | 151,571 B | `2e4867f5397acb056ea26377601b57af37cb4c81399770225018e9e439e91ad3` |
| `countryInfo.txt` | 32,112 B | `79f8f59ea01cbb40438bf1856dd6c2ff201f03f8fc72d0530b2646aaf603ef04` |

Upstream: `https://download.geonames.org/export/dump/` (format described in its
`readme.txt`). GeoNames regenerates these files every day, so a hash pinned on them would
break the next day. The pinned copies are Internet Archive captures of the GeoNames
export of 2026-11-10 (`countryInfo.txt`: 2026-11-07, unchanged until at least 2026-11-18):

- `https://web.archive.org/web/20261110091023id_/https://download.geonames.org/export/dump/cities5000.zip`
- `https://web.archive.org/web/20261110091031id_/https://download.geonames.org/export/dump/admin1CodesASCII.txt`
- `https://web.archive.org/web/20261107045531id_/https://download.geonames.org/export/dump/countryInfo.txt`

`cargo xtask fetch-places` downloads them from their unchanged copies in release `2` of
[open-glister/glister-models](https://github.com/open-glister/glister-models/releases/tag/2), so that a build depends on GitHub alone.

To update, pick newer captures of all three from the Archive's index
(`https://web.archive.org/cdx/search/cdx?url=download.geonames.org/export/dump/cities5000.zip`),
publish them in a new release of `glister-models`, then update the URLs and hashes in
`xtask/src/fetch_places.rs` and this table.

What the index keeps:

- every place of `cities5000` (populated places of 5,000 people or more, plus seats of
  administrative divisions) except those GeoNames marks historical, abandoned or destroyed
  (`PPLH`, `PPLQ`, `PPLW`, 33 places): 69,987 places;
- its GeoNames `name` (usually the local name, for example "Reykjavík");
- its first-level region's name from `admin1CodesASCII.txt`, when known (231 places
  have none);
- its country's English name from `countryInfo.txt`;
- its population, as GeoNames counts it (72 places have 0), which ranks towns of one name
  when searched by name.

Why `cities5000` rather than `cities15000` (34,210 places): twice the density, so the
nearest place is the actual town more often. Median distance between neighbouring places
drops from 10.5 to 7.1 km; in France the largest gap drops from 105 to 55 km. The index
stays small (2.9 MB rather than about 1.4 MB) and loads in about 2 ms.

## Index and lookup

One file (layout in `crates/places/src/index.rs`), read with one `std::fs::read` (a memory
map would need `unsafe`, for no measurable gain at this size): a header, the places as
28-byte records, then one deduplicated UTF-8 string table. Each place is a point of the
unit sphere (three `f32`), three string ids and its population (`u32`).

The format is version 2 (version 1 had no population). The reader takes its own version
only: the Debian package installs the executable and the index together, and the release
workflow builds the index afresh. An index of another version, such as a checkout's
`places/places.bin` built before, is refused like a missing one: one line on stderr, new
items are not named and "Set place…" finds no town, while the places already named stay.
`cargo xtask fetch-places` builds it again. From the files above: 69,987 places,
2,900,160 bytes, SHA-256 `736a03b775539e2575bec2b813aed00da7471b8dd2a72d1f8b42cf7432537e26`.

The records are stored as an implicit k-d tree over those 3D points: no links, just the
order. The straight-line distance between two points of a sphere grows with their
great-circle distance, so the nearest point in 3D is the nearest place on Earth, and the
antimeridian and the poles need no special case. A linear scan of 70,000 places would
meet the 1 ms budget too (estimated around 0.1 ms), but naming a whole 52,000-item
library for search would then take seconds rather than tens of milliseconds.

`Places::nearest` returns `None` beyond 100 km (`MAX_DISTANCE_KM`). Neighbouring places
of the index are less than 93 km apart in 99 % of cases, so inhabited land is almost
always within 100 km of one; further out the position is at sea, in a desert, on ice or
in wilderness, where a town name misleads. Within that range the region and country are
usually right even when the town is not, and the result carries its distance so the UI
can say "near".

Measured with `cargo run --release -p glister-places --example places_timing` on
Juniperus (balanced, on AC, not idle: load average 2.6–5.0 from other agents' builds),
six runs:

| | Result |
|---|---|
| Load, page cache warm | 1.30–1.49 ms median, 4.5 ms max over 50 loads |
| Lookup, uniform over the globe (22 % named) | 0.20–0.28 µs median, 0.9–1.2 µs p99 |
| Lookup, Europe 35–70° N, 10° W–40° E (80 % named) | 0.31–0.44 µs median, 1.1–1.5 µs p99 |
| 52,000 lookups (the reference library) | 14–28 ms |

Budgets: load under 50 ms, a lookup well under 1 ms.

Tests: geometry, the tree against a full scan, and malformed indexes always run; known
positions against the real index (Paris, Reykjavík, Fiji across 180°, Longyearbyen, both
poles, mid-Atlantic) are ignored unless asked for:
`cargo test -p glister-places -- --include-ignored`.

## In the application

The index is read once, on a thread of its own, from `--places FILE`, else
`/usr/share/glister/places.bin`, beside the face models' `/usr/share/glister/models/`. A
development build passes `--places places/places.bin`. Without a readable index, places
are simply absent: one line on stderr says so, and nothing else changes. No log line names
a place; `--profile` gives counts and times only.

Each located item keeps a key into the `places` table (schema v28), which holds each
place's name, region and country once, with the three folded for search. Search matches the
folded names of the places, which are few, then the items by key (`place_id IN rarray(?)`),
as it does events. The hover card and inspector read the same row: SQLite stays the source
of truth, and the card shows what search finds.

- Naming runs in the background (`glister-places` thread), 500 items per library job, after
  the index is read and after every indexer run (imports, relinks, replacements). The first
  start after the migration names every existing located item; quitting stops between two
  batches and the rest waits for the next start.
- A trigger clears an item's key whenever its latitude or longitude changes, so whatever
  writes a location (a file re-read, a replacement), its place is
  looked up again. An item no place is within 100 km of gets key 0.
- The library records the SHA-256 of the index its places came from (`place_index`): a
  rebuilt or updated index clears every key and the items are named again from it. With
  the `search_timing` library (47,000 located items), the index of #144 cleared them in
  52 ms (one library job) and named them again in about 310 ms, batch by batch (battery,
  power-saver profile).
- Places no item is named after any more are deleted at the end of each naming run.

Why stored rather than looked up as the search runs, measured with
`cargo run --release -p glister-library-store --example search_timing` (52,000 items, nine
in ten located at random over Europe, naming 9,375 distinct places; power-saver profile,
on AC, load average 1.6–9.6 from other agents' builds, so compare rows, not absolute
numbers):

| | Median per search |
|---|---|
| Parent commit, no places | 21.7–24.0 ms (29.0 for "canon 2008") |
| Lookups at search time, one per located item | 70–88 ms: +47–63 ms |
| Stored names, folded at search time | 37.6–51.6 ms: about +15 ms |
| Stored names and their folded copy, per item | 26.6–30.1 ms: +4–6 ms |
| Stored key, folded names in `places` (chosen) | +1.5–3 ms for a word that names no place (24.2–25.7 ms), +3–5 ms for one that does (26.3–28.9 ms); 32 ms for "canon 2008" |

Random positions are the worst case for the chosen design, as search reads every distinct
place; a real library's cluster around far fewer. Naming the 47,000 located items took
296–304 ms in all, the slowest batch of 500 16–17 ms.

## Setting a place by hand

Issue #132. "Set place…" (Ctrl+Shift+P, and the selection's menu after "Change date…")
gives a town's position to pictures and videos that state none: old scans, cameras
without GPS. One dialog on the selection or on the picture viewed: type the first letters
of a town, choose it in the list ("Town, Region, Country"), Enter. When the selection
holds items with a place and items without, only those without change, the dialog says
so, and the places of the others are offered first ("Same place as a selected picture",
five at most). When every item has a place already, the one chosen replaces theirs. One
change, one Undo, which gives each item back what it held, "no place" included.

- `Places::named` finds the places whose name starts with the letters typed, compared
  folded (no case, no accents, a hyphen as a space). The folded names are sorted in memory
  at the first search, then each search is a binary search. Names come alphabetically, so
  the name typed in full comes first, and towns of one name by population, largest first,
  then by country and region (#144): "Paris, France", then Texas's, then Canada's. Of the
  towns a reader could not tell apart (one name, region and country), only the largest is
  listed. The towns the library already uses come first, whatever their size, which is
  what a household's library needs most of the time. Twenty are listed, cut after that
  order.
- Only towns of one name are ranked by population, not all the towns found. Ranked so, a
  town whose whole name begins the names of twenty larger towns could not be listed unless
  the library uses it already: 250 towns of the index, among them Bra (Italy), Barr and Ham
  (France) and Wil (Switzerland). By name, typing a town's name in full always lists it.
- The position set is the town's own, as the index holds it (an `f32` point of the unit
  sphere: right to about a metre). The item is marked as located by hand
  (`EditedFacts::LOCATION`), so a file read again does not take the position back, and it
  is named within the same library job: the inspector shows the town at once.
- The sidecar states it as `exif:GPSLatitude` and `exif:GPSLongitude` (the XMP form,
  `48,51.396000N`), beside the date and the title, under the same rule: only a position
  set by hand, never one the file states itself. `sidecar_latitude` and
  `sidecar_longitude` (migration 7) record what was written. A library built again from
  the files reads the position back from the sidecar. The original is never written.
- Export treats it as any position: kept with "Keep location", absent otherwise.

Measured with the `places_timing` example on Juniperus (release, balanced, on AC, load
average 1.4–2.3), the full index of 69,987 places: the first search, which sorts, 25 ms;
then "s" (7,817 towns) 0.28 ms median, "sa" 0.08 ms, "saint" 7 µs, "paris" under 1 µs.
With namesakes ranked by population (#144), against its parent commit on battery, in the
power-saver profile, load average 3.5–5: the first search 28–29 ms (parent 30–31 ms),
"s" 0.30 ms (0.35 ms), the index read in 2.2 ms (1.8 ms: 280 kB more), lookups unchanged.
The search runs on the library thread, never the window's. `--profile` gives
`places: N found for L letters in T ms` and `places: N items placed`, no name.

## The map of "Set place…"

Issue #145. "Set place…" is a map, with the town search over it on a frosted panel
(mockups and decisions: `docs/research/place-map-mockups.html`). Choosing a town drops the
marker on it and brings the map there, at about 120 m a pixel; the marker then goes where
the map is clicked or where it is dragged, and the items get its position exactly. Once it
was moved by hand, no town is selected in the list and Set stays on. A frosted line under
the map names the town of the index nearest to the marker, which the items will be named
after, with the marker's latitude and longitude. One change, one Undo, as before.

- Pointer: a click drops the marker, dragging the marker moves it, dragging the map pans,
  the wheel or a pinch zooms about the pointer, from the whole world to 60 m a pixel. A
  pinch and a touchpad zoom as the fingers move; a notch of the wheel, the zoom buttons
  and `+` `-` ease to their zoom in 200 ms, and notches in a row add up.
- Keyboard: Tab goes from the field to the list, the marker and the buttons. On the
  marker, the arrows move it 10 pixels (1 with Shift), `+` and `-` zoom on it, and the map
  follows it near an edge. Enter sets and Esc cancels, everywhere.
- On opening, the map shows the one item's place with its marker; else the places of the
  selection's located items; else where a place was last set in this session; else the
  world.

### Data

Neither the Natural Earth files nor the map are committed. `cargo xtask fetch-map`
downloads the pinned files into `places/`, checks each SHA-256, and packs them into
`places/map.bin` (layout in `crates/places/src/map.rs`). The same files give the same
bytes: 10,098,907 bytes, SHA-256
`8d00684f944b8d3d5e16792b4e8d2f95663b075dfd3d6d7dbb2442600ec0c093`. All from Natural Earth
5.1.2, at the commit the world's outline uses (below), `geojson/<file>`, in the public
domain, downloaded from their unchanged copies in release `2` of `glister-models`:

| File | Size | What it gives |
|---|---|---|
| `ne_10m_land.geojson` | 10,157,965 B | Land |
| `ne_10m_minor_islands.geojson` | 1,320,514 B | Land |
| `ne_10m_urban_areas.geojson` | 27,943,663 B | Built-up areas |
| `ne_10m_lakes.geojson` | 5,043,554 B | Lakes, and their names |
| `ne_10m_lakes_europe.geojson` | 1,008,063 B | Lakes |
| `ne_10m_lakes_north_america.geojson` | 1,810,283 B | Lakes |
| `ne_10m_rivers_lake_centerlines.geojson` | 7,307,743 B | Rivers |
| `ne_10m_rivers_europe.geojson` | 2,534,505 B | Rivers |
| `ne_10m_rivers_north_america.geojson` | 8,734,704 B | Rivers |
| `ne_10m_admin_1_states_provinces_lines.geojson` | 21,092,537 B | Regions' borders |
| `ne_10m_admin_0_boundary_lines_land.geojson` | 2,284,669 B | Countries' borders |
| `ne_50m_admin_0_countries.geojson` | 3,083,490 B | Countries' names |
| `ne_10m_admin_1_label_points.geojson` | 4,384,744 B | Regions' names |

The hashes are in `xtask/src/fetch_map.rs`. The map is Mercator, cut at 82° north and
south, on a grid of 2^22 steps across the world (about 10 m at the equator). It holds
three levels of detail, each cut in square tiles: from zoom 0 (the whole world, 169,410
points), from zoom 5 (a country, 549,337) and from zoom 7 (a region and closer, everything
at full detail, 1,854,676). Each holds what Natural Earth shows at its zooms, simplified
to less than half a pixel of its closest view. Built-up areas and the regions' borders
show from zoom 7, about 500 m a pixel, as in the mockups: wider, they crowd the map. With
them, 5,619 names of countries, regions and lakes, each with the zooms Natural Earth gives
it, and the lakes' names on their water. Without compression (no zlib crate in the
workspace) the file is larger than the mockups' estimate of 6 to 9 MB.

### Reading and drawing

The map is read beside the place index (`map.bin` next to `--places`, else
`/usr/share/glister/map.bin`), on the `glister-places` thread once the index is read:
28 ms. Without it the dialog keeps its search and its marker over plain water, and one
line on stderr says so. The towns of the index and the names of the map are then given,
once, the zoom they show from (`glister_places::map::Names`, 290 ms on that thread): all
together, countries first, then towns from the largest, then regions and lakes, each
where nothing shown before takes its room, at each half zoom from the widest view.
Drawing is then a filter, never a decision taken for a frame, so nothing flickers or
jumps while panning, and the index needs no new version.

The widget (`crates/ui_gtk/src/map_view.rs`) is meant for the card's larger map (#133)
and a Places map as well:

- The outlines are drawn into tiles of 256 pixels at each half zoom (a step) and the
  screen's scale, with cairo, on three threads of their own (`map_view/tiles.rs`). A
  frame places the tiles of the step at or above its zoom, shrunk by the GPU by √2 at
  most, their edges on whole pixels of the screen: a zoom under way asks for new tiles
  only when it reaches another step. Until they are drawn, the tiles of the steps shown
  before stand in, scaled, where they show. A thread skips the tiles of a step no longer
  shown. Between two steps the outlines' lines are up to 30% thinner than on a step;
  names and dots are not scaled.
- Each name and each dot is drawn once into a picture at the screen's scale and kept for
  the views that follow: its letters and their halo would otherwise cost each frame
  several milliseconds, more under the frosted panels, which blur what is under them.
- The towns are filed by the zoom they show from and by square of the map, so a frame
  reads only those near the view.

Measured on Juniperus with the ignored test `panning_the_map_frame_times` (release, the
real map and index, a headless GNOME Shell at 120 Hz on the GPU, through
`tools/isolated`), two runs, power-saver profile on AC, load average 1.7 and 2.6 from the
maintainer's desktop:

| | Result |
|---|---|
| Opening, first paint | 24–31 ms (once 45 ms); 127–178 ms the first time with an empty shader cache, 28 ms with Mesa's cache warm |
| The tiles in view drawn, from opening on the world | 37–55 ms |
| Panning at 1,250 px/s, 120 m a pixel | 107–120 fps, paint 1.8–3.3 ms on average |
| 538 m a pixel | 93–120 fps |
| 2.2 km a pixel | 94–120 fps, paint 1.8–5.1 ms |
| 9 km a pixel | 105–120 fps |
| The whole world | 116–120 fps |

Each second is counted on its own; the 0.3 s after the zoom changes to 120 m, while its
tiles and names are drawn, ran at 81–84 fps. Under a load average of 4 to 5 the slowest
second at 2.2 km fell to 83 fps.

Zooming, with the ignored test `zooming_the_map_frame_times` between 2.2 km and 120 m a
pixel about Lyon, the same way, before the tiles were drawn at steps and the wheel eased
and after, interleaved, on battery, power-saver profile, load average 1.5 to 2.5 (4.5 over
five minutes, another build had just ended):

| | Exact zoom, no easing | Steps, easing |
|---|---|---|
| A pinch, two zooms a second | 13–50 fps, paint 8–47 ms on average | 84–105 fps, paint 3.1–4.4 ms, at most 12.5 |
| The wheel, a notch each 250 ms | 8–10 fps: each notch a jump | 72–90 fps, easing; paint 3.2–4.0 ms |
| The wheel spun, a notch each 30 ms | 45–50 fps | 61–70 fps; paint 4.5–6 ms |
| The tiles in view drawn, once asked for | 19 ms on average, at most 120 | 23 ms on average, at most 64 |

The notches each 250 ms leave 50 ms still after each easing, which the frame rate counts.
Panning did not change (94–117 fps at every zoom, against 89–120 before, same run).

`--profile` gives `place dialog: opened after`, `place map: a tile drawn in`, `place map:
the tiles in view drawn … after they were asked for`, `map: outlines read in` and `map: N
towns and N names of areas given their zooms in`, no name.

### Known limits of the map

- Natural Earth's 1:10m outlines are rough close up: a shore is right to one or two
  kilometres, a lake a polygon of a few dozen points. The position stored is exact; the
  drawing is not.
- The map does not wrap at 180°: the view's middle stops there, with plain water beyond.
- Names of countries, regions and lakes are Natural Earth's, in English; regions are its
  own (French departments, for example), not always the index's.

## The map of photos

Issue #41. "Map", in the sidebar after Events, shows where the timeline's photos and
videos were taken, on the same map as "Set place…" (`crates/ui_gtk/src/photo_map.rs`). The
map fills the page under the frosted header; the zoom buttons and the scale sit at its
bottom right, as in the dialog, and it has no marker to drop.

- Pictures close together share a round marker in the accent colour, white-edged, that
  counts them ("1.2k" past a thousand, rounded down); a picture alone is a smaller dot.
  Markers draw over the outlines and the names.
- A click on a marker zooms in on its pictures, through the map's own zoom, when a closer
  zoom separates them. When none does, as close as the map goes (60 m a pixel), the window
  opens them as a page in the timeline layout, as "Show pictures nearby" does, titled
  "Near <town>" after the town of the index nearest to the marker, or "12 photos" when no
  town is within reach. Back and Esc return to the map as it was left. A click elsewhere
  does nothing, and dragging pans.
- Keyboard: the map takes the focus; the arrows pan it 64 pixels (6.4 with Shift), and
  `+` and `-` zoom. Markers take no focus.
- The first time there are located pictures, the map shows them all; it then keeps its
  view while the window lives. Without any (or once the last is hidden or deleted), it
  shows the world and a line under the header says that no photo or video has a place yet. Without `map.bin`, the markers sit over plain
  water, as the dialog's marker does.

### Grouping

The markers are grouped once, for every half zoom, as places of the map: a pan never moves
or regroups one, and a frame only places those of its zoom (`photo_map/groups.rs`). From
the closest level to the widest, each level gathers the groups of the level below it: from
the one holding the most pictures, each group not taken yet takes those within 40 pixels of
it, and sits at the mean of its pictures. A town thus takes its stray neighbours before one
of them could split it, and a group splits only into groups of its own pictures when the
map zooms in. The pictures are ordered so that each group's are together at every level:
whether a click can zoom in is whether the closest level splits the group's range.

A plain grid of cells would be simpler, but a town that straddles a cell's edge shows as two
overlapping markers; the distance-based groups cost the same few milliseconds.

### Reading

The library reads every located item out of the Trash in one query, a scan of the items
(`LibraryStore::located_items`), whenever the page shows or the timeline changes. The window
keeps those the timeline shows, so hidden items never show, and groups them on another
thread (`gio::spawn_blocking`); the markers shown meanwhile stay.

Measured on Juniperus with the ignored tests `panning_the_map_of_photos_frame_times`
(release, the real map and index, 50,000 synthetic located pictures: 36 towns of 600 to
2,200 each and the rest scattered, a window of 1400×900 in a headless GNOME Shell at
120 Hz on the GPU, through `tools/isolated`) and `reading_the_located_items_time`, two
runs, power-saver on AC, load average 2.7 to 2.9 from other builds: not budget numbers.

| | Result |
|---|---|
| Reading 45,833 located items of 50,000 (SQLite in memory) | 9.5–12.7 ms, on the library thread |
| Grouping 50,000 at 23 levels | 20–36 ms, on another thread |
| The page's first paint | 29 ms the first time, 14–17 ms after |
| The markers' first paint, from choosing the page | 54–58 ms the first time, 36–48 ms after, without the query: the tests' library answers at once |
| Panning at 1,250 px/s, the whole world, 68 markers | 107–115 fps, paint 1.9–2.3 ms on average |
| 2.2 km a pixel, 28 markers | 116–120 fps, paint 2.9–4.0 ms |
| 120 m a pixel, 2 markers | 116–120 fps |

Each second is counted on its own. The 0.15 to 0.25 s after the zoom changes, while its
tiles, its names and the markers of new counts are drawn, ran at 36–61 fps; the dialog's
map in the same state, without markers, at 62–97.

`--profile` gives `map: N located items read in`, `map: N items grouped at 23 levels in`,
`map: N items shown in` and `map: N items first painted` after the page is chosen, and
`map: spot of N items shown in` and `… first painted` for a marker's page, no name.

### Known limits of the map of photos

- Markers take no keyboard focus: a marker's pictures open with the pointer only. The map
  shows no focus ring.
- A marker's page keeps the pictures it opened with: one placed there afterwards joins it
  the next time the marker is clicked.
- Two markers can overlap a little: groups start more than 40 pixels apart, but each sits
  at the mean of its pictures.
- The first opening shows the world for the few milliseconds the pictures take to arrive,
  then all of them.

## The world's outline

Issue #133. Among a picture's facts (the hover card and the viewer's inspector), under
the place's name and coordinates, a small map of the world shows where it was taken: the
land in the text's colour, faint, and a dot in the accent colour. No tiles, no network.

The outline is Natural Earth's 1:110m land (`ne_110m_land`, release 5.1.2), which is in
the public domain: 127 polygons, 5,015 points once each ring's closing point is dropped.
`cargo xtask fetch-outline` downloads the pinned files into `places/`, checks their
SHA-256 and writes `crates/places/data/land-110m.bin`, 20,318 bytes (layout in
`crates/places/src/outline.rs`: 16-bit longitudes and latitudes, a step of about 600 m).
Unlike the place index, that file is committed and built into the executable, so there
is no file to find or read while the application runs, and the command only serves to
make it again. The same file gives the same bytes.

| File | Size | SHA-256 |
|---|---|---|
| `ne_110m_land.geojson` | 138,160 B | `9e0729ee253ca7d7a5c4ae9395fb1902264c5377c52e224d13dd85010e2835d9` |

From `https://github.com/nvkelso/natural-earth-vector` at the commit of its tag `v5.1.2`
(`f1890d9f152c896d250a77557a5751a93d494776`), `geojson/ne_110m_land.geojson`, downloaded
from its unchanged copy in release `2` of `glister-models`.

Two parts, so that a larger map (#145) can use them without the facts' card:

- `glister_places::outline`: the outline as rings of positions (`Outline::world`), and
  the Equal Earth projection (`equal_earth`), which keeps areas true and fits the world
  in a rectangle about twice as wide as high. No toolkit.
- `crates/ui_gtk/src/world_map.rs`: the outline as a GTK path in "map units" that any
  size of map scales (`land`, `ground`, `map_point`), and the small widget that draws
  it with its dot (`WorldMap`). The path is made once, by the first map drawn (about
  0.5 ms), and filled as vectors: it is as sharp at any scale factor.

### A closer view

Issue #154. For someone whose pictures were all taken in one part of the world, the
whole world says little. Settings → Browsing, "Map of a picture's place", offers "The
whole world" (the default) and three closer views with the place in their middle:
"3,000 km across", "2,000 km across" and "1,000 km across". The map keeps its shape,
about twice as wide as high, so the widest shows 1,500 km to the west and to the east of
the place and 730 km to its north and to its south. The choice is kept in the library
(`preferences.place_map_width_km`, 0 for the world) and the card and the inspector
follow it at once.

At these scales the 1:110m outline is a handful of straight lines, so the closer views
draw Natural Earth's 1:50m land (`ne_50m_land`, same
release): 1,422 rings, 59,247 points, 239,834 bytes as `crates/places/data/land-50m.bin`,
made by the same command and built in the same way (`Outline::detailed`). Land only:
borders, rivers and towns are #145's.

| File | Size | SHA-256 |
|---|---|---|
| `ne_50m_land.geojson` | 1,636,166 B | `e874b27a51d146452be360cafb3cc50c86001074a67d534113e6534682f9826b` |

How it is drawn (`world_map.rs`, `land_around` and `reach`):

- Not in Equal Earth, which slants and flattens a small part of the world away from the
  equator and the Greenwich meridian. A closer view draws longitudes and latitudes
  straight: a degree of latitude is 111 km everywhere, and a degree of longitude as long
  as it is at the place. Distances are true at the place and along its meridian; at the
  top and bottom of the widest view, widths are about 15 % off at the latitude of Paris
  and 20 % at Oslo's, less in the closer ones.
- Only what the view can show is kept: of the points that follow one another beyond the
  same edge of the view, the first and the last. The line between them stays beyond that
  edge, so the land in view is unchanged, and the path holds a few hundred to a few
  thousand points instead of 59,247. It is made once for a place, when its map is first
  drawn.
- Past 180° the land goes on: the outline is drawn again a turn of the world away when
  the view looks past it (Fiji shows Samoa). Past a pole there is only ground. Nearer a
  pole than 80° the land is drawn as wide as at 80°, where a degree of longitude would
  otherwise stretch without end: at a pole the view is a band of the land around it, not
  a true picture.
- A place far inland in the closest view is a dot on plain land, and one far at sea a dot
  on plain ground: true, and the reason the choice is the user's.

## Licence and attribution

GeoNames data is licensed under the Creative Commons Attribution 4.0 License
(`https://creativecommons.org/licenses/by/4.0/`), as stated in the dump's `readme.txt`.
The licence asks for credit, a link to the licence, and an indication of changes wherever
the index is distributed.

The About window (main menu, "About Glister", its License page) shows, the links on lines
of their own so that GTK links them without the punctuation:

> Place names: GeoNames, licensed under CC BY 4.0. Reduced to names, regions and
> countries and converted to Glister's index.
> https://www.geonames.org/
> https://creativecommons.org/licenses/by/4.0/

The second sentence is the indication of changes CC BY 4.0 requires. The same notice
is installed with the Debian package (`data/NOTICE`).

Natural Earth's data is in the public domain and asks for no credit; `data/NOTICE` names
it all the same.

## Known limits

- The nearest place is a point, not an area: near a border or a coastline the nearest
  town can be in the neighbouring region or country.
- GeoNames lists some city sections as places, such as Paris's arrondissements
  ("Paris 04 Hôtel-de-Ville") and neighbourhoods elsewhere; those names are shown as is.
- Place names are GeoNames' (mostly local), region and country names are in English; no
  translation.
- Beyond 100 km nothing is named, not even the country.
- `glister --demo` shows made-up places on its cards; its search does not match them.

## Packaging

The `.deb` installs `places/places.bin` as `/usr/share/glister/places.bin` and
`places/map.bin` as `/usr/share/glister/map.bin`, with the notices above in
`/usr/share/doc/glister/NOTICE` (`docs/packaging.md`). The build does not download:
`cargo xtask fetch-places` and `cargo xtask fetch-map` run beforehand, and
`tools/build-deb` stops when either file is missing.
