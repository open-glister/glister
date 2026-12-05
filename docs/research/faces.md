# People: face detection and recognition — design and selection study

Status: research, 2026-12-03. Nothing here is implemented or decided. Plan context:
`docs/plan.html` puts "local AI search, faces" in M5 and the sidebar shows "PEOPLE (later)".

Evidence labels: **measured** (run here, see §3.1), **published** (cited source),
**inference** (reasoned, not verified).

## 0. Summary

- **Models**: ship **YuNet** (detector, MIT, 230 KB) and **SFace** (embedder, Apache-2.0,
  39 MB). They are the only accurate-enough pair whose publisher grants a GPL-compatible
  licence on the weights. PhotoPrism and digiKam moved to the same pair for this reason.
  InsightFace (SCRFD, ArcFace, buffalo_l), AdaFace and EdgeFace weights are non-commercial, so
  Glister cannot ship them in a GPL package. No candidate has clean training data (§1.3).
- **Runtime**: the `ort` crate linked to Debian's own `libonnxruntime`, using the CPU execution
  provider only. GStreamer's bad plugins and PipeWire already pull in Debian's
  `libonnxruntime1.23`. Use no GPU and no NPU. The pipeline is bound by JPEG decoding, not by
  the models.
- **Cost on Juniperus**: about **12 min for 50k photos and 10k faces** using 4 idle-priority
  threads, or about 6 min with a fast JPEG decode. Clustering all 10k faces takes 0.12 s.
- **Design**: a separate indexer process. Separate the facts the user owns from the state the
  machine owns. People are created only by the user. Unnamed groups are disposable machine
  clusters. Every correction is stored on a face ("this face is X", "not X", "not a face"), so
  a re-run or a model upgrade only recomputes the machine-owned state.

## 1. Models

### 1.1 Detection

| Model | WIDER FACE val AP (easy/med/hard) | Size | CPU cost, 1 thread (measured) | Weights licence | Training data |
|---|---|---|---|---|---|
| **YuNet** 2023mar / 2026may (OpenCV Zoo) | 0.834 / 0.824 / 0.708 at 640 [1]; 0.884 / 0.866 / 0.750 with OpenCV's eval tool [1]; 0.892 / 0.883 / 0.811 in the training repository [2] | 0.23 MB, about 75k params, 5 landmarks | 3.5–4.8 ms at 640²; **~9 ms at 1024×768** (ORT) | **MIT** [1] | WIDER FACE with SCRFD-derived labels [2] |
| SCRFD-500M-KPS | 90.97 / 88.44 / 69.49 [3] | 2.5 MB | 8 ms at 640² | InsightFace: non-commercial research only [4] | WIDER FACE |
| SCRFD-10G-KPS (in buffalo_l) | 95.40 / 94.01 / 82.80 [3] | 17 MB | 160–180 ms at 640² | non-commercial [4] | WIDER FACE |
| RetinaFace R50 / MobileNet-0.25 (biubug6) | about 95.5 / 94.0 / 84.4; about 90.7 / 88.2 / 73.8 [5] | 105 MB / 1.7 MB | not run | MIT code; trained on WIDER plus InsightFace annotations, which are non-commercial [6] | WIDER FACE |
| YOLO5Face n / s | 93.61 / 91.52 / 80.53; 94.33 / 92.61 / 83.15 [7] | 1.7M / 7.1M params | not run (2.1 / 5.8 GFLOPs) | GPL-3.0 (repository) [7] | WIDER FACE (+ multi-task set) |
| BlazeFace full-range (MediaPipe) | no WIDER figure; built for faces covering at least ~5 % of the frame, 192² input [8] | 1.1 MB | — | Apache-2.0 [8] | Google's own data |

WIDER FACE is released for non-commercial research (CC BY-NC-ND 4.0 on its official mirror) [6],
so every detector in the table carries that origin. BlazeFace is the exception, but it misses
the small faces in group photos unless the picture is tiled. YOLO5Face-s beats YuNet on
hard-case AP by 8 to 12 points at about 30 times the compute. Its GPL-3.0 label would fit
Glister, but its weights are only on Google Drive, and its "corresponding source" (the training
data) has the same WIDER problem. YuNet's recall is enough for a family library, where most
faces are medium to large. Both detectors lose recall past about ±30° of roll [9], so apply
the EXIF orientation before detecting.

### 1.2 Recognition (embedding)

