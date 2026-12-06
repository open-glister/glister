# Glister website

Open `index.html` in a browser to review the site locally. The HTML, CSS and
relative assets work without a build tool or internet connection. The page
follows the operating system’s light or dark preference.

## Publish

[GitHub Pages](https://open-glister.github.io/glister/) publishes the static
artifact built by [the website workflow](../.github/workflows/pages.yml).
Changes under `website/` on `main` trigger a build and deployment. The same
workflow can also be started manually.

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
3. For effective **1.5×** scaling, run Glister at `GDK_SCALE=2` in a temporary
   copy of `tools/isolated` with a 2560×1600 Xvfb screen, then resize the
   capture to 75%. Scroll the Mosaic timeline until photo colours show
   through the frosted header.
4. Save WebP captures in `assets/`. Trim the captured window frame on the
   laptop hero so the image meets the even bezel directly. Keep standalone
   windows as captured. In bare Xvfb, use `xdotool getwindowgeometry` and
   `xdotool windowmove` to centre the export dialog over the viewer before
   capturing the composed window. Update the image dimensions and alt text
   in `index.html` when you replace a screenshot.

Keep page structure and reusable presentation aligned with the sibling project
sites. Sustain’s reference implementation lives in its checkout’s `website/`
directory.
