# Place names (offline reverse geocoding)

Issue #26. `glister-places` names the populated place nearest to a GPS position, with
its first-level region and its country, entirely offline. It is not wired into the
application yet: the hover card, inspector and search will use it.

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
- its country's English name from `countryInfo.txt`.

Why `cities5000` rather than `cities15000` (34,210 places): twice the density, so the
nearest place is the actual town more often. Median distance between neighbouring places
drops from 10.5 to 7.1 km; in France the largest gap drops from 105 to 55 km. The index
stays small (2.6 MB rather than about 1.3 MB) and loads in under 1.5 ms.

## Index and lookup

One file (layout in `crates/places/src/index.rs`), read with one `std::fs::read` (a memory
map would need `unsafe`, for no measurable gain at this size): a header, the places as
24-byte records, then one deduplicated UTF-8 string table. Each place is a point of the
unit sphere (three `f32`) with three string ids.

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

## Licence and attribution

GeoNames data is licensed under the Creative Commons Attribution 4.0 License
(`https://creativecommons.org/licenses/by/4.0/`), as stated in the dump's `readme.txt`.
The licence asks for credit, a link to the licence, and an indication of changes wherever
the index is distributed.

The About dialog must show (not implemented yet):

> Place names: GeoNames (https://www.geonames.org/), licensed under CC BY 4.0
> (https://creativecommons.org/licenses/by/4.0/). Reduced to names, regions and
> countries and converted to Glister's index.

The last sentence is the indication of changes CC BY 4.0 requires. The same notice
belongs in the Debian package's `debian/copyright` for the index file.

## Known limits

- The nearest place is a point, not an area: near a border or a coastline the nearest
  town can be in the neighbouring region or country.
- GeoNames lists some city sections as places, such as Paris's arrondissements
  ("Paris 04 Hôtel-de-Ville") and neighbourhoods elsewhere; those names are shown as is.
- Place names are GeoNames' (mostly local), region and country names are in English; no
  translation.
- Beyond 100 km nothing is named, not even the country.

## Packaging (to decide)

As for the face models (`docs/models.md`), the `.deb` build must not download: it would
build `places.bin` from the pinned files in the source tarball and install it, for
example under `/usr/share/glister/`.