| Model | Accuracy | Dim / input | Size | CPU per face, 1 thread (measured) | Weights licence | Training data |
|---|---|---|---|---|---|---|
| **SFace** (MobileFaceNet + SFace loss, OpenCV Zoo) | LFW 99.40 (with YuNet detection) [10]; TAR 0.960 at FAR about 0.14 % on PhotoPrism's 88k-face real library [9] | 128 / 112² | 39 MB fp32 (int8: 9.9 MB, but 3× slower on the CPU, measured) | **Apache-2.0** [10] | **not disclosed**: issues #313, #318, #323 have been open since July 2026 with no answer [11]; the paper uses CASIA-WebFace, VGGFace2 and MS1MV2 |
| ArcFace R50, w600k (buffalo_l) | LFW 99.83, IJB-C(1e-4) 97.25 [4]; PhotoPrism TAR 0.994 at FAR 0.14 % [9] | 512 / 112² | 174 MB | 113–120 ms | non-commercial [4] | WebFace600K |
| ArcFace MobileFaceNet, w600k (buffalo_s) | LFW 99.70, IJB-C 95.02 [4]; PhotoPrism TAR 0.965 [9] | 512 / 112² | 14 MB | 8 ms | non-commercial [4] | WebFace600K |
| AuraFace v1 (fal) | LFW 99.65, CFP-FP 95.19, AgeDB 96.10 [12]; PhotoPrism TAR 0.931 at FAR 0.14 % [9] | 512 / 112² | 261 MB (IResNet-100) | 195–206 ms | Apache-2.0 for `glintr100.onnx` only; the SCRFD file in the same repository is InsightFace's [13] | "commercially available data", not named [12] |
| AdaFace R100 | LFW 99.82, IJB-C 97.66 (WebFace12M) [14] | 512 | ~250 MB | ~R100 | non-commercial; MSU licence needed for anything else [14] | MS1M / WebFace |
| EdgeFace XS | LFW 99.73, IJB-C 94.85 [15] | 512 | 1.77M params | — | CC BY-NC-SA 4.0 [15] | WebFace |
| dlib ResNet v1 | LFW 99.38 [16] | 128 / 150² | 22 MB (dlib `.dat`) | — | CC0 (public domain) [16] | ~3M scraped faces, FaceScrub, VGG |
| FaceNet (davidsandberg, VGGFace2) | LFW 99.65; PhotoPrism TAR 0.832 at FAR 1.43 % [9] | 512 / 160² | 92 MB | — | MIT code; PhotoPrism lists the weights as "unknown" [9] | VGGFace2 |

### 1.3 Licence verdict

- **InsightFace (SCRFD, ArcFace, buffalo_*, antelopev2)**: "ALL models are available for
  non-commercial research purposes only" [4]. A "non-commercial" condition is a further
  restriction that GPL-3.0 §7/§10 forbids on the covered work. Glister cannot bundle these
  weights, and the project should not mirror them either. Immich downloads them at run time
  from its own Hugging Face mirror, labelled "License: insightface" [17]. PhotoPrism fetches
  them only from upstream, and only when the user sets `INSIGHTFACE_ACCEPT_LICENSE=1` [9].
  "Personal photo management" is not obviously "research", so even a gated download is grey.
- **YuNet + SFace**: the publisher (OpenCV) states MIT and Apache-2.0 for the weight files
  themselves. Both licences are GPL-3.0-compatible, so shipping the weights in the `.deb` is
  defensible. The residual risk is that the training data does not match: WIDER FACE is
  non-commercial and SFace's data is undisclosed. Whether training-data terms bind the weights
  is legally unsettled. PhotoPrism ships this pair as "weights may be redistributed" [9].
  digiKam 8.6 downloads the same files from files.kde.org and uses them by default [18][19].
  OpenCV 5 tutorials use them too.
- **AuraFace** has the most explicit commercial intent, but it scored lowest of the
  ArcFace-class models on PhotoPrism's benchmark (0.931). It costs 10 to 15 times more CPU per
  face than SFace and is 7 times larger. It is not worth it as the default.
- **dlib** is the only CC0 model, but its accuracy is MobileFaceNet-class, it needs a non-ONNX
  runtime, and its data was scraped.
- **Debian main**: the 2025 General Resolution that would have kept models without training
  data out of `main` was withdrawn without a vote [20], so the question is open. Glister's own
  `.deb` can ship the models. A future Debian upload would put them in a separate package,
  likely in `non-free`.

**Best legally redistributable option: YuNet (2026may, dynamic input) + SFace 2021dec, fp32.**
Pin SHA-256 hashes, for example YuNet 2026may is `ebafce4e…22f0f0`. Do not ship the int8
variants: they were 3× slower on Zen 5 in our run.

## 2. What others do

