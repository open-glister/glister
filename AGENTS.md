# Glister Project Basis

Application name: `Glister`. Binary: `glister`. Crate prefix: `glister-*` / `glister_*`.
Application id: `io.github.open_glister.glister`.

A Linux-only, Debian-first photo and video library for a single primary user.
It is its own product, not a clone of any existing photo application. It
manages its library itself: it imports, edits and deletes media, and files it
when the user chooses "Keep my library organised".

Glister is family software, not a professional photo tool: it serves a
household's pictures, not a studio's workflow (no star ratings, no colour
labels, no stacks of versions).

Another program's library is imported once (Shotwell's first). The import
turns everything into Glister's own data: the library keeps no table, column
or value that belongs to the program it came from.

NEVER USE CLAUDE MEMORY FEATURE. Your memory is the project's `.md` files,
GitHub issues and comments. AGENTS.md/CLAUDE.md are symlinks of each other.

`docs/plan.html` holds the validated decisions and mockups. Follow it; when
code and plan disagree, raise it instead of silently picking one.

## Approved Stack

- Language: Rust
- UI toolkit: GTK4
- Image decoding: glycin. One exception, for grid thumbnails only: plain JPEGs
  (baseline or progressive, 8-bit RGB, at most 2^27 pixels and 64 MiB) decode
  in process with `jpeg-decoder` (no unsafe code) at a reduced DCT scale;
  everything else goes to glycin's sandbox.
