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

To update, pick newer captures of all three from the Archive's index
(`https://web.archive.org/cdx/search/cdx?url=download.geonames.org/export/dump/cities5000.zip`),
then update the URLs and hashes in `xtask/src/fetch_places.rs` and this table.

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
(`f1890d9f152c896d250a77557a5751a93d494776`), `geojson/ne_110m_land.geojson`.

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

The `.deb` installs `places/places.bin` as `/usr/share/glister/places.bin`, with the
notice above in `/usr/share/doc/glister/NOTICE` (`docs/packaging.md`). The build does not
download: `cargo xtask fetch-places` runs beforehand.
