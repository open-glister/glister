# Metadata mirror: writing EXIF/XMP into files — design and selection study

Status: research, 2026-12-03. Nothing here is implemented or decided. Plan context: issue #27
(the mirror), #30 (date changes, including year-only dates), #22 (favourites only, decided
2026-12-03), `docs/plan.html` M3 ("the metadata mirror … behind the round-trip tests").

**Maintainer decisions after this study (2026-12-03), which override its recommendations:**
originals stay untouched; metadata changes go to an XMP sidecar next to the file. A "Flatten"
action writes a picture's edits into the file and keeps only the result; the in-file writer below
serves Flatten. Dates are standard full dates: no year-only or partial dates (Q1 is moot).
C2PA signatures are not a concern (Q2). Unwritable formats cannot be flattened (Q3). Favourites
stay database-only (Q4).

Evidence labels: **measured** (run here on public files, §8), **published** (cited source),
**inference** (reasoned, not verified). All experiments ran on downloaded Wikimedia Commons and
ExifTool test files in fresh `/tmp` directories, at `nice -n 19 ionice -c3`.

## 0. Summary

- **Writer**: write Glister's own small JPEG metadata writer in safe Rust that **changes only the
  bytes it must**. It splices the EXIF and XMP segments and copies every other byte verbatim. EXIF
  values are patched in place when the size is unchanged; new tags go into a copy of the IFD
  appended at the end of the TIFF block, so no existing byte moves and maker-note offsets stay
  valid. XMP is edited as text at byte ranges found by `roxmltree`, never re-serialised. Before
  the rename, the writer re-parses its own output and checks that the gain map, the Motion Photo
  video and every unowned segment are still in place.
- **Why not a library** (measured): every mature writer kept the Ultra HDR gain map and Motion
  Photo video on Pixel files, but each changed something it did not own. exiv2 reorders segments
  and its JPEG save truncates and rewrites the original **in place**. gexiv2 0.16's `as_bytes`
  crashes (use-after-free). rexiv2 does not build on Debian testing. ExifTool renames XMP
  prefixes and moves properties between packets. little_exif **corrupts maker notes**. Adobe's
  XMP Toolkit **invents IPTC data and rewrites GPS with lost precision**. A file whose XMP lies
  after the MPF segment broke the gain-map offset with all four mature writers.
- **Formats**: JPEG at first. PNG and WebP next (chunk splice). TIFF later. HEIC, AVIF, JPEG XL,
  BMP, GIF, raw files and videos stay database-only for now. Files carrying C2PA Content
  Credentials (Pixel 9 and later) are a decision (§7, Q2).
- **Dates**: a full date writes EXIF `DateTimeOriginal` + `OffsetTimeOriginal`. A year-only or
  month-only date can only be stored in XMP `photoshop:DateCreated` ("1990", "1990-06"). The
  standard reconciliation rule (MWG) then says the old EXIF `DateTimeOriginal` **must be removed**.
  Recommendation: remove it, unless it already falls inside the chosen year (§7, Q1).
- **Replace**: same-directory temporary file, copy owner/mode/xattrs, `fsync`, check that the
  original did not change, `rename`, `fsync` the directory. About **10 ms per 4.8 MB file** on
  ext4 (measured). Refuse rather than degrade: network and FAT filesystems, hard links, read-only
  files, foreign owners. Do not restore mtime.

## 1. What must survive a write

Measured on six Pixel and Motorola JPEGs (§8). A Pixel 7–9 JPEG has this order of segments:
`APP1 EXIF`, `APP2 ICC`, `APP1 XMP`, two `APP1 Extended XMP` (about 68–80 KB of
`GCamera:HdrPlusMakernote` / shot log), `APP2 MPF`, sometimes `APP11` (C2PA JUMBF, Pixel 9),
then the scan data, the primary EOI, the **gain-map JPEG**, and the **Motion Photo MP4**.

