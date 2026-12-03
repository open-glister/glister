# Progress

## Done
- 2026-12-03: plan and mockups validated (`docs/plan.html`), name Glister,
  organisation `open-glister`, workspace scaffold, logo concepts (`docs/logo/`).

## Next (M0)
1. Domain model + SQLite schema v1 (`library_store`).
2. Read-only Shotwell import (`shotwell_import`).
3. Media: metadata reading, thumbnail cache (`media`); synthetic test library (`xtask`).
4. UI: window, frosted header spike, timeline in three thumbnail styles, hover card, year scrubber.
5. Cold start <= 225 ms and >= 90 fps scrolling at 50k items.

## Blockers / waiting on the maintainer
- Org avatar: upload docs/logo/logo-512.png in the GitHub web UI (API cannot set it).

## Integration notes
- m0-store merged (d39abce), reviewed by gpt-6.2-astra high (4 fixes applied, 4 declined): real Shotwell copy imported in 222 ms, timeline query 12 ms at 51.6k items.
  At integration: file-derived facts (capture time with offset, camera, size) must come from the
  media reader, not Shotwell; Shotwell supplies only events, tags, flags, edits. Re-runs must not
  overwrite file-derived values.

## Later: README and website screenshots
- Agents take the screenshots themselves, never from the maintainer's library.
- Build a showcase library from public-domain or CC0 photos only (for example Wikimedia Commons
  public-domain/CC0 files, or other explicitly CC0 sources), keeping a `docs/showcase-sources.md` with
  each file's source URL and licence. Avoid licences with extra conditions (Unsplash, Pexels) so the
  screenshots can ship with the GPL repository and website without doubt.
- Do it once the real-file pipeline (import, thumbnails, viewer) is merged.
