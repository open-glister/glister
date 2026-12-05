# Capture modes: Night Sight, Portrait and Screenshot signals

Status: implemented, 2026-12-05 (issue #12). Code: `crates/media/src/metadata.rs` (XMP and
EXIF signals), `crates/media/src/metadata/names.rs` (file names). Ultra HDR, Motion Photo and
panorama are detected from their payloads or XMP, as the metadata module describes.

Rule: a false positive is worse than a miss. A mode is set only from a value a source shows a
camera or system writing, matched exactly. A file name counts only when the camera metadata agrees
with the program that writes such names. Evidence was read on 2026-12-05; none of it comes from
the maintainer's library.

## Night Sight

- XMP `GCamera:SpecialTypeID` (namespace `http://ns.google.com/photos/1.0/camera/`), an `rdf:Bag`
  (ExifTool: `string+`) whose item is
  `com.google.android.apps.camera.gallery.specialtype.SpecialType-NIGHT`. Google Photos reads it
  for its Night Sight badge. Sources: ExifTool's Google tags
  (<https://exiftool.org/TagNames/Google.html>, GCamera table); the `rdf:Bag` form in an XMP dump,
  ente issue 7095 (<https://github.com/ente/ente/issues/7095>, value `SpecialType-PHOTOSPHERE`);
  the `NIGHT` value in the Pixel-Camera mod's v1.1.3 notes, which tag Night Sight and Auto Night
  Sight photos with it to get the official badge
  (<https://github.com/Akshayykadam/Pixel-Camera/releases>).
- File name, Google Camera 7.5 and later: `PXL_YYYYMMDD_HHMMSSmmm.NIGHT.jpg`, for example
  `PXL_20200820_143015285.NIGHT.jpg` (<https://9to5google.com/2020/08/20/google-camera-7-5-pxl/>).
  Read only with EXIF make `Google`, as dot-separated upper-case tags after the timestamp, one of
  them exactly `NIGHT`, and a `.jpg` or `.jpeg` extension.
- Undetected: other makers' night modes (no documented, maker-neutral field), Apple's Night mode
  (no documented field found), Pixel RAW (`.dng`) companions, and pre-7.5 Pixel names.

## Portrait

- XMP `GCamera:SpecialTypeID` item
  `com.google.android.apps.camera.gallery.specialtype.SpecialType-PORTRAIT`. Source: a Pixel 3a XL
  portrait cover in nextcloud/photos issue 298 (<https://github.com/nextcloud/photos/issues/298>),
  next to its `GDepth` depth map.
- File name: `PXL_….PORTRAIT.jpg`, and `PORTRAIT-01` (blurred cover) or `PORTRAIT-02` (original)
  in `PXL_20200820_143019420.PORTRAIT-01.COVER.jpg` (9to5Google above). Same make and extension
  conditions as Night Sight; tags `PORTRAIT` or `PORTRAIT-` with two digits.
- Not used:
  - `GDepth:*` or Dynamic Depth alone: a depth map is not portrait mode. Pixels can save depth for
    ordinary photos ("social media depth features"; known, not re-verified here).
  - Apple's HEIC depth or portrait-matte auxiliary images: from the iPhone 15 (iOS 17) the camera
    records depth in Photo mode when it sees a person, to allow a portrait later (Apple's
    announcement; not re-verified here), so these images do not prove a portrait shot.
  - Motorola's `SpecialTypeID` (storytold/lightcraft issue 4815 shows only a truncated
    `…Portrait`): its exact value is unknown.
  - Pre-7.5 Pixel names (`00100lrPORTRAIT_00100_BURST…_COVER.jpg`): the cover carries the XMP
    signal; the plain original in the same folder stays undetected.

## Screenshot

Every rule needs a file with neither an EXIF camera make nor a model: a camera's photo named or
commented like a screenshot is none.

- EXIF `UserComment` or XMP `exif:UserComment` exactly `Screenshot`: macOS and iOS write it on
  screenshots. Sources: The Eclectic Light Company, "How macOS can ignore and hide metadata"
  (<https://eclecticlight.co/2026/05/06/how-macos-can-ignore-and-hide-metadata/>): the comment
  "had been set by macOS to Screenshot"; shotsift (<https://github.com/mraad/shotsift>) detects
  iPhone screenshots by the same EXIF field. The XMP form is a language alternative by the XMP
  specification; every language's value and the simple form are read.
- Android System UI (AOSP `ImageExporter.java`,
  <https://android.googlesource.com/platform/frameworks/base/+/refs/heads/main/packages/SystemUI/src/com/android/systemui/screenshot/ImageExporter.java>):
  `Screenshot_%1$tY%<tm%<td-%<tH%<tM%<tS.%2$s`, so `Screenshot_20201215-090626.png`, or
  `…-display-1.png` on a connected display; the extension is `png`, `jpg` or `webp`. Its EXIF has
  `Software`, dates and a unique id, no make or model.
- GNOME Shell (`js/ui/screenshot.js`, <https://github.com/GNOME/gnome-shell>): `Screenshot from %s`
  (42 to 44) and `Screenshot From %s` (later), with `%Y-%m-%d %H-%M-%S`, then `-1`, `-2`… when the
  name is taken, then `.png`. The French translation (`po/fr.po`) is `Capture d’écran du %s`, with
  U+2019; an ASCII apostrophe is not matched.
- Undetected: Samsung's names with an app suffix (`Screenshot_20201215-090626_Chrome.jpg`, no
  primary source), macOS and Windows names (macOS has the comment instead), KDE Spectacle,
  translations other than French, gnome-screenshot's older colon form.

## Where names are read

The facts reader (`crates/app/src/facts.rs`) gets the name the file has in the library, not the
temporary copy's: the folder or phone import passes the source file's name, a replacement the name
it is given. When the import makes a name unique (`-1` before the extension), a Pixel tag becomes
`NIGHT-1`: the import still reads the source's name, but a later re-read of that file, after it
changes on disk, no longer finds the tag.