| Structure | How it is located | Breaks when |
|---|---|---|
| Ultra HDR gain map | MPF entry offset, relative to the MPF TIFF header [1] | bytes are inserted or removed **between** the MPF segment and the primary EOI |
| Motion Photo MP4 | XMP `GContainer:Directory` lengths, counted from the primary end or from EOF [2] | the trailer bytes change, or Item lengths/padding change |
| Legacy MVIMG video | `GCamera:MicroVideoOffset`, from EOF [2] | the trailer changes |
| Extended XMP | `xmpNote:HasExtendedXMP` = MD5 of the extended packet [3] | the extended segments are re-split or rewritten |
| Maker notes (Canon, Nikon, Sony, …) | absolute offsets inside the TIFF block | any existing byte of the TIFF block moves |
| C2PA manifest | hard binding: hash over every byte except the manifest [4] | **any** byte changes (inference; validator not run) |

Pixel files carry XMP **before** MPF (measured on all five Pixel samples), so a size change in XMP
or EXIF shifts the MPF header and the gain map together, and the relative offset stays valid. A
file with XMP after MPF (synthesised, §5) is safe only if the writer updates the MPF offsets or
refuses.

## 2. Library choice

### 2.1 Availability, licence, safety

| Candidate | Debian (sources.debian.org, 2026-12-03) | Licence (Glister is GPL-3.0-or-later) | Safety | Maintenance |
|---|---|---|---|---|
| exiv2 (C++) | 0.28.9 forky/sid, 0.28.5 trixie | GPL-2.0-or-later: compatible | C++ parsers; **37 GitHub advisories since 2021, 10 in 2025–26**, e.g. CVE-2025-26623 (use-after-free), CVE-2023-44398 (out-of-bounds write) [5] | active |
| gexiv2 (GObject wrapper) | 0.16.2 forky/sid, 0.14.3 trixie | GPL-2.0-or-later | exiv2 plus wrapper; **`as_bytes` use-after-free** (§2.3) | GNOME; slow |
| rexiv2 (Rust over gexiv2) | not packaged | GPL-3.0-or-later | as above | last release 2023-01; **does not build on forky/sid** (`gexiv2-sys` probes `gexiv2.pc`, Debian ships only `gexiv2-0.16.pc`) |
| ExifTool (Perl, subprocess) | 13.55 forky, 13.25 trixie | Perl terms (GPL or Artistic): compatible | subprocess; CVE-2021-22204 (code execution via DjVu), CVE-2022-23935 (command injection) [6] | very active |
| little_exif 0.6.23 | `rust-little-exif` 0.6.23 forky | MIT OR Apache-2.0 | one `unsafe` block; EXIF only, no XMP | one developer |
| img-parts 0.4.2 | not packaged | MIT OR Apache-2.0 | `forbid(unsafe_code)`, 3,260 lines; keeps everything after SOS verbatim | released 2026-11 |
| xmp_toolkit 1.12.1 (Adobe XMP SDK, C++) | not packaged (Debian has exempi 2.6.6, older SDK) | MIT/Apache wrapper, BSD-3 SDK | C++ file handlers | Adobe, active |
| xmpkit 0.1.6 | not packaged | MIT OR Apache-2.0 | pure Rust | young (7 GitHub stars) |
| kamadak-exif (already used for reading) | 0.6.1 forky, 0.5.5 trixie | BSD-2-Clause | pure Rust | **read-only** |

### 2.2 Byte-level preservation (measured)

Each writer changed `DateTimeOriginal` and set XMP `photoshop:DateCreated="1990"` on six JPEGs
(Pixel 6 Pro, 7 Pro, 8, 8 Pro, 9 and moto g pure). The checks: segment order, unchanged
segments, scan data, bytes after the primary EOI, MPF secondary → SOI + `hdrgm` XMP + correct
size, GContainer offsets, ffprobe decode of the extracted video, `exiftool -validate`, and an
EXIF/maker-note tag diff. Maker notes were also checked on eight ExifTool camera samples (Canon,
Casio, Fujifilm, Nikon, Olympus, Panasonic, Pentax, Sony).

