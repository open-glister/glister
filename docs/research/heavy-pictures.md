# Heavy pictures: re-encoding large scans — design study

Status: research, 2026-12-03. Nothing here is implemented or decided. Plan context: issue #65,
`docs/plan.html` §1 ("Heavy pictures") and §5 (the video gates this feature mirrors),
`docs/research/metadata-writer.md` (safe replace), issue #27 (sidecars, Flatten).

Evidence labels: **measured** (run here on public files, §6), **published** (cited source),
**inference** (reasoned, not verified). Experiments ran on Juniperus, on AC, `balanced` profile,
under `nice -n 19 ionice -c3` with at most 16 threads. The machine was not idle (load average 4 to
10 from other work), so timings are indicative; sizes and bit-exactness are not affected.

## 0. Summary

- **Default target: lossless JPEG XL, effort 7** (`cjxl -d 0 -e 7`). Measured on six public scans of
  photographic prints, it is the smallest lossless format in 7 of 8 cases (WebP wins one by half a
  point): **30–53 % of the TIFF at 8 bits and 15–59 % at 16 bits** (§1.2). Every result decoded bit
  for bit at 8 and 16 bits, through glycin (Glister's decoder) and ffmpeg, with the ICC profile
  byte-identical through glycin. It is the only candidate that is lossless at 16 bits and still
  smaller than PNG or Deflate TIFF: WebP is 8-bit only and AVIF stops at 12 bits.
- **No lossy option** (recommendation). Lossy JPEG XL at distance 0.5 is 3–10 % of the TIFF, but
  on a grainy print it smooths the grain (SSIM 0.90, measured). A scan is the archival copy of a
  print, and lossless already halves it. If lossy is ever wanted, §2.3 gives the settings and gate.
- **Encoder: `cjxl` from Debian's `libjxl-tools`, run as a subprocess.** Glister decodes the TIFF,
  writes the pixels as PPM/PGM and the metadata as separate files, and passes them with
  `-x icc_pathname=… -x exif=… -x xmp=… --compress_boxes=0` (published, cjxl 0.13 man page [1]).
  `cjxl` cannot read TIFF itself [1]. The Rust wrapper `jpegxl-rs` cannot set an ICC profile or the
  orientation (published, from source [2]), and glycin's JPEG XL creator is 8-bit lossy only
  (measured, loader configuration). A new runtime dependency needs the maintainer's approval (Q1).
- **Gates**: a TIFF structure allowlist read by Glister itself, then bit-exact pixels through
  glycin, then metadata read back, then a minimum saving of **5 MB and at most 75 %** of the
  original. The allowlist is not optional: glycin silently decodes only the first page of a
  multi-page TIFF and converts CMYK to RGB (measured), so a pixel comparison through glycin alone
  would approve a file that lost data.
- **Replacement**: the same database row moves to `photo.jxl`, so albums, tags, events, faces and
  the Shotwell mapping follow. The TIFF goes to the app Trash for 30 days as a "replaced original".
  A journaled sequence leaves either the old or the new state after any crash (§3.3).
- **View**: TIFF and BMP photos of at least 1 byte per pixel, largest first, with a conservative
  estimate of the saving from one aggregate query (§4).
- **Prerequisite found**: Glister's metadata reader returns nothing for JPEG XL today
  (`crates/media/src/metadata.rs`, `ImageFormat::Jxl => (None, None)`). It must read the `Exif` and
  `xml ` boxes before any file is converted, or a facts re-read would blank dates and camera facts.

## 1. Target format

### 1.1 Test files

Six real print scans cover the axes asked for: 8 and 16 bits, with and without ICC, uncompressed
and LZW. Each came from Wikimedia Commons into its own fresh `/tmp` directory, its SHA-1 checked
against the Commons API (§6). Three variants were derived from them: D without its ICC profile, B
and E converted to greyscale.

| Id | Print | Pixels | Layout | ICC | Metadata |
|---|---|---|---|---|---|
| A | gelatin silver print (NINO, Leiden) | 2749×2113 | RGB 8-bit, uncompressed, 600 ppi | eciRGB v2 | EXIF, XMP |
| B | Lewis Hine print (LoC) | 5000×3439 | RGB 8-bit, uncompressed, 700 ppi | none | Artist only |
| C | albumen print, c. 1860 (KITLV, Leiden) | 5433×6750 | RGB 8-bit, LZW, 600 ppi | none | none |
| D | hand-coloured albumen stereo card | 5102×2580 | RGB 16-bit, 720 ppi | Adobe RGB | EXIF, XMP, IPTC-IIM, Photoshop IRB |
| E | gelatin silver print (NPG) | 3654×4891 | RGB 16-bit, 400 ppi | Adobe RGB | EXIF, XMP, IPTC-IIM, Photoshop IRB |
| F | albumen carte de visite (LoC) | 3948×6714 | RGB 16-bit, 1600 ppi | Adobe RGB | EXIF, XMP, IPTC-IIM, Photoshop IRB |

D's 16-bit samples take only 193 distinct values (measured): it is 8-bit data in a 16-bit file, a
common result of editing. E (8,946 values) and F (28,679) carry real 16-bit detail.

### 1.2 Size (measured)

Output size as a percentage of the original file. All lossless results decoded bit for bit.

| File | JXL e7 | JXL e3 | JXL e9 | WebP lossless | AVIF lossless | PNG (zlib 9) | TIFF Deflate + predictor |
|---|---|---|---|---|---|---|---|
| A 8-bit, ICC | **29.8 %** | 32.1 % | 29.6 % | 32.7 % | 55.7 % | 49.7 % | 50.7 % |
| B 8-bit | 52.7 % | 54.5 % | 52.7 % | **52.2 %** | 53.8 % | 55.7 % | 64.2 % |
| C 8-bit, LZW source | **36.5 %** | 39.8 % | 35.8 % | 40.6 % | 45.2 % | 47.2 % | 55.6 % |
| D 16-bit (posterised), ICC | **15.3 %** | 67.5 % | 15.1 % | — | — | 48.6 % | 38.7 % |
| E 16-bit, ICC | **54.1 %** | 64.3 % | 54.6 % | — | — | 76.1 % | 72.4 % |
| F 16-bit, ICC | **58.7 %** | 59.9 % | 59.1 % | — | — | 75.6 % | 76.3 % |
| B greyscale 8-bit (derived) | **42.3 %** | 42.5 % | 42.0 % | 43.8 % | 45.0 % | 46.5 % | 55.4 % |
| E greyscale 16-bit (derived) | 72.6 % | **71.9 %** | 73.3 % | — | — | 83.4 % | 84.7 % |

Findings:

- Effort 7 is the right default. Effort 9 gains at most 0.7 points, and is larger on E and F, for
  2–5× the time. Effort 3 loses badly on posterised 16-bit data (D: 67.5 % against 15.3 %),
  probably because low efforts skip the palette and channel-compaction searches (inference).
- WebP lossless is close to JPEG XL on 8-bit files (from 0.5 points smaller to 4 points larger)
  but cannot hold 16 bits. Lossless AVIF is the largest modern format and is limited to 12 bits.
- Greyscale is not a free saving: B as an 8-bit grey file is 7.3 MB against 27.2 MB for RGB, but
  the conversion itself is lossy (a toned print loses its tone). Glister must keep the channels it
  finds.

Lossy results, for reference (§2.3). Quality is PSNR / SSIM against the original at its own bit
depth, on files without ICC or where the decoder kept the colour space (see the pitfall in §2.3):

| File | JXL d 0.5 | JXL d 1 | AVIF crf 10, 4:4:4 10-bit | JPEG q95 4:4:4 (8-bit) |
|---|---|---|---|---|
| B 8-bit, grainy | 9.4 %, 37.1 dB / 0.900 | 4.0 %, 36.4 dB / 0.882 | 7.2 %, 38.8 dB / 0.926 | 14.8 %, 38.2 dB / 0.924 |
| C 8-bit | 7.0 %, 45.9 dB / 0.982 | 3.3 %, 44.2 dB / 0.976 | 2.4 %, 44.7 dB / 0.976 | 11.5 %, 46.0 dB / 0.982 |
| D 16-bit, ICC removed | 4.7 %, 45.0 dB / 0.986 | 2.5 %, 42.4 dB / 0.975 | 2.3 %, 43.1 dB / 0.976 | 6.2 %, 44.5 dB / 0.983 |
| B greyscale 8-bit | 22.6 %, 47.5 dB / 0.988 | 10.9 %, 44.2 dB / 0.975 | 11.4 %, 44.7 dB / 0.977 | 24.2 %, 45.7 dB / 0.983 |

SSIMULACRA2 and butteraugli could not be run: the tools (`ssimulacra2`, `butteraugli_main` in
Debian's `libjxl-devtools`) are not installed, and building them was not permitted here.

### 1.3 Time and memory (measured)

Encode through libjxl 0.13 (ffmpeg's `libjxl` encoder: the same library as `cjxl` 0.13, and
presumably the same defaults; the TIFF decode is included). Decode through glycin, Glister's own
path: wall time to the first full frame, median of five, the sandboxed loader included.

| File (megapixels) | TIFF decode | JXL e7 encode | JXL e7 decode | WebP encode / decode | PNG decode |
|---|---|---|---|---|---|
| A 8-bit (5.8 MP) | 83 ms | 0.6 s, 426 MiB | 89 ms | 2.2 s / 114 ms | 69 ms |
| B 8-bit (17.2 MP) | 195 ms | 1.4 s, 525 MiB | 272 ms | 4.9 s / 369 ms | 138 ms |
| C 8-bit (36.7 MP) | 705 ms | 3.3 s, 692 MiB | 647 ms | 15.9 s / 786 ms | 461 ms |
| D 16-bit (13.2 MP) | 313 ms | 1.3 s, 552 MiB | 236 ms | — | 290 ms |
| E 16-bit (17.9 MP) | 419 ms | 2.8 s, 724 MiB | 1,163 ms | — | 964 ms |
| F 16-bit (26.5 MP) | 1,536 ms | 3.6 s, 889 MiB | 1,565 ms | — | 1,180 ms |

- Peak encoder memory grew from 426 MiB (5.8 MP) to 889 MiB (26.5 MP), ffmpeg's decoded TIFF
  included. One job at a time keeps the worst case near 1 GiB.
- Opening a converted scan takes 0.7 to 2.8 times as long as opening the TIFF. Both exceed the
  viewer's 100 ms budget for large scans, before and after conversion: an existing viewer limit
  that this feature makes somewhat worse on some files (E).
- glycin returns `R16g16b16` for 16-bit TIFF and JPEG XL alike, so a 16-bit comparison is possible
  through the same API.

### 1.4 Support (Debian testing/sid, 2026-12-03)

| Software | JPEG XL | WebP | AVIF | Source |
|---|---|---|---|---|
| glycin 2.2.3 loaders | read; create 8-bit lossy only | read; create 8-bit | read; create 8-bit | measured, `/usr/share/glycin-loaders/2+/conf.d` |
| gdk-pixbuf 2.44.8 | yes (built against glycin, plus `libjxl-gdk-pixbuf`) | yes | yes | measured, library strings and loader cache |
| Loupe 51.2 | yes | yes | yes | inference (uses glycin) |
| Shotwell 0.32.15 | yes, since 0.32.0 | yes | yes | published, Shotwell NEWS |
| digiKam 9.1.0 | yes | yes | yes | inference from Debian dependencies (`libjxl0.13`, `libheif1`, `libavif16`) |
| darktable 5.4.1 | yes | yes | yes | inference from Debian dependencies (`libjxl0.13`, `libavif16`, `libwebp7`) |
| Immich | yes; 3.4 adds JXL output and mobile decoding | yes | yes | published [3, 4] |
| Chromium 156 / Chrome ≥ 155 | yes, by default since October 2026 | yes | yes | published [5] |
| Firefox ≥ 158 | yes, by default since October 2026 | yes | yes | published [5]; Debian's `firefox-esr` 153 predates it |
| Safari ≥ 17 | yes | yes | yes | published [5] |

### 1.5 Encoders in Debian

| Encoder | Debian package | Notes |
|---|---|---|
| `cjxl` / `djxl` | `libjxl-tools` 0.13.0-1 | not installed here. Reads PNG, PPM/PGM/PAM, JPEG, GIF, EXR, not TIFF [1]. `-x icc_pathname/exif/xmp` supply ICC and metadata to raw input. `--compress_boxes=0` keeps metadata boxes uncompressed |
| `ssimulacra2`, `butteraugli_main` | `libjxl-devtools` 0.13.0-1 | not installed; needed only for a lossy gate |
| `jpegxl-rs` / `jpegxl-sys` | `librust-jpegxl-rs-dev` 0.14.0, `librust-jpegxl-sys-dev` 0.12.1 | safe API has no ICC-profile or orientation setter [2]; the sys crate needs `unsafe` |
| `jxl-oxide` | `librust-jxl-oxide-dev` 0.12.6 | pure-Rust decoder only |
| `cwebp`, `image-webp` | `webp` 1.6.0, `librust-image-webp-dev` 0.2.4 | 8-bit only |
| `avifenc`, `ravif` | `libavif-bin` 1.4.2, `librust-ravif-dev` 0.13.0 | ≤ 12 bits |
| `oxipng`, `png` | `oxipng` 10.2.1, `librust-png-dev` 0.18.1 | |

### 1.6 JPEG reconstruction

Not measured: `cjxl` is not installed and ffmpeg decodes JPEG to pixels. libjxl reports about 20 %
smaller files with bit-exact reconstruction of the original JPEG (published [6]). It concerns
JPEGs, not the TIFF scans of #65; a separate issue should decide whether the JPEG library is ever
transcoded.

### 1.7 Recommendation

Lossless JPEG XL, effort 7, container format, uncompressed `Exif` and `xml ` boxes, through `cjxl`
from `libjxl-tools` (Recommends in Glister's Debian package; the "Heavy pictures" view explains
when it is missing). Alternatives if a subprocess is unwanted: add `icc_profile` and `orientation`
to `jpegxl-rs` upstream (a small change; GPL-3.0, compatible) and wait for Debian, or call
`jpegxl-sys` from a new audited `unsafe` module.

## 2. Quality gates

All gates run before the original is touched. Any failure keeps the original and reports why.

### 2.1 Eligibility, read by Glister from the TIFF structure

| Rule | Why (evidence) |
|---|---|
| One image: no next IFD, no `SubIFDs` (330), `NewSubfileType` 0 | glycin returned page 1 of a two-page TIFF without error (measured) |
| `PhotometricInterpretation` RGB (2) or BlackIsZero (1); 1 or 3 samples; 8 or 16 bits; unsigned integer; `PlanarConfiguration` 1 | glycin converted a CMYK TIFF to RGB without error and returns float TIFFs as `R32g32b32Float` (measured) |
| No alpha (`ExtraSamples`, 338), for now | JPEG XL stores alpha, but glycin returned `R8g8b8a8` for both associated and unassociated alpha (measured), so the gate cannot tell them apart. Scans rarely have alpha (inference) |
| No Photoshop layers (`ImageSourceData`, 37724) | they would be lost |
| Every other tag maps to the target (§2.4) or the file is refused | AGENTS.md: preserve every structure the app does not own |
| `Orientation` 1 | scans are stored upright (all six samples); a different value needs a codestream orientation that `cjxl` sets only from JPEG input (inference) |
| Compression: none, LZW, Deflate, PackBits | common in scans and handled by both glycin's `tiff` crate and libtiff (inference); JPEG-in-TIFF is already lossy and small |

### 2.2 Lossless: pixel identity

Decode the original and the candidate through glycin with ICC conversion and transformations off,
then compare memory format, width, height and every pixel byte at the original depth. Measured: all
49 lossless outputs were identical through ffmpeg, and the 36 from files A–F also through glycin.
glycin is also what Loupe, Shotwell (through gdk-pixbuf, built on glycin) and Glister display.
Because both sides use glycin, §2.1 is what protects against a decoder that misreads the TIFF.
Test fixtures should add libtiff (ImageMagick) as an independent oracle in `xtask`, as
`metadata-writer.md` does with ExifTool.

### 2.3 Lossy (only if offered)

- Settings: JPEG XL distance 0.5, effort 7. Published scale: SSIMULACRA2 90 is "visually lossless
  … in a flicker test at 1:1", typical of `cjxl -d 0.5` [7].
- Gate: SSIMULACRA2 ≥ 90 (Debian `libjxl-devtools`), or butteraugli distance ≤ 1.0, one
  just-noticeable difference in libjxl's units [1]. The video gates in `docs/plan.html` §5 have no
  perceptual metric (packet counts, audio hashes, duration, a clean decode), so this would be new.
- Pitfall (measured): a lossy JPEG XL (distance 1) made from A, which has an eciRGB profile,
  decodes through ffmpeg to BT.2020 primaries with an sRGB curve and no profile. Compared naively
  with the eciRGB original it scores PSNR 30.8 dB; converted to a common space, 36.9 dB. glycin attaches a
  synthesised 536-byte profile instead. The metric must compare colour-managed images.
- Grain: on the grainy Hine print, distance 0.5 scored SSIM 0.900 while the clean albumen print
  scored 0.982 (measured). Grain is the print's surface, which argues against lossy for scans.

### 2.4 Metadata carried over

| In the TIFF | In the JPEG XL | Check after encoding |
|---|---|---|
| ICC profile (34675) | codestream ICC, compressed losslessly | byte-identical through glycin (measured: 1992 B eciRGB, 560 B Adobe RGB) |
| EXIF: IFD0 descriptive tags (Make, Model, Artist, Copyright, ImageDescription, DateTime, Software), the EXIF IFD and the GPS IFD | `Exif` box, uncompressed: a new TIFF-structured block holding only those IFDs, without strip offsets or image-structure tags | Glister's reader and kamadak-exif read the same values |
| Resolution (282, 283, 296) | `XResolution`, `YResolution`, `ResolutionUnit` in the `Exif` IFD0; the XMP keeps whatever it already says. JPEG XL has no DPI field (published [8]) | same DPI read back |
| Orientation (274) | codestream orientation and EXIF `Orientation`, both 1 (§2.1) | glycin reports no transformation |
| XMP (700) | `xml ` box, byte for byte, uncompressed | identical bytes |
| IPTC-IIM (33723) | none: JPEG XL has no IIM box. Carried only through XMP | every IIM dataset with an IPTC-XMP equivalent present in the XMP, else refuse (Q3) |
| Photoshop IRB (34377) | none | dropped or refused (Q3) |
| Any other tag | — | refuse |

Two measured cautions: ffmpeg writes the whole TIFF IFD0, strip offsets included, as a
**Brotli-compressed** `brob` Exif box and drops the XMP. Many readers ignore `brob` boxes
(published [9]). Hence `--compress_boxes=0` and an `Exif` block built by Glister. On the three
Photoshop files, every IIM dataset (caption, title, keywords, date, copyright, headline, by-line)
had its XMP counterpart (measured), so the IIM rule above passes on files written by Photoshop.

The test files also show how loose real TIFF metadata is: A stores `DateTimeOriginal` (36867)
directly in IFD0 (measured). The writer should copy known EXIF tags from wherever they sit into
their proper IFD, and refuse tags it does not know.

### 2.5 Minimum saving

Keep the result only if it saves **at least 5 MB and is at most 75 % of the original**: the
videos' ratio, with a floor scaled to pictures. On the six scans, the saving ranged from 12 MB (A)
to 67 MB (D, F), and every JPEG XL result passed, the derived 16-bit grey file included (72.6 %).
The rule rejects small 300-ppi scans (about 6 MB, saving 3 MB: inference from the measured 0.9–1.6
bytes per pixel). Each replacement rewrites backups and changes the file other programs see, so a
few-megabyte saving is not worth it (Q5).

## 3. Replacement and library consistency

### 3.1 What changes

- **Path**: `photo.tif` becomes `photo.jxl` in the same directory, in both management modes. If
  `photo.jxl` exists on disk or in the database, refuse rather than invent a name.
- **Database**: the same `media_items` row keeps its id, so albums, tags, events, favourites,
  faces and the Shotwell mapping stay attached (`shotwell_items` maps Shotwell rows to `item_id`;
  "Glister's own path may change without breaking the mapping", `schema.rs`). Update
  `relative_path`, `file_size`, `mime_type`, and set `file_facts_read = 1`. Otherwise a later
  Shotwell import overwrites size and type with the TIFF's values, because `update_file_facts`
  writes Shotwell's values while `file_facts_read = 0` (`shotwell.rs`). Pixel size and orientation
  are unchanged.
- **Shotwell**: Glister never writes Shotwell's database. Shotwell keeps pointing at `photo.tif`
  and shows it missing once the TIFF is deleted. A re-import still updates the right item.
- **Thumbnails and face crops**: keyed by item id and fingerprinted by size and mtime
  (`crates/media/src/cache.rs`), so they miss once and re-render. The app's in-memory path map
  must be refreshed through the normal notification path.
- **XMP sidecar** (#27, naming not decided): with `photo.tif.xmp` naming (darktable, digiKam), the
  sidecar is regenerated as `photo.jxl.xmp` from the database, which is its source of truth, and
  the old one leaves with the original. With `photo.xmp` naming (Lightroom) the name survives, but
  a scan folder holding `photo.tif` and its `photo.jpg` derivative would share one sidecar.
  Recommendation: `photo.<ext>.xmp` (Q6).
- **Original**: today's Trash marks a row (`trashed_at_unix`), but the row now belongs to the new
  file. A small table `replaced_originals (item_id, relative_path, file_size, replaced_at)` lists
  them in the Trash. Emptying (manually or after 30 days) deletes the file; "Restore" swaps the
  row back and sends the JPEG XL to the Trash. The original stays in place until then, as trashed
  items do, so the space is freed only when the Trash empties (Q4).

### 3.2 Risks

- **Silent data loss through a decoder that reads the TIFF wrongly**, which a self-consistent
  comparison would approve. Measured with glycin for multi-page and CMYK files. Mitigation: §2.1
  allowlist, an independent decoder in the test suite, and 30 days in the Trash.
- **Metadata loss** that pixels cannot reveal: IIM, Photoshop resources, unknown private tags.
  Mitigation: §2.4 refuses what it cannot map; the maintainer decides IIM and IRB (Q3).
- **Other programs**: tools that cannot read JPEG XL lose the picture (Firefox ESR 153, older
  systems, some services); external links to `photo.tif` break. Shotwell's library shows the TIFF
  missing.
- **Concurrent edits**: another program writing the TIFF during the job. Mitigation: the held file
  descriptor and fingerprint check from `metadata-writer.md` §5.
- **Disk space** during the job: the candidate file plus a PPM of up to the raw pixel size (159 MB
  for F) in the cache directory. Preflight checks free space.
- **Hard links, symlinks, foreign owners, network filesystems**: refused, as in
  `metadata-writer.md` §5.

### 3.3 Sequence and crash safety

One serial background writer, the same one that writes sidecars and moves files, runs the job.

| Step | Action | A crash here leaves |
|---|---|---|
| 1 | Preflight (§2.1, filesystem, space, `photo.jxl` absent); record dev, inode, size, mtime | nothing changed |
| 2 | Commit a journal row: item, old path, new path, state `encoding` | original intact; startup deletes the temporary files and clears the row |
| 3 | Encode to `.photo.jxl.glister-XXXXXX` in the target directory; `fsync` | as step 2 |
| 4 | Gates §2.2–2.5 on the temporary file; check the original's fingerprint is unchanged; store the candidate's SHA-256 in the journal (`verified`) | as step 2 |
| 5 | Link the temporary file to `photo.jxl` without overwriting (`renameat2` `RENAME_NOREPLACE`), `fsync` the directory | both files, database on the TIFF; startup finds `photo.jxl` with the journaled hash and resumes at step 6, or deletes it if the hash differs |
| 6 | One transaction: row → `photo.jxl` and new facts, `replaced_originals` row, journal row deleted | committed: new state. Not committed: as step 5 |
| 7 | Write the sidecar for the new name | sidecar rewritten at startup from the database (idempotent) |
| 8 | Days later, emptying the Trash deletes `photo.tif` and its sidecar | the Trash's own deletion path |

The file watcher must ignore the writer's own `photo.jxl` until step 6 commits, or a folder scan
would import it as a new item.

## 4. The "Heavy pictures" view

- **Candidates**: photos not in the Trash, `mime_type` `image/tiff` (Glister already gives raw
  files no TIFF type, `facts.rs`) or `image/bmp`, at least 1 byte per pixel
  (`file_size >= width * height`). JPEG-in-TIFF falls below 1 byte per pixel; uncompressed 8-bit
  RGB is 3, 16-bit RGB 6. PNG is a decision (Q7):
  JPEG XL saved 5 % to 69 % over PNG here (measured, §1.2).
- **One query**, sized for the full library: count and total size of candidates, sorted by
  `file_size` descending. No per-row work, no file access.
- **Estimate shown before running**: "about X GB or more", using a 60 % result ratio, the
  worst real-scan value measured (F, 58.7 %). The real figure comes from the gates, file by file.
  `docs/plan.html` counts 249 TIFF and 20 BMP files in the current library.
- **Running**: one file at a time, as a background job with progress, under the thread cap, about
  1 GiB peak. Each file ends "Replaced", "Kept: saving too small" or "Refused: reason".

## 5. Decision questions for the maintainer

- **Q1. Encoder dependency.** Lossless JPEG XL needs an encoder that sets an ICC profile. The
  cleanest option is Debian's `cjxl` (package `libjxl-tools`) run as a subprocess, added as a
  Recommends of Glister's package. The alternatives are a change to the `jpegxl-rs` crate upstream
  (then waiting for Debian to package it), or calling libjxl's C API from a new audited `unsafe`
  module. Do you approve `libjxl-tools` as a runtime dependency (recommended)?
- **Q2. Lossy option.** Lossless JPEG XL makes scans 15–59 % of their size; lossy JPEG XL at
  distance 0.5 makes them 3–10 % but smooths print grain. Should Glister offer lossless only
  (recommended), or also a lossy choice gated by SSIMULACRA2 ≥ 90?
- **Q3. TIFF-only metadata.** Scans exported by Photoshop carry an IPTC-IIM block and a Photoshop
  resource block (thumbnails, print settings, paths) that JPEG XL cannot hold. All three test files
  that had them also had the same IPTC fields in XMP. Should Glister convert such files when every
  IIM field is also in XMP and drop the Photoshop block (recommended), or refuse every file that
  carries either block?
- **Q4. When the original is deleted.** Following the videos, the replaced TIFF goes to Glister's
  Trash and stays next to the new file for 30 days, visible to other programs, so the disk space
  comes back only when the Trash empties. Keep it 30 days (recommended), or delete it right after
  the gates pass?
- **Q5. Minimum saving.** Videos need at least 100 MB and at most 75 % of the original. For
  pictures, is "at least 5 MB and at most 75 %" right? On the test scans every result passed; small
  300-ppi scans (about 6 MB, saving about 3 MB) would be kept as they are.
- **Q6. Sidecar name** (also for #27). After conversion, `photo.tif.xmp` must become
  `photo.jxl.xmp`; with `photo.xmp` naming the name would survive, but `photo.tif` and `photo.jpg`
  in one folder would share one sidecar. Name sidecars `photo.<ext>.xmp` (recommended)?
- **Q7. PNG.** The library has 293 PNG files. JPEG XL saved 5–69 % over PNG on the test scans, but
  PNG opens everywhere. List PNG files in "Heavy pictures" too, under the same saving rule, or TIFF
  and BMP only (recommended to start)?

## 6. Test files and method

Downloaded from Wikimedia Commons (SHA-1 matched the Commons API), each into its own empty `/tmp`
directory, read-only, treated as untrusted. All are public domain.

| Id | Commons title | Source, licence | Size (B) | SHA-256 prefix |
|---|---|---|---|---|
| A | Herd of goats and sheep, NINO F Scholten photographic print 19 0216.tiff | Leiden University Library; public domain | 17,451,284 | `48cab60eb943d6d2` |
| B | A doffer in the Melville Mfg. Co., Cherryville, N.C. LOC nclc.01364.tif | Library of Congress, Lewis Hine; public domain | 51,592,176 | `ffe0f13efd9d0347` |
| C | KITLV 91943 - Rust, T.A. - Asoka pillar at Allahabad in India - Around 1860.tif | Leiden University Library, KITLV; public domain | 80,667,304 | `8496919114167579` |
| D | Stereokort, Faust 1, La vision - SMV - S25b.tif | Swedish Performing Arts Agency; public domain | 79,016,268 | `ceac74a0f4573207` |
| E | Jack Johnson by Paul Thompson - Original.tif | National Portrait Gallery (US), NPG.97.100; public domain | 107,253,588 | `a56c9af6ffecae7c` |
| F | Portrait of Georgiana Willets Stradling LCCN2018645019.tif | Library of Congress; public domain | 159,065,644 | `632e794ca2c35638` |

Derived with ImageMagick: D without ICC (`2515b350dc6c11af`), B in 8-bit grey
(`f68bcedcb242fbcb`), E in 16-bit grey (`d5f52d11f200a3ec`). Edge cases (two pages, associated and
unassociated alpha, CMYK, JPEG-in-TIFF, float) were synthesised from 400×300 crops of A and B.

Tools (all already installed): ffmpeg 9.0.2 with libjxl 0.13.0, libwebp 1.6.0, libaom 3.14.1 and
dav1d; ImageMagick 7.1.2-35 (libpng, libtiff 4.7.2); libjpeg-turbo 3.1.3 `cjpeg`; glycin-loaders
2.2.3 through its GObject introspection API (`Gly-2`). `cjxl`, `cwebp`, `avifenc`, ExifTool,
`ssimulacra2` and `butteraugli` are not installed. Encode times include the TIFF decode; peak
memory is the child's `ru_maxrss`. Bit-exactness compared SHA-256 hashes of raw RGB (or grey) at the
source depth, decoded by ffmpeg and, separately, by glycin.

## Sources

1. cjxl 0.13.0 man page (Debian unstable): <https://manpages.debian.org/unstable/libjxl-tools/cjxl.1.en.html>
2. jpegxl-rs encoder source (`encode.rs`, `encode/session.rs`): <https://github.com/inflation/jpegxl-rs/tree/master/jpegxl-rs/src>
3. Immich supported formats: <https://docs.immich.app/features/supported-formats/>
4. Immich 3.4 JPEG XL support: <https://linuxiac.com/immich-3-4-photo-and-video-management-solution-adds-jpeg-xl-support/>
5. JPEG XL browser support (Chrome 155, Firefox 158, Safari 17): <https://en.wikipedia.org/wiki/JPEG_XL>, <https://cloudinary.com/blog/2026-the-year-of-jpeg-xl>
6. libjxl format overview and JPEG recompression: <https://github.com/libjxl/libjxl/blob/main/doc/format_overview.md>, <https://en.wikipedia.org/wiki/JPEG_XL>
7. SSIMULACRA 2 score scale: <https://github.com/cloudinary/ssimulacra2>
8. libjxl issue 3533, physical dimensions: <https://github.com/libjxl/libjxl/issues/3533>
9. Brotli-compressed metadata boxes ignored by viewers: <https://github.com/Hanson418/img2jxl>
10. Shotwell NEWS (0.32.0: "Add JPEG XL support"): `/usr/share/doc/shotwell/NEWS.gz`, <https://gitlab.gnome.org/GNOME/shotwell>