| App | Pipeline | Grouping | Corrections and how long they last |
|---|---|---|---|
| **Immich** | Detection on the 1440 px preview with buffalo_l by default (also antelopev2, buffalo_m and buffalo_s), then ArcFace 512-d, stored in Postgres with a vector index [21] | Modified DBSCAN with core points; minFaces 3, maxRecognitionDistance 0.5 (cosine), minScore 0.7. Faces are processed one by one; a new face takes the person of its nearest face within the distance; HDBSCAN was rejected because it has no notion of cluster evolution [22] | Merge, hide, feature photo, manual box (1.127), reassign and unassign. Matching is nearest-neighbour, so a wrong manual assignment becomes an anchor. A third-party tool reports that a full re-run discards manual merges and fixes [23] |
| **PhotoPrism** | YuNet (default) or SCRFD on 720 px thumbnails; SFace (default), FaceNet, AuraFace or ArcFace; detector cutoffs 65/85 on a 0–100 scale [9] | DBSCAN-style linking; core 5, or 3 for manual clusters; centroid plus a radius at the 95th percentile; per-model thresholds (SFace: link distance 0.72, accept 0.95 Euclidean, so cosine ≥ 0.74 and ≥ 0.55); crops under 112 px are not clustered; ambiguous matches are refused within a 0.01 margin; "collision radius" when another person falls inside a cluster [9] | **The best prior art**: removed names stay removed, even in forced runs; regenerating with a new detector keeps names, people, review state and rejections; a named face "claims" the nearest new detection; a reset clears only automatic assignments [9] |
| **digiKam 8.6** | YuNet, then SFace; quality assessment drops blurry or small faces [18] | No unknown-face clustering. A KNN+SVM classifier is trained only on confirmed faces [18] | "Ignore" excludes a face from later scans; rejected suggestions are **not stored** and ignored faces are not learned, on purpose, because an ignored stranger could swallow real matches [24] |
| **Ente** | YOLOv5s-face, custom similarity alignment, MobileFaceNet, plus blur and pose metrics; ONNX Runtime on the device [25] | "Linear incremental clustering", in chronological order; incremental and batch runs give the same result [25] | Merge, split and ignore on mobile; the desktop app is view-only. Named or changed groups become encrypted "person entities", synced so feedback is given once [25] |
| **Apple Photos** | One network detects face and upper body; separate face and body embeddings; runs on the Neural Engine in under 4 ms per face [26] | Pass 1: conservative greedy agglomerative clustering, with body similarity used only inside a "moment". Pass 2: HAC with median linkage on faces. The K largest clusters become the gallery. Each person is a **set of exemplars**, and new faces are matched by sparse coding [26] | Naming and confirmation feed the gallery choice; an out-of-distribution branch filters non-faces [26] |
| **Google Photos** | Server-side (FaceNet lineage) | Face groups | Name a group; label two groups the same → "merge?" (cannot be undone); "Same / Different / Not sure" prompts; remove results from a group; per-photo edit of a label; turning off face groups deletes groups, models and labels [27] |
| **Shotwell 0.32** | Haar cascades by default; optional OpenCV res10 SSD detection plus OpenFace nn4.small2 128-d (build flag, models fetched by hand) [28] | No clustering; dot product against reference faces [28] | Manual rectangles plus names. The maintainer's `photo.db` has **2** `FaceLocationTable` rows (aggregate count only) |
| **Fotema** (GTK4/Rust, GPL) | BlazeFace through `ort`; an open, unmerged PR moves to ArcFace R50 downloaded from Immich's mirror [29] | Cosine similarity 0.42; faces under 24 px hidden; clustering 10k faces on the UI thread froze GNOME, so it moved to a worker [29] | "This is not X" stored as a permanent negative rule; ignore or restore; delete a person → their faces return to "Unknown" [29] |

Lessons:
1. Corrections stick only when they live on faces and people the machine never rewrites
   (PhotoPrism). Corrections stored as cluster state are lost on re-runs (Immich).
2. Use several confirmed exemplars per person rather than one nearest neighbour or one
   centroid (Apple, PhotoPrism quantiles). That keeps one bad anchor from poisoning a person.
3. Two faces in the same photo are different people: a free cannot-link.
4. Thresholds belong to a model. Changing the model means re-embedding, never mixing spaces.

## 3. Runtime in Rust

### 3.1 Measurements (Juniperus, 2026-12-03)

Conditions: Ryzen AI Max+ PRO 395, `balanced` profile, on AC. Other agents' builds had just
finished (load average 3–4). ONNX Runtime 1.32.0 (PyPI wheel, CPU EP, `intra_op=1` unless
noted) and tract 0.23.11 (Python bindings, the same engine as `ort-tract`). Inputs were random
tensors, and each value is the median of 15–60 runs. Repeat runs varied by up to ±40 %, so
read the values as orders of magnitude. Scripts and models are in `/tmp/glister-faces`; no
personal images were used.

| Model, input | ORT 1 thread | ORT 2 threads | ORT 4 threads | tract 1 thread |
|---|---|---|---|---|
| YuNet 640×640 | 3.5–4.8 ms | 1.9–2.0 | 1.4–8.5 (noisy) | 16 ms |
| YuNet 1024×768 | 8.9–9.4 ms | 5.2–15.8 | 4.4–15.6 | 41 ms |
| YuNet 1440×1088 | 110–150 ms (a cliff; avoid) | 44–91 | 50–57 | — |
| SCRFD-10G 640×640 | 157–183 ms | 78–93 | 53–58 | 223 ms |
| SFace 112² | 13–21 ms | 12–18 | 11–13 | 19 ms |
| ArcFace MBF 112² | 8.0–8.8 ms | 10 | 3.5–8 | 14 ms |
| ArcFace R50 112² | 113–120 ms | 52–63 | 36–55 | 92 ms |
| AuraFace R100 112² | 192–206 ms | 96–116 | 64–82 | — |
| All-pairs cosine similarity, numpy, 1 thread | 10k×128: 0.12 s · 10k×512: 0.18 s · 50k×128: 2.8 s | | | |

YuNet plus SFace in one ORT process uses about 100 MB RSS. Small models do not scale with
`intra_op` threads, so parallelise across photos (N workers × 1 thread) and share one session
per model.

### 3.2 Options

