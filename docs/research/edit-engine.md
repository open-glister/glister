# A new edit engine and a best-effort Shotwell reader

The replacement importer reads Shotwell's stored data and produces Glister's editable parameters. Once imported, the editor, thumbnails and export all render the same native edits. The December 8 decision supersedes the older promise of exact compatibility in the plan and editor mockup. [Issue #115 and the maintainer's decision](https://github.com/open-glister/glister/issues/115#issuecomment-7520173510)

## What the importer reads

`PhotoTable.transformations` is a GLib key file. The section and key names below are enough to write the reader independently. For a synthetic Shotwell database, declare the tables and columns needed by the reader from those format facts. [GLib key file format](https://docs.gtk.org/glib/struct.KeyFile.html)

| Input | Meaning in the replacement |
|---|---|
| `[straighten] angle` | Degrees clockwise in the stored image frame. Preserve the angle. |
| `[crop] left, top, right, bottom` | Pixel coordinates on the straightened canvas, before display orientation. Right and bottom are inclusive. With zero angle, a box from (10, 20) to (29, 49) keeps 20 × 30 pixels. A quarter turn for display makes that 30 × 20. |
| `[adjustments] expansion={ 16, 235 }` | Copy the black and white handles as 16 and 235 on the 0–255 scale. The full range is 0–255. Convert the handles to linear values when evaluating a linear-light curve. |
| `[adjustments]` sliders | Shadows 0…32, highlights −32…0. Exposure, contrast, temperature, tint and saturation each run −16…16. Zero is neutral. Accept fractional values such as `exposure=1.5`. |
| `[redeye]` or an external-editor copy | Skip and count each unsupported kind in the import summary. Keep the original photo and any usable adjustments on the same item. Glister's own red-eye tool remains available. |

An existing library gets the conversion by re-running the Shotwell import. Keep the raw text as provenance in `shotwell_items.transformations`. On re-import, refresh the imported baseline underneath a user's native edits. An explicit Revert that clears all edits must still show the original. Undoing the first native edit can reveal the imported baseline again. The library store already distinguishes these states. [Edit precedence and undo](../../crates/library_store/src/photo_edits.rs)

## How close the sliders need to be

These are observed 8-bit RGB values from the Shotwell 0.32.15 **renderer port** at Glister commit `b3883fd`. The probe passed three synthetic pixels and numeric controls directly to the renderer. It exercised no importer or key-file parser. Read each column as an input swatch and each cell as its output, with all other controls at rest.

| Shotwell setting | Dark grey `404040` | Mid-grey `808080` | Muted red `c04040` |
|---|---|---|---|
| Exposure −8 | `303030` | `606060` | `903030` |
| Exposure +8 | `505050` | `a0a0a0` | `f05050` |
| Contrast +8 | `303030` | `808080` | `d03030` |
| Shadows +8 | `5a5a5a` | `979797` | `c84242` |
| Highlights −8 | `363636` | `686868` | `a53737` |
| Temperature +8 | `555515` | `959555` | `d55515` |
| Tint +8 | `305f30` | `709f70` | `b05f30` |
| Saturation +8 | `404040` | `808080` | `ea2a2a` |

Shotwell exposure −8 and +8 correspond to roughly **−0.88 and +0.70 stops** on the mid-grey swatch. Positive Shotwell tint moves grey **towards green**. Choose each ratio against the finished native slider. Check the direction and approximate strength on a grey ramp and a coloured patch. A short lookup table helps if the ratio works near the centre of the slider and misses towards its ends. Differences between swatches at the same setting are part of best-effort import.

## The colour boundary worth checking

Glister's edited decode requests packed 8-bit RGB from glycin. Three synthetic one-pixel PNGs with identical bytes `(128, 64, 32)` came back from glycin 4.0.5 with those same bytes and **different frame colour states**. Their PNG `cICP` fields and expected rounded SDR sRGB outputs are below. Read the frame's colour state before treating its bytes as sRGB. [Current decode path](../../crates/media/src/thumbnail.rs) · [glycin colour modes](https://gnome.pages.gitlab.gnome.org/glycin/libglycin/enum.ColorMode.html) · [PNG cICP definition](https://www.w3.org/TR/png-3/#11cICP)

| Input colour encoding | cICP bytes | Expected sRGB |
|---|---|---|
| sRGB | 1, 13, 0, 1 | (128, 64, 32) |
| Display P3 | 12, 13, 0, 1 | (138, 59, 21) |
| Linear sRGB | 1, 8, 0, 1 | (188, 137, 99) |

For native edits, bring the input into linear sRGB floats once. Exposure multiplies by `2^stops`. White balance uses per-channel gains. A quick exposure check is that sRGB grey 128 becomes **176** at +1 stop. For saturation, convert linear RGB to OKLab, scale `a` and `b` together while holding `L` fixed, then convert back. Preserve values below zero and above one through editing. Bring the result into the output gamut, encode and round once. [W3C sRGB transfer functions](https://www.w3.org/TR/css-color-4/#predefined-sRGB) · [Ottosson on OKLab and saturation](https://bottosson.github.io/posts/oklab/)

The current `glister:` XMP namespace ends in `/edits/1.0/` and stores Shotwell units. Give native units a distinct version so an old sidecar's `Exposure=8` cannot be read as eight stops during a rebuild. The existing Camera Raw mirror applies only to a crop with zero straightening and known stored dimensions. Change the edited-thumbnail rendering version when the new renderer lands. [Sidecar reader](../../crates/media/src/metadata/xmp.rs) · [Sidecar writer](../../crates/metadata_writer/src/sidecar.rs)
