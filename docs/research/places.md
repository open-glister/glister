# Places: browse and find photos by place (issue #135)

Status: research, 2026-12-10. Nothing is built. A decision for the maintainer: three concepts,
one recommendation (§5), open questions (§6). Mockups: `docs/research/places-mockups.html`.
Related: #41 (map), #132 (set a place by hand), #133 (outline of the world on the info card),
`docs/places.md` (the place index).

Evidence labels: **read** (in the code or docs of this repository), **memory** (what other
applications do, from the author's knowledge, not checked again for this note), **inference**
(reasoned, not measured). Nothing was measured for this note, and no library was read.

## 1. What the library already has

All **read**.

- Every located item has `latitude` and `longitude` in `media_items`. No index covers them.
- `crates/places` names the populated place nearest to a position, offline, from GeoNames
  `cities5000`: 69,987 places, each with a name, a first-level region and a country. A lookup
  takes under a microsecond. Beyond 100 km nothing is named.
- Each located item keeps `place_id`, a key into the `places` table (schema v28): `name`,
  `region` ('' when unknown), `country`, and `folded`, the three folded for search. Key 0
  means no place is near enough. A trigger clears the key when the position changes, and a
  background thread (`glister-places`) names the items again, 500 per job.
- `places` holds only the places the library uses. It has names, not positions: a place's own
  latitude and longitude stay in the index file.
- Search matches a word against place, region and country names, then selects items with
  `place_id IN rarray(?)`. Cost: 3 to 5 ms on 52,000 items (`docs/places.md`).
- The hover card and the inspector show "Place, Region, Country" over the coordinates
  (`LibraryStore::item_place`, `crates/ui_gtk/src/item_facts.rs`). It is plain text: nothing
  can be clicked.
- Tags are hierarchical and search matches a tag's whole path, so a family that tagged
  "France > Paris" by hand already finds those photos.

So "find photos of a place" works today, by typing its name. What is missing:

- **Browsing.** You cannot see which places the library holds. You must already know the name.
- **Near a photo.** No query uses the coordinates.
- **Exact place.** Typing "paris" is a text search: it also finds a title, a tag or an album
  with that word, and every other town named Paris.

Limits of the data that a browsing view makes visible (**read**, `docs/places.md`):

- GeoNames lists some city sections as places ("Paris 04 Hôtel-de-Ville"). In a list of
  towns, one city becomes many entries.
- The nearest place is a point: near a border, a photo can be filed under the neighbouring
  country.
- Town names are local ("München"), region and country names are English ("Bavaria,
  Germany").
- Items further than 100 km from any place have no place, not even a country.

## 2. How other applications use location

All **memory**; verify before quoting elsewhere.

| Application | Find by name | Browse | Near a photo | Map and its source |
|---|---|---|---|---|
| Apple Photos | Search | Places: a map with photo clusters, or a grid | "Show Nearby Photos" under the photo's small map | Apple Maps, network |
| Google Photos | Search | Places: a list of towns with a cover photo, and a heat map | Through the map | Google Maps, cloud only |
| Immich | Search filters: country, state, city | Explore > Places: one card per town | Through the map | Map tiles from a server; place names offline on the server, from GeoNames |
| digiKam | Search, and tags written by reverse geocoding | The tag tree (Country > City), or the map | Draw a region on the map | Marble or online maps; reverse geocoding asks online services |
| Shotwell | No place names | None; users make "Places" tags by hand | None | A small map in the sidebar for the selection, OpenStreetMap tiles, network |
| gThumb | No place names | None | None | A small map for the current photo, OpenStreetMap tiles, network |

What this shows:

- There are two ways to browse: **a list of places with a cover photo** (Google, Immich) and
  **a map with clusters** (Apple, digiKam, Immich). The list needs no tiles and no network.
- The applications a family uses (Apple, Google) put the name first: the date heading of a day
  says where it was, and search completes place names. The map is a second door.
- "Near this photo" exists as such only in Apple Photos, as one link from the photo's details.
  It is cheap and answers a real question: "what else did we take here, over the years?"
- Immich names places exactly as Glister does (nearest GeoNames town, offline) and builds its
  town cards on that. The approach is proven for a list of towns.
- The desktop Linux applications (Shotwell, gThumb) offer a map that needs the network and
  no browsing at all. Nothing to copy there.
- digiKam's map tools (region search, GPS correlation, a geolocation editor) are a
  professional's. Glister is family software and #132 already decided "town-level precision
  by name; no detailed map".

## 3. What every concept shares

- **A place is a set of `place_id` keys.** A town is one key, a region or a country is the
  keys of its towns. Its photos are `place_id IN rarray(?)`: the query shape search already
  runs. No new table.
- **The result is an ordinary grid**, by date, with the usual header, selection and viewer.
  No new kind of page for the photos themselves.
- **"Near this photo" uses the coordinates, not the place.** "Same town" is wrong at a town's
  edge and too coarse inside a city. Near means within a distance of the photo's position:
  read `id, latitude, longitude` of the located items once, keep those within the distance
  using the 3D distance `crates/places` already uses (no special case at the antimeridian
  or the poles). About 47,000 rows at the reference scale: a few milliseconds (**inference**;
  to measure, off the UI thread like every query).
- **Nothing is written.** Every concept only reads `media_items` and `places`. No file, no
  sidecar and no existing row changes. The worst failure is a wrong or slow view.
- **Offline.** Names come from the packaged index. No concept makes a network request.
- **Privacy.** A places view shows where the family lives and travels, on screen only. The
  existing rule holds: no log line names a place.
- Photos placed by hand (#132) get a town's position. They then appear in every concept with
  no further work, and "near" treats them as taken at the town's centre.

## 4. Candidate concepts

### A. Links, no new view

The place line of the hover card's facts and of the inspector becomes three links: town,
region, country. A link opens the grid of that place, exact by key. Under it, "Photos nearby"
opens the grid of photos within a distance of this one. The header shows the place as the
title, and for "nearby" a distance control at the right (1 km, 10 km, 100 km), as a view
control.

- Find photos of a place: search by name (as today), or one click from any photo taken there.
- Near a photo: yes.
- Browse country > region > town: only upwards, from a photo you already found. No list.
- Map (#41): unrelated; it stays "later".
- Needs: two store queries (items of a set of place keys; items near a position), a
  collection kind for each, links in `ItemFacts`. The hover card is not interactive today, so
  the links live in the inspector, or the card must accept the pointer.
- Cost: small. No migration.
- Weakness: it does not answer "where have we been?". You cannot browse what you cannot name.

### B. A Places page: a list, no map

"Places" is one row of the sidebar's Library section, beside Events. It is not a section of
its own: hundreds of towns do not belong in the sidebar. The page shows one card per country
(cover photo, name, number of photos), the most photographed first. A country opens its page:
its regions as headings, each with one card per town. A town, a region heading or "All photos"
opens the ordinary grid. The header title is the path ("Places › Portugal › Lisbon") and each
part is a way back; Esc goes up one level. B includes A's links and "Photos nearby": a link
from a photo lands on the same pages.

- Find photos of a place: search, the links, or the list.
- Near a photo: as in A.
- Browse country > region > town: yes, in two clicks, with a count at each level.
- Map (#41): none needed. If a map is built later, it is a second way to show this page
  (a List / Map view control at the right of the header), not a new feature beside it. #133's
  outline can decorate a country's page, without interaction.
- Needs: one aggregate query for the whole tree (`places` joined to the item counts and a
  cover item, grouped by `place_id`), built into country > region > town in memory; never a
  query per card. The cards can reuse what the Events page does for its key photos. First
  paint within 50 ms must be measured at the worst case `search_timing` already builds
  (9,375 distinct places); an index on `media_items (place_id)` (one migration) only if the
  measurement asks for it. The page refreshes when a naming run ends. A `--profile` landmark
  for the page and for "nearby".
- Should come first: leave GeoNames' city sections out of the index, or fold them into
  their city, so that Paris is one card and not twenty (§6, question 4). A rebuilt index
  renames every item by itself (`place_index`).
- Cost: medium. One page, one query, the links of A. No new data shipped.
- Weakness: no picture of the geography. A list does not show that two towns are neighbours;
  "Photos nearby" covers that need from a photo, not from a town.

### C. An outline map as the browser

The Places page is the world drawn from Natural Earth outlines (#133's data), in the theme's
colours, with one dot per town sized by its number of photos. Dots merge when zoomed out.
Clicking a dot shows a card with a few thumbnails and opens the town's grid. Zooming in shows
country borders. It is #41 without tiles; a tile source the user configures would later be a
layer under the same dots.

- Find photos of a place: search, the links, or the dot, if you know where the place is.
- Near a photo: the map centred on the photo, or A's grid.
- Browse country > region > town: by eye and zoom, not by name. A list is still needed for
  names, so C is B plus a map, not instead of B.
- Map (#41): this is its first, offline half.
- Needs: everything B needs, plus each place's position in `places` (a migration, or a lookup
  in the index), a projection, pan and zoom, clustering of dots, hit testing, keyboard
  access, a card, and 90 fps while panning under frosted glass. Outline data in more detail
  than #133 needs: the coarse world outline (1:110m) leaves out small islands, so their dots
  would sit in the sea, and it has no regions. Finer data (1:50m, or 1:10m for regions) is
  megabytes and must be simplified and packaged (**memory**; sizes to verify).
- Cost: large. A custom map widget is the biggest piece of new UI since the grid.
- Weakness: an outline shows a country's shape, not a street or a beach. The moment the user
  zooms on a town, there is nothing to see. It asks for the cost of a map and delivers less
  than one. For a family whose photos are mostly in one country, the world view is nearly
  one dot.

### Summary

| | A. Links | B. Places page | C. Outline map |
|---|---|---|---|
| Find photos of a place | From a photo, or search | Also from a list | Also from a dot |
| Near a photo | Yes | Yes | Yes |
| Browse country > region > town | No | Yes | By eye; needs B's list for names |
| Network | None | None | None |
| New data shipped | None | None | Detailed outlines |
| Migration | None | Perhaps one index | Place positions |
| Cost | Small | Medium | Large |

## 5. Recommendation

**Build B, in two steps: first A's links and "Photos nearby", then the Places page. Do not
build C; a map stays in #41.**

Sized by the golden rule (complexity ≤ risk × probability × severity ÷ recoverability):

- No concept touches a file or changes a row, so nothing here protects data. The rule gives
  a low ceiling: the feature must earn its complexity by use alone.
- A is nearly free and delivers "near a photo" and exact place pages. It is worth building
  even if nothing follows, and it shows whether the place names are good enough to browse.
- B adds one page and one query over data that already exists. It is the only concept that
  answers the issue's "browse by country, region and town", and it is what the two family
  applications and Immich offer.
- C costs several times B and still needs B's list. Its harm if skipped is nil: every photo
  stays reachable by name, by link and by list. It does not pass the rule today.

For #41: keep it "later", and narrow it to "a Map view of the Places page, with a tile source
that works offline or that the user configures". #133 stays what it is, a small outline on
the info card; it does not need to grow into a browser.

Not confident about, to check before building: the cost of the tree query and of the
"nearby" scan (both **inference**), and how many towns a real library spreads over. The
maintainer can read that last number himself: the count of rows in `places`.

## 6. Open questions for the maintainer

1. **Places in the sidebar.** One row in Library beside Events (recommended), or nowhere
   (concept A only)?
2. **"Photos nearby": which distance?** Recommended: 1 km by default, with 10 km and 100 km
   as a view control in the header. Or one fixed distance and no control?
3. **Where do the links live?** The inspector only (recommended: the hover card stays a
   card you read), or the hover card too?
4. **City sections.** May the index leave out or fold GeoNames' sections of a city, so that
   a city is one place? It changes the name shown on the card for those photos ("Paris"
   instead of "Paris 04 Hôtel-de-Ville").
5. **Order of the cards.** By number of photos (recommended: the places that matter come
   first) or by name?
6. **Photos without a place.** Should the Places page end with "No position" (and "Far from
   any town"), as the entry to #132's "set the place"? It is cheap, and #132 needs a way to
   find those photos.
7. **Names.** Accept English region and country names beside local town names in a list
   ("Germany › Bavaria › München"), as on the card today?
8. **#41.** Agree to narrow it to a Map view of the Places page, still "later"?

## 7. After this was written: #133 landed and #145 was decided

Two things changed the same day, and they move C's cost, not the recommendation's order.

- #133 landed: the card and the inspector show the world's outline (Natural Earth 1:110m
  land, about 20 kB, Equal Earth) with a dot at the photo's place. Its data and drawing
  sit outside the card (`glister_places::outline`, `ui_gtk/src/world_map.rs`) so that a
  larger map can reuse them.
- #145 was decided: setting a photo's place precisely is done by dragging a marker on an
  offline outline map (coasts, borders, rivers, lakes, the towns of the place index), with
  no tiles and no network. Its mockups come first and the maintainer gates its look.

So the map widget that made C "large" (projection, pan and zoom, finer outlines packaged,
hit testing, keyboard access, 90 fps under the glass) will exist for #145 whatever is
chosen here. What C still adds on top of it is small: the dots of the library's towns,
their merging when zoomed out, and a card. C's weakness stays: an outline shows no street
and no beach, and it needs B's list for names.

The recommendation becomes:

1. A's links and "Photos nearby", as before.
2. B's Places page, as before.
3. After #145's map exists and has passed the maintainer's gate: C as the "Map" side of
   B's page (the List / Map switch of mockup C), drawn by the same widget. Not before, and
   not as a second map.

#145's map and this page are designed as one thing: one widget, one outline data set, one
style. #41 (tiles) stays "later", as a layer under that widget.

One more question for the maintainer:

8. **The map on the Places page.** Once #145's map exists, should the Places page get its
   Map side (recommended: yes, it is then cheap), or stay a list?