| Runtime | Verdict |
|---|---|
| **`ort` (pykeio) → system ONNX Runtime** | Recommended. Its default build downloads pyke binaries and targets API 31. For Debian, use `default-features = false` with `pkg-config` or `load-dynamic` plus **`api-23`**. Debian has `libonnxruntime1.23` (testing, MLAS CPU EP plus a oneDNN provider; already pulled in by `gstreamer1.0-plugins-bad` and `libspa-0.2-modules`) and 1.27.1 in experimental. The soname is `libonnxruntime.so.1.23`, so a normal `dh_shlibdeps` dependency follows Debian transitions with a rebuild. The current release is 2.0.0-rc.15, so pin the exact version (`=`). |
| `tract` (pure Rust), or `ort-tract` behind the same `ort` API | Viable fallback: no C++ dependency, everything is vendored crates, and the same `ort` code runs on it. Measured 1–4.5× slower (YuNet 41 vs 9 ms) but faster on R50. It ran every model tested. |
| `candle` | CPU, CUDA and Metal only; no ROCm or Vulkan; partial ONNX support (`candle-onnx`). The models would need to be ported. Not a fit. |
| `burn` | Generates Rust from ONNX at build time; wgpu/Vulkan backend would cover all three machines. Op coverage, first-run shader autotuning and maturity are risks. Revisit only if GPU inference becomes necessary. |

Execution providers on the maintainer's hardware:

- **CPU (all machines)**: enough, see §3.3.
- **Radeon 8060S / 7900 iGPU**: ONNX Runtime removed its ROCm EP in 1.23. MIGraphX is
  now an out-of-tree plugin EP that needs AMD's ROCm wheels and is not in Debian [30]. The
  WebGPU EP (Vulkan) is marked "experimental, may produce incorrect results" and is not in
  Debian's build [31]. The iGPU also renders GTK's frosted glass. A compute job on the same GPU
  competes with the 90 fps budget, and on Strix Halo CPU and GPU share one package power limit
  (inference). The 7900's 2-CU iGPU is useless for this.
- **XDNA2 NPU**: needs the Vitis AI EP from the Ryzen AI SDK (12.9 GB tarball, XRT,
  out-of-distribution packages). It silently falls back to the CPU when the EP fails, and some
  outputs are wrong or NaN [32]. It cannot be packaged. Not viable.
- **RTX 4090 (Ulmus)**: CUDA EP would cut model time to about 1 ms, but decoding dominates
  (below), so the whole job gets at most about 15–25 % faster. Ulmus is an evaluation host,
  not a library machine. Not worth bundling about 1 GB of CUDA libraries.

### 3.3 Throughput estimate (50k photos, 10k faces, 4 workers at idle priority)

Per photo: full decode of a 12 MP JPEG takes 45 ms with glycin or 13 ms with zune-jpeg
(`docs/progress.md`). Applying orientation and resizing to 1024 px takes about 3 ms (inference).
YuNet at 1024 takes about 9 ms. Per face: alignment takes under 0.2 ms and SFace about 17 ms.

| Machine | Default (YuNet + SFace) | With fast scaled decode | Heavy non-free (SCRFD-10G + R50) |
|---|---|---|---|
| Juniperus (16C Zen 5) | 50k × 57 ms / 4 ≈ **12 min**, plus faces 10k × 17 ms / 4 ≈ 0.7 min | ≈ 6 min | ≈ 45 + 5 min |
| Workstation Ryzen 9 7900 (12C Zen 4, ~1.2× slower per thread, inference) | ≈ 15 min | ≈ 7 min | ≈ 1 h |
| Ulmus 9950X3D2 (CPU only) | ≈ 11 min | ≈ 5 min | ≈ 45 min; ≈ 13 min with CUDA |
| A 100-photo import | ≈ 1.5 s | | |

The initial backfill is a one-time job of roughly 10 minutes. Clustering is negligible (0.12 s).

The "fast scaled decode" column is an estimate; §3.4 measures it and finds that it changes the
embeddings.

### 3.4 Scaled JPEG decode for the scan (#50, measured 2026-12-05)

Candidate: decode a JPEG with `jpeg-decoder` at the smallest DCT scale (1/2 or 1/4) that keeps a
1,024 px long edge, detect on it, and align from it too unless a face would be upscaled for the
112 px crop (crop scale above 1), in which case decode again as large as that face needs. Other
formats keep the full glycin decode. **Not adopted**: see consistency below.

Conditions: Juniperus, `power-saver` profile (as set at the time), on AC, about 96 % idle before
each run (load average 3–4), release build, `nice -n 19` under `tools/isolated`, each run in a
systemd scope of its own so the CPU time includes glycin's loaders (`face_throughput --photos DIR`).
Synthetic JPEGs, q92 4:2:0 with grain so they weigh what phone files weigh (3.9–4.6 MB at 12 MP,
14 MB at 48 MP): *faces*, the six test photos cropped to 4:3 and upscaled to 4000×3000 or
8000×6000 (7 faces per photo on average); *plain*, a fractal texture without faces. Second of two
runs; the first agreed within about 15 %.

| Set | Current: photos/s at 1 / 2 / 4 threads | CPU ms per photo | Candidate: photos/s | CPU ms per photo |
|---|---|---|---|---|
| 12 MP, faces | 3.3 / 4.5 / 5.1 | 309 / 443 / 762 | 3.4 / 5.2 / 5.6 | 309 / 405 / 680 |
| 12 MP, plain | 5.9 / 7.3 / 9.8 | 172 / 269 / 385 | 10.6 / 14.4 / 14.5 | 112 / 154 / 284 |
| 48 MP, faces | 1.3 / 2.1 / 2.7 | 789 / 967 / 1,392 | 1.7 / 3.1 / 4.1 | 615 / 672 / 871 |
| 48 MP, plain | 1.6 / 2.8 / 4.0 | 615 / 708 / 912 | 3.1 / 7.5 / 9.6 | 358 / 288 / 428 |