| Writer | Gain map + video + trailer | Order and unowned segments | EXIF | XMP | Maker notes |
|---|---|---|---|---|---|
| exiv2 0.28.9 CLI | kept, decodes | **reordered**: XMP moved before ICC, JFIF first, C2PA APP11 moved | edited without resizing; adds `OffsetTimeOriginal` without updating `ExifVersion` (validate warning) | re-serialised, adds xpacket + about 2 KB padding; Extended XMP kept opaque | kept; Nikon/Pentax preview offsets correctly updated |
| ExifTool 13.55 | kept, decodes | kept | ok | **rewritten**: element form, prefixes renamed (`Container:`/`Item:` → `GContainer:`/`GContainerItem:` on the Pixel 6 Pro file), properties moved between main and Extended XMP, new GUID | kept |
| little_exif 0.6.23 | kept | JFIF APP0 moved after EXIF | **IFD order broken** ("Entries in ExifIFD are out of order") | not supported | **corrupted**: Canon all 92 tags invalid; Olympus, Panasonic, Sony offsets wrong |
| xmp_toolkit 1.12.1 | kept | APP0/ICC moved after XMP; **invents an APP13 IPTC block** (`DateCreated` "1990:00:00") | **GPS rewritten with lost precision** (24°15'17.89" → 18.00"); `only_xmp` option had no effect | copies EXIF into XMP (`xmp:CreateDate`, `aux:Lens`) | — |
| xmpkit 0.1.6 | kept | XMP moved before EXIF | — | Container items re-serialised as nested `rdf:Description` (still readable) | — |
| **Segment splice** (img-parts + in-place patch + text insertion) | **kept, decodes** | **kept; only EXIF and XMP differ, +94 B** | in-place patch | one attribute inserted | **0 tag differences** |
| **Append-only IFD** (prototype adding `OffsetTimeOriginal`) | kept | kept | new IFD copy at the end | — | **0 differences on all 8 camera samples** |

The only new `exiftool -validate` warning from the append-only prototype was "OffsetTimeOriginal
requires ExifVersion 0231"; the writer fixes it by patching `ExifVersion` in place (4 bytes).

Legacy MVIMG (Pixel 2, `MicroVideoOffset`): every writer kept the video. Speed: exiv2 13.9 ms per
file, ExifTool 163 ms (process start-up).

**XMP after MPF** (synthetic, made by moving the XMP segment of the Pixel 8 Pro file after MPF):
exiv2, ExifTool, the XMP Toolkit and a raw img-parts segment edit **all broke the MPF secondary
offset**. ExifTool warns "MPImage2 is not a valid JPEG", and the other tools stay silent. The
GContainer video was still found. img-parts updates MPF only inside `set_exif`/`set_icc_profile`,
not for other segment edits.

### 2.3 Findings on exiv2 and gexiv2 (published, from source)

- exiv2 builds the new JPEG in a `MemIo`. `FileIo::transfer` then opens the original with
  `"w+b"` (truncate) and copies into it: an **in-place rewrite**, not an atomic replace
  (`src/basicio.cpp`) [7]. A crash mid-copy leaves a truncated original. Glister could avoid
  this by writing to a temporary path, but the reordering above remains.
- gexiv2 0.16.2 `gexiv2_metadata_as_bytes` (`gexiv2-metadata.cpp`, lines 525–527): `auto& io = image->io();` then
  `save_internal(self, std::move(image), …)` then `io.mmap()`. The `Image` and its `BasicIo` are
  freed before the mmap: a use-after-free that **segfaults** from Python and from C (measured). It
  is still present on GNOME's master, mirror commit of 2026-04-22 [8].
- exiv2 refuses to write HEIC, AVIF, JPEG XL and MOV (BMFF support is read-only; measured
  exceptions) [9]. It writes PNG, WebP and TIFF.

### 2.4 Verdict

Use none of these as the writer. Build a Glister writer of about 1,500–2,500 lines of safe Rust,
including tests (inference). It extends the existing JPEG walker in `crates/media/src/container.rs`
to give segment byte ranges. img-parts is a good reference and would also work, but it is not in
Debian, and Glister needs only splice-and-copy. Keep kamadak-exif and `roxmltree` for reading
and verification; ExifTool and exiv2 serve only as **test oracles** (§6). No C++ parser touches
the files, and the workspace keeps `unsafe` denied.

Writer rules:

1. Parse fully first, with the same bounded reader as today; any doubt → `Refused(reason)`.
2. EXIF: overwrite a value in place when the type and count match (dates are always ASCII 20).
   To add a tag, copy the IFD with the new entry sorted in, append it at the end of the TIFF block
   (word-aligned), append the out-of-line value, and repoint the parent's pointer. Never move
   an existing byte. The leftover old IFD is dead bytes (12 bytes per entry). Removing a tag works
   the same way (an IFD copy without the entry). Keep the byte order. Refuse if the segment
   would exceed 65,533 bytes. Create an EXIF segment only when the file has none and a date is
   written.
3. XMP: locate elements and attributes with `roxmltree` byte ranges and splice text. Never
   re-serialise, never touch Extended XMP segments or the `HasExtendedXMP` GUID. Create an XMP
   packet only when needed, inserted right after EXIF (before MPF). Refuse if the main packet
   would exceed one segment.
4. If a changed segment lies after MPF, update the MPF offsets (only when every entry then
   verifies) or refuse.
5. Verify the output before the rename. All bytes outside the changed segments must be identical,
   and so must the scan data and the trailer hash. MPF must point at SOI + `hdrgm` with the right
   size. GContainer must resolve from the primary end and from EOF. Glister's own reader must
   read back exactly the intended values.
6. Idempotent: if the file already holds the desired values, write nothing (`Unchanged`).

## 3. Formats

| Format | Write? | Reason |
|---|---|---|
| JPEG (incl. Ultra HDR, Motion Photo, MPO) | **yes, alpha** | splice proven above |
| JPEG with C2PA manifest (Pixel 9/10) | **decision Q2** | any write invalidates the signature (inference from the C2PA spec [4]) |
| PNG | next | `eXIf` and `iTXt XML:com.adobe.xmp` chunks, each with its own CRC; splice before `IDAT` (inference) |
| WebP | next | RIFF `EXIF`/`XMP ` chunks; RIFF size and the VP8X flags need updating (inference) |
| TIFF | later | the append-only IFD method works, but strip/tile offsets and the absence of segment framing need more tests |
| HEIC/HEIF, AVIF | database-only | metadata lives in `iloc`-addressed items; edits move `mdat` offsets. exiv2 refuses (measured). HEIC motion photos add a top-level `mpvd` box [2] |
| JPEG XL | database-only | `Exif`/`xml ` boxes may be Brotli-compressed (`brob`); exiv2 refuses (measured) |
| BMP, GIF, raw | database-only | no standard place or vendor-specific |
| MP4/MOV | database-only for alpha | later at most a same-size patch of `mvhd`/`tkhd`/`mdhd` `creation_time` (UTC, seconds since 1904). Pixel MP4s put `moov` at the end. Year-only dates cannot be expressed |

**Sidecars** (`photo.jpg.xmp` as darktable and digiKam write them, `photo.xmp` as Lightroom
does): AGENTS.md does not mention them. They would make HEIC and video edits visible to other
tools, but each tool uses its own naming. Glister would also create files next to the
user's originals, which conflicts with "Don't touch my files" as plain users read it. That makes
it a decision (Q3). Recommendation: no sidecars in alpha.

## 4. Dates

### 4.1 Full date (published: CIPA Exif 2.32/3.0 [10], MWG 2.0 §5.3 [11])

The domain stores local wall-clock time plus an optional UTC offset (`crates/domain/src/time.rs`).

| Tag | Write rule |
|---|---|
| EXIF `DateTimeOriginal` (0x9003) | local time, `YYYY:MM:DD HH:MM:SS` |
| EXIF `OffsetTimeOriginal` (0x9011) | `±HH:MM` when the offset is known. If `ExifVersion` < 0231, patch it to `0232` in place. If unknown, remove an existing one |
| EXIF `SubSecTimeOriginal` | remove when the user sets a date; keep it on a whole-second shift |
| EXIF `DateTimeDigitized` + `OffsetTimeDigitized` | shift by the same amount only if it equalled `DateTimeOriginal` (camera files); otherwise leave it (it is the scan date for scans, MWG §5.3) |
| EXIF `DateTime` (modify date), GPS date/time, maker-note dates | leave |
| XMP `exif:DateTimeOriginal`, `photoshop:DateCreated`, `xmp:CreateDate` | update **if present** (MWG §4.2.3: "If only one form is updated, an existing value in the other form MUST be removed"). Do not create them |
| Video `creation_time` | UTC; database-only for now (§3). Pixel example: EXIF 12:42:13 −05:00, `mvhd` 17:42:13Z (measured) |

### 4.2 Year-only and month-only

EXIF has no reduced precision: `DateTimeOriginal` is always 19 characters. The Exif rule for
unknown values is to blank the **whole** value. XMP dates allow `YYYY` and `YYYY-MM` (XMP Part 1
§8.2.1.2 [3]). MWG maps the original date to EXIF `DateTimeOriginal` ⇄ XMP
`photoshop:DateCreated` ⇄ IPTC `DateCreated`. It names scanned old photographs as the use case,
and it defines `photoshop:DateCreated` as the date the content was created, not the date of the
file [3, 11]. So a year-only date becomes `photoshop:DateCreated="1990"` and a month
`"1990-06"`. A season or "circa" is written as its year when it falls within one calendar year;
otherwise it stays in the database. Video stays in the database.

What other software reads (published, from source unless noted):

| Software | Date sources, in order | Reads `photoshop:DateCreated`? |
|---|---|---|
| Shotwell (`PhotoMetadata.vala`) [12] | EXIF `DateTimeOriginal`, XMP `exif:DateTimeOriginal`, `xmp:CreateDate`, EXIF `DateTimeDigitized`, XMP `exif:DateTimeDigitized`, EXIF `DateTime` | no |
| digiKam (`metaengine_item.cpp`) [13] | vote across EXIF, XMP and IPTC dates (`DateTimeOriginal` counts double) | yes, but "1990" fails its ISO date-time parse |
| GNOME LocalSearch (Files, Photos) [14] | EXIF `DateTimeOriginal`, XMP `exif:DateTimeOriginal`/`dc:date`, then file mtime | no |
| GNOME Photos | — | removed from Debian testing/sid; 44.0 only in trixie [15] |
| Immich [16] | `SubSecDateTimeOriginal`, `DateTimeOriginal`, `CreateDate`, … via ExifTool | no |
| Google Photos | no official documentation; community reports: `DateTimeOriginal`, else upload date | unknown |
| ExifTool | shows every tag as stored | yes |

Options for an existing EXIF `DateTimeOriginal` when the user sets only a year (Pixel files also
carry `DateTimeDigitized` and `DateTime` equal to it):

| Option | In plain words | What other software shows | Standards |
|---|---|---|---|
| A. Keep EXIF, add XMP year | "Add the year beside the old date" | Shotwell, digiKam, GNOME, Immich and Google Photos keep showing the **old exact date**. Only Glister and ExifTool see 1990 | violates MWG's MUST: the file contradicts itself |
| **B. Remove EXIF `DateTimeOriginal`** (+ `SubSecTimeOriginal`, `OffsetTimeOriginal`, XMP `exif:DateTimeOriginal`), **write XMP year**, keep the digitised date | "The file says 'taken in 1990'; the camera or scanner date stays as the date it was digitised" | Shotwell, digiKam and Immich fall back to the **digitised date**. That is the scan date for scans, and the old date for camera files. GNOME falls back to mtime. Glister and ExifTool see 1990 | MWG-compliant |
| C. Write 1 January 1990 00:00:00 | "Pretend it was New Year's midnight" | everyone sorts it into 1990 | fake precision; contradicts the maintainer's note on #30 |
| D. Blank only month/day in EXIF | — | parsers reject it | non-standard |

Recommendation: **B**, with two rules. If the existing `DateTimeOriginal` already falls inside the
chosen year or month, keep it and write nothing (it is more precise and consistent). And undo
restores the old value from the database by re-mirroring.

## 5. Atomic replace

Do not use GIO `g_file_replace`. It silently falls back to truncating and rewriting the file in
place for hard links, symlinks, a failed temporary file, or an owner/mode it cannot preserve
(`glocalfileoutputstream.c`) [17].

1. Preflight (refuse with a reason and keep the change database-only): resolve symlinks to the
   target and work in the target's directory. Refuse when `nlink > 1` (the other names would keep
   the old content), when the file is not writable or is immutable, when the directory is not
   writable, and when the owner differs from the current user (a rename would change the owner).
   Check `statfs` against an allowlist (ext4, btrfs, xfs, f2fs, zfs, bcachefs; tmpfs for tests).
   This excludes NFS, SMB, FUSE/sshfs, vfat and exFAT. Free space must be at least the file size
   plus a margin.
