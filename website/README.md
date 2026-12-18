# Glister website

Open `index.html` in a browser to review the site locally. The HTML, CSS and
relative assets work without a build tool or internet connection. The page
follows the operating system’s light or dark preference.

## Publish

[GitHub Pages](https://open-glister.github.io/glister/) publishes the static
artifact built by [the website workflow](../.github/workflows/pages.yml).
Changes under `website/` on `main` trigger a build and deployment. The same
workflow can also be started manually.

The download buttons link
`https://github.com/open-glister/glister/releases/latest/download/<name>`,
which GitHub redirects to that file in the newest release; the release
workflow keeps the file names the same in every release
([packaging](../docs/packaging.md#releases)).

## Screenshots

1. Use the approved Artsy demo copies and the public-domain photos in the
   [showcase sources](../docs/showcase-sources.md). Stage anonymous copies with
   source metadata removed. Assign every Artsy photo the same fictional
   calendar day with distinct times for ordering. Set the staged file times
   and the manifest’s `captured` and `file_time` to match.
2. Run `cargo xtask synthetic-shotwell --library DIR --out DB` using the
   [manifest schema](../xtask/src/synthetic_shotwell.rs). In one
   [isolated session](../tools/isolated), run
   `glister --library-root DIR --import-shotwell DB`, then open Glister.
   Confirm that the staged Artsy photos share a date. For People, use a
   separate synthetic library with the [portrait sheets](../docs/showcase-sources.md#synthetic-portraits).
   Run `glister --people-scan` in that session before opening People.
   With a source build, put the face worker beside the Glister binary and pass
   `--models DIR` to the scan and app. The Debian package includes them.
   See the [model setup](../docs/models.md).
   The scan pauses on battery: capture People on mains power. Give the
   synthetic database tags that suit the pictures: the generated ones are
   drawn at random.
3. For effective **1.5×** scaling, run Glister at `GDK_SCALE=2` in a temporary
   copy of `tools/isolated` with a 2560×1600 Xvfb screen, then resize the
   capture to 75%. `GTK_THEME=Adwaita:dark` gives the dark appearance, which
   no desktop setting reaches there. The window fills the screen for the
   timeline, Square and tag captures; `xdotool windowsize` makes it smaller
   for People, the viewer and the export card (it keeps its minimum height:
   check the size it took before cropping). Scroll the Mosaic timeline until
   photo colours show through the frosted header. In the viewer, move the
   pointer just before capturing: the header hides after a second.
4. Save WebP captures in `assets/`. Trim the 10 px frame around the captured
   window. The export card opens inside the viewer (Ctrl+Shift+E).
   `social-preview.png` is the timeline capture at 1200×746. Update the image dimensions and alt text
   in `index.html` when you replace a screenshot.

Keep page structure and reusable presentation aligned with the sibling project
sites. Sustain’s reference implementation lives in its checkout’s `website/`
directory.