Decode alone, one thread, wall / CPU per photo: 12 MP, glycin 135 / 138 ms, 1/2 scale 73 / 90 ms;
48 MP, glycin 487 / 493 ms, 1/4 scale 215 / 235 ms. `jpeg-decoder` at full size is slower than
glycin (141 / 199 and 526 / 728 ms). The 12 MP faces set barely gains, probably because most of its
faces are small enough to need the second decode (inference). In both paths the CPU time per
photo grows 2–2.5× from 1 to 4 threads (not investigated).

Consistency, current path against candidate, 113 clusterable faces on the six test photos and
their 12 and 48 MP versions:

- Embeddings: minimum cosine similarity 0.922; box IoU at least 0.939; three
  photos gain one weak extra face; one face stops being clusterable. A new face's similarity to an
  old face of another photo moves by 0.0065 (median), 0.043 (99th percentile), 0.097 at most, with
  9 crossings of `T_link`, `T_auto` or `T_suggest` over 11,702 pairs.
- Cause: YuNet's landmarks move when its 1,024 px input is resampled differently. The current
  pipeline fed a box-filtered half-size copy of glycin's own decode, still aligning from full size,
  drifts as much (minimum 0.930). The crop is not the cause: with the current landmarks, aligning
  from the reduced decode keeps at least 0.988 while the crop scale stays at most 1. A different
  decoder alone (`jpeg-decoder` at full size instead of glycin) keeps 0.984, moves pair
  similarities by 0.043 at most and crosses no threshold.

The minimum is far below the 0.98 needed to keep new faces comparable with already named ones, and
the largest move is twice the assignment margin (0.05), so the default stays. Options for the
maintainer:

1. Treat the scaled decode as a new pipeline version that re-embeds every face (a rescan).
2. Use the scaled decode only to skip photos without faces, and run the current path unchanged,
   detection included, on photos with faces (identical embeddings). It costs a reduced decode and
   a detection more on every photo with faces (12 MP: about 112 ms of CPU), so it pays only when
   more than about 58–65 % of photos have no face, and it must first be shown never to miss a
   photo's only face. Aligning from a full decode with landmarks from the reduced detection keeps
   the drift above.
3. Keep the current path.

## 4. Proposed design for Glister

### 4.1 Pipeline

1. **Queue**: photos (not videos, in v1) without a `face_scans` row for the active model.
2. **Decode** the full image once, apply the EXIF orientation, and resize to 1024 px on the
   long edge (stay below the measured cliff above 1.5 MP). When People is enabled at import,
   reuse the thumbnail decode.
3. **Detect** with YuNet. Decode its 12 output tensors and run NMS in Rust (about 100 lines;
   no OpenCV dependency). Store faces scoring ≥ 0.6.
4. **Quality**: detector score, short side in source pixels, Laplacian blur, and landmark
   symmetry for pose. A face is *clusterable* only if, for example, score ≥ 0.85 and side
   ≥ 48 px. Calibrate these values. Other faces are stored and can be assigned by hand, but
   they never drive automatic decisions.
5. **Align** with a 5-point similarity transform (Umeyama) to the ArcFace 112×112 template,
   cropped from the *full-resolution* decode so small faces stay sharp. Then **embed** with
   SFace and L2-normalise.
6. **Face thumbnail**: a 160 px JPEG in the cache (about 8 KB; about 80 MB per 10k faces). The
   People grid then never decodes originals.
7. Commit each batch (for example 50 photos) in one short transaction, then **re-assign and
   re-cluster** (§4.3) and notify the UI through the single notification path.