2. Open the original once and keep the descriptor; record dev, inode, size, mtime and ctime.
3. Create `.{name}.glister-XXXXXX` in the same directory (`O_EXCL`, the `tempfile` crate, already
   a dependency). Write. Set the mode and owner with `fchmod`/`fchown`. Copy every xattr,
   including POSIX ACLs and the SELinux label (`rustix`, already in `Cargo.lock`, safe API). Any
   failure → delete the temporary file and refuse.
4. `fsync` the temporary file. Re-check the held descriptor: if the size, mtime or ctime changed,
   another program wrote the file → discard and retry later.
5. `renameat` over the original, then `fsync` the directory.
6. **mtime is not restored.** rsync's default quick check compares size and mtime, and a
   same-size date patch would then be skipped by backups (inference from rsync's documented
   behaviour). The new mtime also invalidates Glister's thumbnail-cache fingerprint
   (`crates/media/src/cache.rs`). The writer can carry the cached thumbnail over when the pixels
   and orientation did not change. Birth time and inode change too.

Crash safety and concurrency: the database change commits first, with a "mirror pending" row that
records the temporary path. A crash before step 5 leaves the original intact, and startup removes
the stray temporary file. A crash after step 5 is resolved by re-running the idempotent
`mirror(path, desired) → Unchanged | Written | Refused(reason)`, which finds the values already
present. One serial background writer handles all mirror writes and file moves, so it never races
"Keep my library organised". It records the fingerprint of each file it writes, and the file
watcher ignores those self-writes. Other readers keep the old inode open and see a consistent
file.