- Video playback: GStreamer, hardware decoding
- Database: SQLite, explicit migrations
- Target platform: Linux on Debian, Wayland-first
- Packaging: Debian package as the primary distribution format
- Repository: public, `open-glister/glister` (organisation mirroring Sustain's `open-sustain`)
- License: GPL-3.0-or-later. Every new `.rs` file starts with
  `// SPDX-License-Identifier: GPL-3.0-or-later` then
  `// Copyright (C) 2026 AnnoyingTechnology`. Glister ships no code from other
  projects: its edit engine (`crates/edits`) is its own (#115).
  Interoperability reads other programs' data formats (Shotwell's library and
  its stored edits, converted through a table of numbers), never ports their
  code.

## Product Direction

- Picture first: frosted ("glass") header and panels, with content sliding
  underneath, in the viewer too. Maximise picture area and colour.
- Keep the OS's native window buttons (GNOME decoration layout), as Sustain does.
- Header layout: a view's action buttons sit centred in the header, easy to
  spot; common interface elements stay at the left and right. View controls
  (Photos/Faces, Square/Whole/Mosaic, the thumbnail size, the viewer's ⓘ
  toggle) are common elements: right-aligned, before the menu and window
  buttons, never centred. Rotate, crop and "Faces in this photo" act on the
  pictures: they sit centred, just before the heart, in the grid and the
  viewer alike. Offer a view's
  options in one place (the header), not both in the header and in the window.
  Header buttons are the same height as the toggle groups; only the elements at
  the left and the menu and window buttons at the right keep their own size.
- First-class native light and dark appearance that respects the system accent
  colour. No theme picker. Every CSS colour works in both themes.
- The viewer shows one picture at full size. The filmstrip appears only on
  hover near the bottom edge, and the inspector only on the ⓘ button.
- Changing a picture's date is one of the maintainer's most frequent actions,
  often for a batch and with only a year known (old prints scanned or imported
  years later). Make it quick on a selection (#30). Dates stay standard full
  dates: no year-only or partial dates.
- Around the picture, the viewer fills the empty space with a blur of the
  picture's adjacent colours. A setting turns it off for the plain theme
  background.
- Grid: size slider plus Square, Whole and Mosaic thumbnail styles. An info card
  (with an arrow pointing at the thumbnail) shows the capture date and key
  facts, only when the pointer lingers on a selected picture. By default the
  grid shows nothing else over its pictures: anything else pollutes it. Two
  view options, off by default and remembered, are the user's choice: each
  picture's tags and its place over its thumbnail (#134). Show capture-mode
  badges only when the file proves them.
- Dense, keyboard-friendly, predictable behaviour.
- Hover card arrow: GTK places the popover's arrow; `GlassPopover` draws card and arrow as one
  frosted shape, because GTK's own arrow node cannot be frosted.
- Viewer bonus: hide the header after 1 s without pointer movement.
- "Faces in this photo" shows the full picture, with a way to close it and the
  instructions over the bottom of the picture: no title bar, no empty space.
- Esc closes the view that was opened or goes back one level (the same path
  as the header's back button).
- Sidebar: Library, Devices, Albums, Tags; People (faces) arrives with local AI.

## Privacy

Privacy is a feature, like performance.

- Local and offline. No network request unless the user asks for one: no
  telemetry, no default map tiles, no cloud model, and no model download.
- Machine-learning results (face boxes, embeddings, people) stay in the
  library database. Nothing leaves the machine, and one action deletes all
  face data.
- Export removes location by default and can remove all metadata.
- Public issues, docs and commits never quote the maintainer's library: no
  names, places, file names or pictures, and no counts beyond those already
  in `docs/plan.html`.

## Library and Files

- Two management modes, as in Sustain, chosen in Settings and said plainly in
  the UI:
  - "Don't touch my files" (default): files stay where they are; Glister never
    moves or renames them.
  - "Keep my library organised": Glister arranges files into the Year/Month/Day
    structure under the library root, moving them with hard links (no copy,
    never overwriting), after a filesystem preflight; it refuses filesystems
    that cannot do this safely. Any file move gets the astra review tier.
  - In both modes, new imports (phone, SD card, folder) are copied into the
    library root in the Year/Month/Day structure.
- SQLite is the source of truth for every value the library holds.
- Originals stay untouched. Metadata changes go to an XMP sidecar next to the
  file, with standard tags only (no custom tags); favourites stay
  database-only. Exception: a photo's edits, which no standard tag states
  exactly, also go under Glister's own namespace (`glister:`).
- "Flatten" (as in Ableton Live) writes a picture's edits into the file itself
  and keeps only the flattened result, trading the original for space; the
  maintainer will use it. Write to a temporary file and atomically replace,
  never edit in place. Formats that cannot be written safely cannot be
  flattened. Research: `docs/research/metadata-writer.md`.
- Exception: People (face boxes, names, embeddings) stay database-only and are
  never written to files as XMP face regions.
- Preserve every embedded structure the app does not own, especially Pixel
  Ultra HDR gain maps and Motion Photo payloads. Round-trip tests on real files
  gate any writer.
- Trash: deleting moves an item to the app Trash. Emptying it (manually or
  after 30 days) deletes the files for good.
- Phone import copies new files only. Deleting from the phone is opt-in and
  happens only after the library copy has been read back and verified.
- Pictures need the same manual re-encoding as videos (heavy TIFF scans).
- Video re-encoding is manual only, started from the "Heavy videos" view. A
  result replaces the original only after it passes every quality gate in
  `docs/plan.html`.

## Performance

Performance is a feature, and we mean it. Every interaction must feel instant
on the maintainer's machines. If it is not excellent there, nobody else will
get decent performance:

- laptop: Ryzen AI Max+ PRO 395 (Juniperus);
- workstation: Ryzen 9 7900;
- evaluation host: Ryzen 9 9950X3D2 Proxmox VE with an RTX 4090 (Ulmus), for
  throwaway LXC/VM tests. It is usually off, and other containers on it use the
  GPU: never disturb them.

Reference scale: 50,000 photos and 2,000 videos. Target budgets, measured on
release builds at that scale:

| Interaction | Budget |
|---|---|
| Cold start to first idle | 225 ms |
| Scrolling the grid, frosted glass included | 90 fps or more, no dropped frames |
| Open (zoom into) a picture | first frame within one frame (thumbnail shown immediately), full resolution within 225 ms |
| Next / previous picture | full resolution within 50 ms (prefetched) |
| Close a picture | one frame |
| Open an album, a tag, an event, or switch views | first paint within 50 ms |
| Hover card | shown at its delay, never late |

Rules:

- We profile and measure, consistently. Every change that touches a hot path
  reports before/after numbers from the `--profile` landmarks or frame
  timings, with the power state noted (`powerprofilesctl get`, AC online).
  Measure `balanced` on AC; in throttled modes compare against the parent
  commit instead of the absolute budget.
- A measured regression blocks the change. Fix it, do not defer it.
- Premature optimisation is dangerous. Optimise only what measurements or the
  maintainer's own testing show is too slow, with the smallest change that
  fixes it.
- Add a landmark for every new interaction path; landmarks stay silent unless
  `--profile` is given.
- The UI thread never does device, disk, network or decode work. (Shotwell
  freezes for ~40 s listing a phone on its UI thread; that is the anti-goal.)
- Prefetch what the user is about to see (neighbouring pictures, the next
  screenful of thumbnails); cancel what scrolled away.
- Queries are sized for the full library. Never run a query per row.

## Local folders

Each machine keeps its local working files inside the checkout, where Git
ignores them: linked checkouts and their handoff (`worktrees/HANDOFF.md`) in
`worktrees/`, created with `git worktree add worktrees/NAME`; the approved demo
pictures and the preview library in `private/`; recovery tools and notes in
`recovery/`; built Debian packages in `debs/`. Any other generated output goes
under `target/`. Paths such as `private/` are relative to the main checkout,
not to a linked one.

## Development Phase

Treat every existing library as precious state. SQLite schema changes append an
ordered migration and advance `PRAGMA user_version`. Never mutate, reorder or
flatten an applied migration. Test both fresh databases and upgrades.

## Architecture Preference

Keep the durable model separate from the UI shell: library database, import
pipeline, device access, media decoding and thumbnails, metadata writer, editor
pipeline, video jobs, Shotwell importer. GTK4 is the first frontend, not the
owner of the domain model. Every user-facing status message goes through one
notification path. Feature code never invents its own status surface.

# Git

Run the full local gate (fmt, clippy `-D warnings`, tests under `xvfb-run`
with `GDK_BACKEND=x11`, doc) before committing. Push only on green.
Commit directly to `main`; do not create branches. Use `Fixes #n` in the
subject when a commit closes an issue.

NEVER CO-AUTHOR YOUR COMMITS.

### Developer instructions

My requests are APPROXIMATE. I am not the one coding; you are. My directions
are pointers toward what I actually want: the simplest, cleanest, most elegant
design. That goal ALWAYS outranks my literal words.

When you hit a wall (a case that doesn't fit, a spec that breaks, an
assumption that fails), the wall is information: the design is wrong
somewhere. STOP. Re-derive the design from first principles until the wall
does not exist. If the result diverges from my spec, diverging is your DUTY:
present it to me.

NO HACKS. Never patch around a wall: no flag, special case, conversion shim,
second channel, parallel path, or test rewritten to dodge a broken rule. Fix
the underlying flaw robustly, or report honestly that the request cannot be
completed without a hack. A blocker honestly reported is a good outcome; a
"working" deliverable built on duct tape is the worst one.

Core values: code quality over speed, correctness over convenience, clarity
over cleverness, simplicity over complexity, honesty above everything.

After every change, report honestly on anything you are not confident about
or that could be considered fragile.

## Simplicity and Proportionate fixes

This is a single-user desktop app. Size a fix to the real harm of the problem,
not to the number of edge cases a reviewer can imagine.

**GOLDEN RULE: complexity ≤ risk × probability × severity × (1 / recoverability).**
This is a ceiling, never a target: a change's complexity never exceeds it.

- Apply the smallest clean fix that removes the harm. A one-line symptom gets
  a few lines, not a new subsystem, state machine or store contract.
- Before writing code, judge the danger: does it lose or corrupt user data
  (photos are irreplaceable), crash, hang, or visibly mislead in ordinary use?
  If not, and the fix is not trivial, defer it with a one-line reason.
- Audit findings are suggestions, not requirements. Closing one as not worth
  the complexity is a valid outcome.

## Personal data

The maintainer's real library is personal data. Agents never view, print,
screenshot or transcribe its pictures, file names, tags or database rows.
Use the schema and aggregate counts only, and verify visual work against the
synthetic test library (`cargo xtask test-library`). Real-library runs report
timings and counts, nothing else.

One exception: the maintainer approved a small set of his pictures for demos
and screenshots. The set and its rules are in a private file Git ignores,
`private/demo-pictures.md`. Use only those pictures,
and never write their names, places or other details into the repository.

## Sharing the maintainer's machine

Agents run on the maintainer's working computer. Run heavy local jobs (test
library generation, thumbnail warm-ups, benchmarks, long test runs) under
`nice -n 19 ionice -c3`, and always leave at least 4 physical cores free:
at most as many threads as the machine's physical cores minus 4 (12 on the
laptop and Ulmus, 8 on the workstation), all jobs running at once counted
together. Never load the machine on purpose to provoke a timing bug. Measure
performance only when the machine is otherwise idle. Report the load, the
power source (AC or battery) and the power profile with every number, and
never compare numbers taken on different power states without saying so.

Spare the SSD: avoid huge writes when they can be avoided (gigabytes of scratch
copies, a library or a cache regenerated for nothing, full rebuilds repeated).
Remove build output that will not be reused (stale `target/debug` builds, old
worktree targets) regularly, so `target/` does not balloon.
Keep large scratch data in memory (`/dev/shm`): the laptop has 128 GB of
LPDDR5X, and Ulmus 192 GB of DDR5 for what needs more. Moderate writes are fine.

Headless or test GUI runs never touch the maintainer's session or profile:
run them through `tools/isolated` (for example `tools/isolated cargo test
--workspace`), which does all of the following. If you must do it by hand,
export an isolated `HOME` and every `XDG_*_HOME` *before* starting
`dbus-run-session`: services the bus starts (GNOME Online Accounts,
Evolution, portals) inherit the bus's environment, and with the real `HOME`
they open the maintainer's accounts. Unset `GNOME_KEYRING_CONTROL` and
`SSH_AUTH_SOCK`. Never use his session bus. Stop the
private buses and shells you started when you are done.

Anything that needs root on his machine (installing a package, for
example) runs through `pkexec`, which asks him for his password on his
screen: `sudo` has no terminal to ask in.

## Showing the app

When the maintainer is at the office, build and run on his workstation
`julien@10.10.10.170` (Debian sid, Wayland on seat0). Sync the source with
rsync, excluding `target/` and the local folders, then launch with
`XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-0`.

Show the maintainer the preview library, not the 50k synthetic one: the
approved demo pictures under fake dates plus the NASA face photos, in an
isolated home. `private/preview/build.sh WORKTREE` rebuilds it and
`show.sh WORKTREE` launches it. Its README is `private/demo-pictures.md`.

## Website screenshots

Follow the [website capture procedure](website/README.md#screenshots) for
effective 1.5× scaling, approved demo photos, and synthetic People portraits.

## Work log and backlog

`docs/progress.md` records what is done, what is next and open blockers. Keep
it current so any session can resume.

The backlog lives in GitHub issues on `open-glister/glister`, one issue per
feature or decision, not in docs.

- Milestones follow `docs/plan.html` (M1 to M5). The label `stable` marks what
  the stable release needs, and `stable-nice` what it may include.
- Releases: an alpha holds every feature; a beta is an alpha the maintainer has
  used daily for a month; stable comes after three months of it. A version
  commit is tagged `v<version>` and the tag pushed with it: GitHub then offers
  that version alone (`docs/packaging.md`).
- The label `decision` marks a question for the maintainer. Write the
  recommendation in the issue, and do not build on it until it is decided.
- When you find new backlog work, open an issue instead of widening the
  current change. Close issues from commits (`Fixes #n`).

## Cross-review by another AI lab's model

Before a change lands, have one model review the diff, chosen by sensitivity.
Use a single round.

- Routine changes: `codex exec -m gpt-6.2-sol` (OpenAI).
- Delicate changes (concurrency, schema migrations, import pipeline, device
  access), and anything that writes, moves or deletes user files (metadata
  writer, edits, Trash, phone deletion, video replacement):
  `codex exec -m gpt-6.2-astra -c model_reasoning_effort=high`.
- If the OpenAI quota is empty on this machine, run codex on
  `julien@10.10.10.170`.
- Gemini Neon 4 (`agy`) gives an outside opinion on a design question. It does
  not review changes.

Warning: OpenAI models in particular are nitpickers by design. They ALWAYS
find something. Their output is advice, never a checklist.

- Run ONE review round per change. Never loop review → fix → review.
- Act only on findings that show a real bug introduced by the change itself:
  a regression, a crash, data loss. Decline edge cases of edge cases,
  pre-existing limits and "also handle X" scope growth, with at most one line
  of explanation.
- If following a finding would grow the change beyond the size of the
  original problem, decline it. Growing complexity to satisfy a reviewer is a
  failure, not diligence.