**Where it runs**: in a **separate indexer process**. It is the same binary under a hidden
subcommand and loads `libonnxruntime` only there, so cold start stays under 225 ms and a C++
crash cannot kill the window. Run it at nice 19, `SCHED_IDLE`, with idle I/O priority (reuse
Sustain's priority module), using `cores/8` worker threads (4 on Juniperus) and ORT
`intra_op=1`. Pause it on battery or the `power-saver` profile. Pause and resume through a pipe
message **at batch boundaries**, never with SIGSTOP, which could freeze it while it holds the
SQLite write lock. Use WAL and `busy_timeout`. Measure grid frame timings with the indexer
running, as AGENTS.md requires. Add "pause while scrolling or viewing" only if a regression
shows up, because the shared power budget is the plausible risk.

### 4.2 Schema sketch (one appended migration)

```sql
CREATE TABLE face_models (            -- one row per detector+embedder pair ever used
    id INTEGER PRIMARY KEY,
    detector TEXT NOT NULL,           -- e.g. 'yunet-2026may:<sha256>'
    embedder TEXT NOT NULL,           -- e.g. 'sface-2021dec:<sha256>'
    dims INTEGER NOT NULL
);
CREATE TABLE face_scans (             -- photo scanned by model (zero faces is a result too)
    item_id INTEGER NOT NULL REFERENCES media_items (id) ON DELETE CASCADE,
    model_id INTEGER NOT NULL REFERENCES face_models (id),
    PRIMARY KEY (item_id, model_id)
) WITHOUT ROWID;
CREATE TABLE persons (                -- created ONLY by the user
    id INTEGER PRIMARY KEY,
    name TEXT,                        -- NULL only for a hidden anonymous person
    hidden INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1)),
    cover_face_id INTEGER REFERENCES faces (id) ON DELETE SET NULL,
    CHECK (name IS NOT NULL OR hidden = 1)
);
CREATE TABLE faces (
    id INTEGER PRIMARY KEY,
    item_id INTEGER NOT NULL REFERENCES media_items (id) ON DELETE CASCADE,
    x REAL NOT NULL, y REAL NOT NULL, w REAL NOT NULL, h REAL NOT NULL, -- 0..1, displayed orientation
    landmarks BLOB,                   -- 5 × (x, y) f32, normalised; NULL if user-drawn
    origin INTEGER NOT NULL,          -- 0 detector, 1 user-drawn, 2 imported (Shotwell)
    score REAL, quality REAL,         -- NULL when user-drawn
    status INTEGER NOT NULL DEFAULT 0,-- 0 face, 1 not a face (user), 2 ignored (user)
    person_id INTEGER REFERENCES persons (id) ON DELETE SET NULL,
    assigned_by INTEGER,              -- NULL none, 0 auto, 1 user
    cluster_id INTEGER,               -- machine-owned, recomputed, no FK
    CHECK ((person_id IS NULL) = (assigned_by IS NULL)),
    CHECK (status = 0 OR person_id IS NULL)
);
CREATE INDEX faces_item ON faces (item_id);
CREATE INDEX faces_person ON faces (person_id) WHERE person_id IS NOT NULL;
CREATE TABLE face_embeddings (
    face_id INTEGER NOT NULL REFERENCES faces (id) ON DELETE CASCADE,
    model_id INTEGER NOT NULL REFERENCES face_models (id) ON DELETE CASCADE,
    vector BLOB NOT NULL,             -- dims × f32 LE, unit length (10k × 128 = 5 MB)
    PRIMARY KEY (face_id, model_id)
) WITHOUT ROWID;
CREATE TABLE face_rejections (         -- "not this person": a face–person cannot-link
    face_id INTEGER NOT NULL REFERENCES faces (id) ON DELETE CASCADE,
    person_id INTEGER NOT NULL REFERENCES persons (id) ON DELETE CASCADE,
    PRIMARY KEY (face_id, person_id)
) WITHOUT ROWID;
```

**Ownership rule (the core invariant).** The user owns `persons`, `assigned_by = 1`,
`status ≠ 0`, `origin ≠ 0` and `face_rejections`. The machine owns detector faces carrying none
of those facts, `assigned_by = 0`, `cluster_id`, `face_embeddings` and `face_scans`. Re-runs,
re-clustering and model upgrades write only machine-owned state. One test enforces this as a
property: apply random corrections, re-run everything (including a different model), and check
that every user fact is unchanged.

**Geometry**: boxes are stored in displayed orientation. Whatever changes the geometry (rotate,
crop, straighten in M3) applies the same transform to the item's face boxes and drops their
embeddings for re-computation. Boxes follow the pixels, and no re-detection is needed after an
edit.

**Model upgrade or re-scan of an item**: match new detections to existing faces by IoU ≥ 0.5,
greedily from the highest IoU.

| Case | Action |
|---|---|
| Match, face has no user facts | Update its box, landmarks and score |
| Match, user-drawn face | Keep the user's box |
| Match, `status = 1` (not a face) | Drop the new detection: the user suppressed it |
| Old face with no match and no user facts | Delete it |
| Old face with no match and user facts | Keep it and re-embed it from its box (for a user-drawn box, run the detector inside the crop to get landmarks) |
| New detection with no match | Insert it |

Then embed everything with the new model and recompute all machine state. People and their
confirmed faces carry over at once; thresholds come from the new model's entry.

### 4.3 Assignment and clustering (deterministic; full recompute is cheap)

Run after each batch and after each correction. All of it is brute-force dot products, about
0.1 s at 10k faces.

1. **Clear** every `assigned_by = 0` assignment.
2. **Exemplars**: for each person (hidden ones included), the user-assigned, clusterable faces.
3. **Auto-assign** each clusterable, unassigned face `f`:
   - **Score**: for each person P without a rejection `(f, P)`, the mean of the top-3 cosine
     similarities to P's exemplars (Apple's exemplar set, robust to one wrong anchor).
   - **Threshold**: assign the best P when score ≥ `T_auto` and it beats the runner-up by
     `margin`.
   - **Same photo**: a person appears at most once per photo. If a user-assigned face there is
     already P, skip P; when several faces compete for P, the best score wins.
   - Faces scoring between `T_suggest` and `T_auto` are not stored; they feed "Review" on
     demand.
4. **Cluster** the rest with DBSCAN (`minPts = 3`, link at `T_link`), processing faces in id
   order. Two faces from the same photo are never linked. Clusters of 3 or more faces show as
   "Unnamed"; new `cluster_id`s keep the previous id with the largest overlap (Jaccard ≥ 0.5),
   so the UI stays stable. Unnamed clusters are disposable by design, which is why no
   correction is ever stored on them.
5. **Suggest whole clusters**: average-link similarity between a cluster and each person; at or
   above `T_suggest` the UI offers "Is this X?" for the whole group.