Cost (measured, ext4, 4.77 MB Pixel file, nice 19, laptop on AC): read+edit 3.8–10.9 ms, write
3.4–7.6 ms, file `fsync` 1.3–1.8 ms, rename + directory `fsync` 0.9–1.6 ms, so **about 10 ms per
file**, or about 10 s for a 1,000-photo batch date change. A 1 GiB copy+fsync took 1.75 s. Spinning
disks will be slower (inference).

Rotation: patch `Orientation` (SHORT) in IFD0 and in IFD1 if present (MWG §5.4), and update
`tiff:Orientation` if it is present in XMP. The gain map follows the primary's orientation, and
its own EXIF orientation is ignored [1]. A Motion Photo's video has its own `tkhd` matrix:
Glister rotates playback from the database and leaves the MP4 untouched.

Other fields: title → `dc:title`; comment → `dc:description`, and EXIF `ImageDescription` only if
it already exists (MWG). Shotwell reads comments from EXIF `UserComment`, so it will not see them
(published [12]). Tags → `dc:subject`. Favourites: no standard tag (MWG defines only `xmp:Rating`).
Metadata writes do not trigger "Preserve originals", which is about pixel edits (recommendation).

## 6. Round-trip test plan (gate for each writer)

Corpus: the files in §8 plus generated cases, built by test code. The generated cases cover: XMP
after MPF; no XMP; no EXIF; EXIF near 64 KB; big-endian TIFF; tag present with a different count;
an Extended XMP present; a truncated trailer. **Gap**: no public file with an ISO 21496-1 gain map
(APP2 `urn:iso:std:iso:ts:21496:-1`) was found. Add one before claiming ISO gain-map support.

