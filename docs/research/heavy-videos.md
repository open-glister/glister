# Heavy videos: re-encoding large videos — encoder tests and calibration

Status: implemented, 2026-12-05 (issue #31). Plan context: `docs/plan.html` §5 (the video gates),
`docs/research/heavy-pictures.md` (the job and the replacement step this feature shares).

Evidence labels: **measured** (run here on synthetic clips), **inference** (reasoned, not
verified). Every experiment ran on Juniperus (AMD Strix Halo, Mesa RADV and VA-API), on AC in the
`power-saver` profile, under `nice -n 19`, on clips made with ffmpeg's `testsrc2`, `mandelbrot`
and noise, or GStreamer's `videotestsrc` and `audiotestsrc`. No personal video was read. Encoder
and driver versions change: probe them again before relying on a figure below.

## 1. Hardware encoders

Each was given the same 1080p, portrait 1080×1920, 720×480 and 720p 8-bit 4:2:0 clips; results
were decoded and compared with ffmpeg's `psnr` against the source (measured).

| Encoder | Result | Used |
|---|---|---|
| GStreamer `vah265enc` (HEVC) | Correct pictures, 45-47 dB once colour properties are aligned; it omits the VUI colour description, so a reader without it sees 22 dB | No: GStreamer is not used (§3) |
| ffmpeg `hevc_vulkan` (HEVC) | Correct at every size, 46-47 dB | **Default for HEVC** when a probe encode succeeds |
| ffmpeg `hevc_vaapi` (HEVC) | Correct at every size, 46-47 dB | No: excluded by the plan |
| GStreamer `vaav1enc` (AV1) | Frames padded: 1920×1082, 1088×1920, 768×480 | No |
| ffmpeg `av1_vulkan` (AV1) | Frames padded to 1,088 lines | No |
| ffmpeg `av1_vaapi` (AV1) | Decodes to 1,082 lines | No |

No AMD hardware AV1 encoder here keeps the frame size, so **AV1 uses `libsvtav1` (preset 6)**.
Without the Vulkan encoder, **HEVC falls back to `libx265` (preset medium)**. `encoder_for` runs an
eight-frame Vulkan probe once per run to decide (`crates/media/src/reencode.rs`). The probe passes
under `tools/isolated` too, so the Vulkan test runs in the suite where the GPU has the encoder.

## 2. Quality calibration

Grainy 1080p clip (mandelbrot, `testsrc2` and noise), size and SSIM against the source (measured):

| Encoder | Setting | Size | SSIM |
|---|---|---|---|
| `hevc_vulkan` | QP 22 | 14.7 MB | 0.959 |
| `hevc_vulkan` | QP 25 | 10.6 MB | |
| `hevc_vulkan` | QP 28 | 7.26 MB | 0.952 |
| `hevc_vulkan` | QP 31 | 5.37 MB | 0.947 |
| `hevc_vulkan` | QP 34 | 3.49 MB | 0.941 |
| `libsvtav1` | CRF 30 | 7.65 MB | 0.952 |
| `libsvtav1` | CRF 35 | 4.97 MB | |
| `libsvtav1` | CRF 40 | 3.08 MB | |
| `libx265` | CRF 22 | 6.04 MB | 0.951 |

Each 6 QP steps halve or double the size (2.03× and 2.08× measured). The slider has ten levels;
**the default, 3, is HEVC QP 28 or AV1 CRF 30**, which match in SSIM:

- HEVC QP: 31, 30, 29, 28, 27, 26, 25, 24, 23, 22 (levels 0 to 9);
- AV1 CRF: 35, 33, 32, 30, 29, 28, 27, 26, 25, 24;
- `libx265` CRF = QP − 6 (CRF 22 matched QP 28's SSIM with fewer bytes).

The lowest level stops at QP 31: past it, grain and fine texture start to go (inference from the
SSIM slope). The listing's estimate is 4 bits per pixel-second at QP 28, doubling every 6 QP
lower (`glister_domain::VideoRescaling::estimated_size`); it is a guess that orders the list, the
real size gate decides.

## 3. Why ffmpeg, not GStreamer

- **Audio**: GStreamer's `qtdemux` drops the AAC priming packet an MP4 edit list skips (236 packets
  in, 235 out), so no GStreamer remux can keep every audio packet. ffmpeg's stream copy keeps every
  packet, the priming packet at −1024 and each payload's hash (measured).
- **Metadata**: `qtmux` and `mp4mux` write neither the creation time, the location, nor make and
  model given as tags (measured).
- **Encoder**: Vulkan HEVC exists here only in ffmpeg.

ffmpeg is a subprocess, as `cjxl` is for heavy pictures, and runs at the job's idle priority.
ffmpeg alone is not enough for metadata either: without `use_metadata_tags` it drops Apple's
`mdta` keys, and in MP4 it writes the location as `loci`, not `©xyz` (measured). Glister therefore
carries the original's `moov/udta` and `moov/meta` boxes verbatim, its `mvhd` times and its video
`tkhd` display matrix into the result (`reencode/movie.rs`), then checks them through `ffprobe`.

## 4. The corruption gate

Both files are decoded in full, scaled to 320 px wide (`flags=area`), each frame numbered on a
common one-second time base, and compared frame by frame with `psnr` (measured):

| Result | Worst frame |
|---|---|
| Intact, every quality level | 44 dB or more (40 dB on GStreamer's sharp-edged SMPTE bars) |
| A band of garbage over 5 % of one frame | 26.7 dB |
| One grey frame | 15.8 dB |
| One green frame | 4.8 dB |
| Vulkan HEVC result with damaged bytes, decoded without an error | 20 dB |

The threshold is **30 dB on each of Y, U and V**. The decoder alone does not catch corruption: the
damaged result decoded cleanly. Without the common time base, `psnr` pairs frames by timestamp,
and two files whose time bases differ are compared against the wrong frames (seen during the
implementation: 6 dB on an intact result).

## 5. Containers

AV1 is refused in QuickTime by ffmpeg ("only supported in MP4 and AVIF"), and PCM in MP4 becomes
`ipcm`, which few players read. So the result is MP4 when every other stream is audio MP4 holds as
it is (AAC, MP3, AC-3, E-AC-3, Opus, FLAC, ALAC); otherwise the original's own QuickTime (HEVC
only) or Matroska; otherwise the video is skipped and the report says why.

## 6. Known limits

- 10-bit, HDR (PQ, HLG), interlaced, several video streams and cover pictures are skipped.
- A source whose edit list hides some frames fails the frame-count gate: kept, not re-encoded.
- Only measured on synthetic clips; timing on real phone videos is unknown.
- The 30 dB frame threshold is calibrated on synthetic clips only; real phone footage (dark
  scenes, heavy grain) may need it revised once measured.
- A result GStreamer cannot read at its frame size with a duration is skipped, though ffmpeg
  read it: the library reads videos with GStreamer (an AV1 result without a GStreamer AV1 parser).
- Quitting Glister stops a running job and waits for it; a crash leaves `ffmpeg` and its working
  file until it ends (the next job removes the file).