Starting thresholds for SFace, in cosine similarity, to be calibrated:

| Threshold | Value | Source |
|---|---|---|
| `T_link` | 0.74 | PhotoPrism cluster distance 0.72 [9] |
| `T_auto` | 0.55 | PhotoPrism accept distance 0.95 [9] |
| `T_suggest` | 0.36 | OpenCV's 1:1 verification threshold, 0.363 [10] |
| `margin` | 0.05 | |

**Calibration without viewing a single photo**: pairs of faces from the *same photo* give the
impostor distribution for free; user-confirmed pairs give the genuine one. Set `T_auto` at
about 0.1 % false accepts from aggregate histograms of the maintainer's library, which is
allowed under AGENTS.md "Personal data". Store the thresholds with `face_models`.

### 4.4 Corrections: exact semantics

| User action | Stored fact | Effect on later runs |
|---|---|---|
| Name an unnamed cluster | New person; members get `assigned_by = 1` | They become exemplars; similar faces follow automatically |
| "Is this X?" → Yes / No | Assign (user) / reject `(f, X)` | No: never auto-assigned to X again, under any model |
| "Not X" on a face | Unassign, plus a rejection `(f, X)` | As above; the face can still join other people or clusters |
| Move to Y (also "split": select, then move to a new person) | `person = Y`, user; adds `(f, X)` when it came from X | Sticks; it cannot fall back to X even if Y is deleted |
| Not a face | `status = 1` | Excluded everywhere, and re-detections at that spot are suppressed |
| Ignore face (a real stranger) | `status = 2` | Excluded from clustering and suggestions; stays visible in the viewer overlay as "ignored" |
| Hide person / hide an unnamed cluster | `hidden = 1` (a cluster first becomes an anonymous hidden person) | New faces of that person auto-assign to it and stay hidden. This is the durable "stranger" mechanism |
| Merge A into B | Move A's faces; rejections `(f, A)` → `(f, B)`, dropping any that conflict with a user assignment; delete A | Permanent; as in Google Photos, there is no undo in v1 |
| Draw a missing face | `origin = 1`, box only, then embed | Survives every re-run |
| Delete person | Its faces become unassigned and its rejections are deleted | Faces may re-cluster |

### 4.5 UI flows (fitting the plan's glass style)

- **Sidebar "People"**: named people sorted by face count, with round face crops. Below them:
  "Unnamed (n)" and "Hidden".
- **Person page**: the person's photos in the normal grid, or a toggle to show face crops for
  corrections. Header actions: Rename, Merge with…, Hide, and "Review (n)". Multi-select of
  faces offers "Not X", "Move to…" (an autocomplete popover with "New person…") and "Not a face".
- **Unnamed**: the largest clusters first. Each card has "Name…", "Is this X?" (Yes/No when a
  suggestion exists), "Hide", and a selection mode that names only the selected faces (a split).
- **Review**: a dense keyboard flow, one face at a time with Y/N and arrows, or a grid with
  bulk Yes.
- **Viewer and inspector**: the ⓘ panel gets a "People" row (names plus "＋"). Hovering a name
  outlines that face on the picture. Clicking a face opens the same "who is this?" popover, and
  "＋" draws a box. The overlay is never drawn unless the inspector is open.
- **Settings**: People is **off by default**; "Enable people recognition" shows the model
  licences, the one-time estimate ("about 12 min on this computer"), progress, Pause, and
  "Delete all face data".

### 4.6 Privacy

- **Off by default**, everything local, no network at all: the models ship in the package.
- **Embeddings are biometric data.** Under GDPR, Art. 9 covers them, though the household
  exemption of Art. 2(2)(c) applies to a personal library. They live only in the library
  database and are never written to files, exports or logs. `--profile` reports counts and
  timings only.
- **"Delete all face data"** removes faces, embeddings, people and the face crops, then runs
  `VACUUM`, after confirmation.
- Export of resized copies never carries embeddings. Whether names go into files depends on
  decision 5. Backups of the library database contain the embeddings (5 MB), so they inherit
  its sensitivity.

### 4.7 Milestone and effort

People needs the M2 viewer and inspector and the M3 geometry hook (boxes follow edits). Place it
as **M5b "People"**, after duplicate review, before "local AI search". The face crate (model
loading, alignment, indexer process) is also the foundation for CLIP-style search later.

| Work package | Effort (agent-weeks, inference) |
|---|---|
| Indexer process, YuNet decode and NMS, alignment, SFace, schema, scheduling and pausing, licences and SHA pins | 1.5 |
| Assignment, clustering and correction semantics, plus the property tests (corrections survive re-run and model swap) | 1 |
| UI: People, person page, Unnamed, Review, viewer overlay and popover, draw box | 2 |
| Threshold calibration (aggregate only) and frame-time and throughput measurements on the three machines | 0.5 |
| **Total** | **≈ 5** |

**Test fixtures**: public-domain portraits with several photos of the same people, for example
NASA astronaut portraits (US federal works). Record their sources like
`docs/showcase-sources.md`. Never use the real library.

## 5. Decisions for the maintainer

1. **Models**: bundle YuNet + SFace (MIT and Apache-2.0, 40 MB) and offer no gated InsightFace
   download. *Recommended.* Reconsider ArcFace only if calibration on your library falls short
   of about 95 % TAR at 0.1 % FAR; if so, use a user-initiated upstream download with
   explicit licence acceptance, never a mirror.