Invariants checked for every file × every operation (set date, shift date, year-only, rotate,
title, comment, tags, revert):

1. Bytes outside the changed EXIF/XMP segments are identical, including segment order, scan data
   and the SHA-256 of everything after the primary EOI.
2. MPF secondary → SOI, the right size, `hdrgm` XMP (and the ISO segment when present).
3. GContainer resolves from the primary end and from EOF. The legacy `MicroVideoOffset` still
   points at `ftyp`. ffprobe decodes the extracted video.
4. Extended XMP segments are byte-identical, and the GUID is unchanged.
5. Tag diff (ExifTool `-a -G1 -n`, all groups incl. maker notes): only the intended tags differ.
   No new `exiftool -validate` warnings.
6. XMP triple diff: only the intended properties differ.
7. Read-back agrees across Glister's reader, kamadak-exif, ExifTool and exiv2.
8. A second identical write returns `Unchanged`. Revert restores the original values.
9. Replace: fault injection at each step (kill before/after rename) leaves either the old or the
   new complete file. Mode, owner, xattrs and ACLs are preserved. Hard link, symlink, read-only,
   foreign owner, disallowed filesystem and concurrent modification are refused.
10. Fuzzing the parser and the splice (cargo-fuzz) on the corpus: no panic, and output either
    verifies or is refused.

