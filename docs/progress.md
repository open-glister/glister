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
- 2026-12-03: hover card arrow (ui-arrow): `GlassPopover` frosts, veils and
  outlines card and arrow as one shape; GTK still places the arrow and sizes
  the surface for the contents' shadow, which is kept off the arrow. Checked
  in a headless GNOME Shell, light and dark, below, flipped and at both edges.

## Next (M0)
1. UI: wire `glister` to the library store and the thumbnail cache (it runs only on `--demo` now).
2. Re-measure, on an idle machine, cold start <= 225 ms and >= 90 fps scrolling at 50k items.

## Follow-ups
- Cold thumbnail throughput (31/s) before M1's first import: investigate the glycin plateau
  (decode 45 ms, poor scaling past 8 renderers) or a scaled JPEG decode path.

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