2. **Runtime**: `ort` linked against Debian's `libonnxruntime` (api-23), CPU EP only.
   *Recommended*; `ort-tract` stays as the pure-Rust fallback behind the same API.
3. **No GPU or NPU acceleration in v1.** *Recommended*: the job is decode-bound, finishes in
   about 12 min on CPU, and keeps the GPU free for the 90 fps UI.
4. **A separate idle-priority indexer process** (4 threads on Juniperus, paused on battery).
   *Recommended* over an in-process thread pool, for crash isolation and to keep cold start
   free of ONNX Runtime.
5. **Mirror person names into files (XMP MWG face regions)?** AGENTS.md says metadata is
   mirrored into files, and this decision makes an exception to that rule. *Recommended: no*.
   Keep People database-only, because names on shared files leak a social graph. An opt-in
   exporter can come later.
6. **Placement**: People is **off by default** and lands as M5b after M3; the 2 Shotwell face
   rows are imported as user faces. *Recommended.*

## Sources

1. OpenCV Zoo, YuNet: <https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet>
2. libfacedetection.train (YuNet training): <https://github.com/ShiqiYu/libfacedetection.train>
3. SCRFD paper and model table: <https://arxiv.org/abs/2105.04714>, <https://github.com/deepinsight/insightface/tree/master/detection/scrfd>
4. InsightFace model zoo and licence: <https://github.com/deepinsight/insightface/tree/master/model_zoo>
5. Pytorch_Retinaface: <https://github.com/biubug6/Pytorch_Retinaface>
6. WIDER FACE licence: <https://huggingface.co/datasets/CUHK-CSE/wider_face>
7. YOLO5Face: <https://github.com/deepcam-cn/yolov5-face>
8. MediaPipe Face Detector: <https://ai.google.dev/edge/mediapipe/solutions/vision/face_detector>, <https://huggingface.co/litert-community/MediaPipe-FaceDetector-BlazeFace-Full-Range>
9. PhotoPrism face pipeline README: <https://github.com/photoprism/photoprism/blob/develop/internal/ai/face/README.md>
10. OpenCV Zoo, SFace (accuracy, Apache-2.0, thresholds in `sface.py`): <https://github.com/opencv/opencv_zoo/tree/main/models/face_recognition_sface>
11. SFace provenance questions: <https://github.com/opencv/opencv_zoo/issues/313>, `/318`, `/323`
12. AuraFace: <https://huggingface.co/fal/AuraFace-v1>, <https://huggingface.co/blog/isidentical/auraface>
13. AuraFace pack contains InsightFace's SCRFD: <https://github.com/Nynxz/ZenTrainer/pull/5>
14. AdaFace: <https://github.com/mk-minchul/AdaFace>
15. EdgeFace: <https://arxiv.org/abs/2307.01838>, <https://huggingface.co/Idiap/EdgeFace-XXS>
16. dlib models: <https://github.com/davisking/dlib-models>, <http://blog.dlib.net/2017/02/high-quality-face-recognition-with-deep.html>
17. Immich buffalo_l mirror: <https://huggingface.co/immich-app/buffalo_l>
18. digiKam 8.6 face engine: <https://alternativeto.net/news/2025/3/digikam-8-6-update-brings-enhanced-face-recognition-auto-tagging-and-more/>, <https://discuss.pixls.us/t/questions-about-digikam-face-detection-recognition/46993>
19. digiKam model hosting: <https://files.kde.org/digikam/facesengine/yunet/>, <https://bugs.kde.org/show_bug.cgi?id=498024>
20. Debian AI-model GR withdrawn: <https://lwn.net/Articles/1020968/>, <https://lists.debian.org/debian-devel-announce/2025/05/msg00000.html>
21. Immich facial recognition: <https://docs.immich.app/features/facial-recognition/>
22. Immich clustering PR and discussion: <https://github.com/immich-app/immich/pull/5598>, <https://github.com/immich-app/immich/discussions/8347>
23. immich-face-fix (third-party): <https://github.com/rigibe/immich-face-fix>
24. digiKam ignored faces (Michael Miller): <https://mail.kde.org/pipermail/digikam-users/2025-January/036906.html>
25. Ente ML: <https://ente.com/ml/>, <https://ente.com/help/photos/features/search-and-discovery/face-recognition>
26. Apple, Recognizing People in Photos: <https://machinelearning.apple.com/research/recognizing-people-photos>
27. Google Photos face groups: <https://support.google.com/photos/answer/6128838>
28. Shotwell faces: <https://shotwell-project.org/doc/html/face-tagging.html>, <https://narenma.net/2018/08/18/shotwell-facedetect/>
29. Fotema people overhaul PR: <https://github.com/blissd/fotema/pull/682>
30. ONNX Runtime ROCm EP removal: <https://onnxruntime.ai/docs/execution-providers/ROCm-ExecutionProvider.html>
31. `ort` execution providers and features: <https://ort.pyke.io/perf/execution-providers>, <https://github.com/pykeio/ort/blob/main/Cargo.toml>
32. Ryzen AI NPU on Linux: <https://github.com/PjSalty/linux-ryzen-ai-npu>, <https://github.com/craigchandler/ryzen-ai-arch>