Fixtures: commit small generated files. Fetch the Commons corpus with a pinned script (URL +
SHA-256) into a local cache. The two CC0 files (11.9 MB together) could be committed instead.
CC BY-SA 4.0 is one-way compatible with GPLv3 [18], but keeping the photos out of the repository
avoids the attribution burden. Oracles (ExifTool, exiv2, ffprobe) run in an `xtask` step through
`tools/isolated`, not in `cargo test`. New crate: `crates/metadata_writer`, with the Fable review
tier.

## 7. Recommendation and decisions for the maintainer

Recommendation: build Glister's own splice writer for JPEG (§2.4), with the replace procedure in
§5, behind the gate in §6. Release JPEG first, then PNG and WebP. Keep everything else
database-only. Date rules as in §4.1, year-only as option B. No sidecars, and no mtime
restoration.

Decision questions:

- **Q1.** When you set only a year (or a month) on a photo that already has an exact camera date
  that does not fall in that year, should Glister remove the camera date from the file and write
  "taken in 1990" in XMP (recommended; other apps then show the digitised date, which for scans is
  the scan date)? Or keep the old date in the file beside the new year, so other apps keep showing
  the old date?
- **Q2.** Photos with Content Credentials (C2PA, Pixel 9 and later): any write breaks the
  signature. Keep their changes database-only (recommended), or write and accept "credentials
  invalid" in verifiers?
- **Q3.** For formats Glister cannot write safely (HEIC, AVIF, JPEG XL, videos), should Glister
  create `.xmp` sidecar files next to the originals, or keep those changes database-only
  (recommended for alpha)?
- **Q4.** There is no standard favourite tag; the closest is a star rating (`xmp:Rating`). Should
  favourites stay database-only (recommended; `docs/plan.html` Settings text then drops
  "favourites"), or be written as a rating, for example 5 stars?

## 8. Test files

Downloaded from Wikimedia Commons (SHA-1 matched the Commons API) into a fresh `/tmp` directory,
read-only, treated as untrusted.

| File (Commons title) | Device, features | Licence, author | Size | SHA-256 prefix |
|---|---|---|---|---|
| Kenilworth Tunnel interior September 2025.jpg | Pixel 8 Pro, Ultra HDR + Motion Photo | CC0, Gatorpatch | 4,769,695 | `35c37744301f8363` |
| 12004 GHSS HOSDURG KANHANGAD 2025 PXL 20250926 150637121.mp 01.jpg | Pixel 8, Ultra HDR + Motion Photo | CC BY-SA 4.0, Vijayanrajapuram | 4,221,652 | `56e792f72a139602` |
| Bangla WikiConference 2024 - Day 2 - PXL 20241116 071315899.MP.jpg | Pixel 7 Pro, Ultra HDR + Motion Photo | CC BY-SA 4.0, Rocky Masum | 6,381,851 | `710d7add69178744` |
| HeySong Sarsaparilla and noodles at 886 restaurant 1.jpg | Pixel 9, Ultra HDR + C2PA (6,481 B JUMBF) | CC BY-SA 4.0, Qzekrom | 2,064,177 | `7488c2623336395a` |
| PXL 20220325 174701526.MP.jpg | Pixel 6 Pro, Motion Photo | CC BY-SA 4.0, 350z33 | 3,170,746 | `0016868712de2af2` |
| Inland Empire CA 20230802 005308284 MP.jpg | moto g pure, Motion Photo, no gain map | CC0, Sony 1992 | 7,104,799 | `6a91a16c377c137f` |
| MVIMG 20171022 140431.jpg | Pixel 2, legacy `MicroVideoOffset` | CC BY-SA 4.0, GambaKufu | 6,109,198 | `ee86bb8de724a2e6` |

ExifTool 13.55 `t/images` (Canon, Casio, FujiFilm, Nikon D70, Olympus, Panasonic, Pentax, Sony
JPEGs, plus QuickTime HEIC/MOV, JXL, PNG, WebP, TIFF samples): © Phil Harvey, same terms as Perl
(GPL or Artistic) [19].

## Sources

1. Ultra HDR image format v1.1: <https://developer.android.com/media/platform/hdr-image-format>
2. Motion Photo format 1.0: <https://developer.android.com/media/platform/motion-photo-format>
3. XMP Specification Parts 1–3 (date forms §8.2.1.2; `photoshop:DateCreated`; Extended XMP):
   <https://github.com/adobe/XMP-Toolkit-SDK/tree/main/docs>
4. C2PA Technical Specification 2.1, hard bindings: <https://c2pa.org/specifications/specifications/2.1/specs/C2PA_Specification.html>
5. exiv2 security advisories: <https://github.com/Exiv2/exiv2/security/advisories>
6. ExifTool CVEs: <https://nvd.nist.gov/vuln/detail/CVE-2021-22204>, <https://nvd.nist.gov/vuln/detail/CVE-2022-23935>
7. exiv2 `FileIo::transfer`: <https://github.com/Exiv2/exiv2/blob/main/src/basicio.cpp>
8. gexiv2 `gexiv2-metadata.cpp`: <https://github.com/GNOME/gexiv2/blob/master/gexiv2/gexiv2-metadata.cpp>
9. exiv2 README, BMFF support: <https://github.com/Exiv2/exiv2#BMFF>
10. CIPA DC-008 Exif 2.32 / 3.0: <https://www.cipa.jp/std/documents/e/DC-008-Translation-2019-E.pdf>
11. MWG Guidelines for Handling Image Metadata 2.0 (§4.2.3, §5.3–5.5): <https://web.archive.org/web/2018/http://www.metadataworkinggroup.org/pdf/mwg_guidance.pdf>
12. Shotwell `src/photos/PhotoMetadata.vala`: <https://gitlab.gnome.org/GNOME/shotwell/-/blob/master/src/photos/PhotoMetadata.vala>
13. digiKam `core/libs/metadataengine/engine/metaengine_item.cpp` (`getItemDateTime`): <https://invent.kde.org/graphics/digikam>
14. LocalSearch `tracker-extract-jpeg.c`, `tracker-xmp.c`: <https://gitlab.gnome.org/GNOME/localsearch>
15. gnome-photos in Debian: <https://tracker.debian.org/pkg/gnome-photos>
16. Immich `server/src/services/metadata.service.ts` (`EXIF_DATE_TAGS`): <https://github.com/immich-app/immich>
17. GLib `gio/glocalfileoutputstream.c`: <https://gitlab.gnome.org/GNOME/glib/-/blob/main/gio/glocalfileoutputstream.c>
18. Creative Commons, compatible licences: <https://creativecommons.org/share-your-work/licensing-considerations/compatible-licenses/>
19. ExifTool test images: <https://github.com/exiftool/exiftool/tree/master/t/images>
20. Crates: <https://github.com/paolobarbolini/img-parts>, <https://github.com/TechnikTobi/little_exif>,
    <https://github.com/adobe/xmp-toolkit-rs>, <https://crates.io/crates/xmpkit>,
    <https://github.com/felixc/rexiv2>, <https://github.com/kamadak/exif-rs>
21. Debian package versions: <https://sources.debian.org/> (exiv2, gexiv2, exempi,
    libimage-exiftool-perl, rust-little-exif, rust-kamadak-exif, rust-roxmltree)
