# Smaller models in the package: measurements (issue #80)

Status: measured and decided, 2026-12-09. Both embedders ship with their weights stored as 16-bit
floats (§5); `docs/models.md` has the files. Below, "fp32", "the source" and "the shipped file"
are the files shipped until then, as their publishers give them.

Evidence labels: **measured** (run here, on public files) and **inference** (reasoned, not
verified). Experiments ran on Juniperus (Ryzen AI Max+ PRO 395), on AC, `balanced` profile, under
`nice -n 19`, with at most 12 threads. Timings of §4 were taken with the machine otherwise idle
(load average under 3); the long quality runs were not timed for comparison.

## 0. Summary

- **Measured:** one candidate holds for DINOv2: the same graph with its weights **stored as 16-bit
  floats and widened to fp32 when the model loads**. 44.5 MB instead of 88.5 MB. ONNX Runtime runs
  the fp32 graph, at the same speed, with the same memory within 5 %.
- **Measured:** it is not bit-identical. 6 of 7,909 offers change side at 0.7 (0.08 %), and a
  score moves by 0.0007 at most. The 8-bit storage of vectors (schema v5) moves three times more.
- **Measured:** every other candidate is ruled out: 8-bit weights change 2.5 % of the offers and
  run slower; integer arithmetic and 4-bit weights change 12 to 28 %. Three of the six smaller
  files the model's publisher offers do not load in Debian's ONNX Runtime 1.23.
- **Measured:** the same candidate holds for SFace (§6): 19.4 MB instead of 38.7 MB, about one
  pair of faces in a thousand changes side at a threshold, and the people model placed 1 face of
  16,697 otherwise. It runs 15 % faster and uses up to 60 MB more memory.
- **Not measured:** arm64 (that the 16-bit files decide the same there; the release workflow now
  checks that they load), and the noise floor between amd64 and arm64 that the issue sets as the
  bar.

## 1. Method

Tools: `tools/model-tools/` (`setup.sh` installs onnx 1.23.2 and onnxruntime 1.23.2, the version of
Debian's `libonnxruntime1.23`, into `target/model-tools`).

- `shrink_weights.py MODEL.onnx DIR` writes the candidates of §2. The files are reproducible: two
  runs give the same bytes.
- `crates/faces/examples/compare_embedders.rs` compares two files of the face embedder (§6).
- `compare.py --worker BIN --images DIR --work DIR REFERENCE CANDIDATE...` has every model describe
  every image through `glister-themes-worker`, so with Glister's decoding and preprocessing and the
  system's ONNX Runtime (1.23.2+dfsg-6.1), then compares each candidate with the reference.

Images: [Caltech-101](https://data.caltech.edu/records/mzrjq-6wc02) (`caltech-101.zip`, SHA-256
`331234750fc7f77520e50d9565e8b6907b03565e30320da1401130db08c61f91`): 9,144 images, 101 labels and
one folder of unlabelled images. A simulated tag is three images of a label, five draws for each
label: 505 tags. The other images are the tag's candidates, 4,616,205 pairs in all, scored as
Glister scores them: the mean of the three similarities, offered from 0.7, the 200 most alike
first. With fp32, 7,909 pairs are offered.

Candidates that did not hold on the full set were run on a subset (the first 15 images of each
folder: 1,530 images, 771,135 pairs, 1,212 offered by fp32).

## 2. Candidates

Made here from the source file (`dinov2_small.onnx`, 88,532,934 B):

| Name | What changes | Size |
|---|---|---|
| `f16` | every weight tensor of 1,024 values or more stored as 16-bit floats, with a `Cast` to fp32 | 44,531,650 B |
| `w8` | the 72 `MatMul` weights as 8-bit integers, one scale for each output column (`DequantizeLinear`) | 25.1 MB |
| `w8-f16` | `w8`, the other large weights as 16-bit floats | 23.5 MB |
| `dynamic8` | ONNX Runtime's dynamic quantisation of the `MatMul` nodes (integer arithmetic) | 24.9 MB |

`f16.onnx` has SHA-256 `4674886ab6e37eb6581bde639f999ad821f4178106820bc69da8d098d1fe79fd`.

Published by [onnx-community/dinov2-small](https://huggingface.co/onnx-community/dinov2-small) at
the revision Glister pins (`8b1f705a`):

| File | What it is | Size | In Debian's ONNX Runtime 1.23 |
|---|---|---|---|
| `model_fp16.onnx` | the graph computed in 16-bit floats | 44.4 MB | does not load (graph optimiser error) |
| `model_int8.onnx` | dynamic quantisation, signed | 24.4 MB | does not load (no `ConvInteger` for these types) |
| `model_uint8.onnx` (same file as `model_quantized.onnx`) | dynamic quantisation, unsigned | 24.4 MB | runs |
| `model_q4.onnx` | 4-bit `MatMulNBits` | 16.9 MB | runs |
| `model_q4f16.onnx` | 4-bit, the rest in 16-bit floats | 13.9 MB | does not load (same error as fp16) |
| `model_bnb4.onnx` | 4-bit `MatMulBnb4` | 15.6 MB | runs |

**Measured**, on the graph ONNX Runtime keeps after its optimisations: the `Cast` of `f16` is
folded when the model loads, so the running graph is the fp32 one. The `DequantizeLinear` of `w8`
is **not** folded: 72 nodes stay and widen 21 million weights again for every image.

## 3. Quality

Full set, against fp32. "As stored" applies the 8 bits a value the library keeps (schema v5) to
both sides, which is what Glister compares.

| | Same image, cosine to fp32: minimum, 0.1 %, median | Offers that change side (as computed, as stored) | Largest score shift | Tags with the same suggestions in the same order |
|---|---|---|---|---|
| fp32, a second run | 1, 1, 1 | 0, 0 | 0 | 505 of 505 |
| `f16` | 0.9999972, 0.9999979, 0.9999994 | 6, 15 | 0.0007 | 465 |
| `w8` | 0.99695, 0.99755, 0.99927 | 194, 196 | 0.030 | 334 |
| *fp32 as computed against fp32 as stored* | | 17 | 0.0024 | 408 |

The last row is a yardstick, not a candidate: what the 8-bit storage of vectors, already adopted,
moves on its own.

Subset, against fp32 (1,212 offers):

| | Cosine to fp32: minimum, median | Offers that change side | Largest score shift |
|---|---|---|---|
| `f16` | 0.9999978, 0.9999994 | 1 | 0.0008 |
| `w8` | 0.9972, 0.9993 | 29 | 0.024 |
| `w8-f16` | 0.9972, 0.9993 | 29 | 0.024 |
| `dynamic8` | 0.645, 0.984 | 162 | 0.25 |
| `model_uint8.onnx` | 0.746, 0.990 | 144 | 0.20 |
| `model_q4.onnx` | 0.686, 0.937 | 293 | 0.23 |
| `model_bnb4.onnx` | 0.670, 0.930 | 341 | 0.23 |

The floor on one machine is zero: two runs of the fp32 model give the same bits, because each
worker thread runs its model on one thread. So no candidate is "within the floor" in the strict
sense of the issue on this machine. The floor the issue names, fp32 on amd64 against fp32 on
arm64, is not measured.

## 4. Speed and memory

One worker thread, 204 images, fp32 and `f16` alternating three times, thumbnails already cached:

| | ms an image (three runs) | Peak memory |
|---|---|---|
| fp32 | 72.2, 71.8, 74.7 | 181 MB |
| `f16` | 77.1, 72.0, 72.0 | 190 MB |

With 8 threads the worker peaked at 1,053 MB with fp32 and 991 MB with `f16`. A session is ready
in 210 to 225 ms with either (Python, three runs). `w8` took 81 ms an image where fp32 took 71
(one thread, random input), and half the memory.

Aside, **measured** in Python with random input: describing does not scale with threads on this
laptop. One image takes 73 ms on one thread; with 8 threads, each with its own copy of the model
as the worker has, 24 ms an image (3.0 times faster, not 8). The same 8 threads sharing one copy
of the model: 19 ms, and an eighth of the memory.

## 5. Decisions (maintainer, 2026-12-09)

1. **The bar.** The issue asked for no change beyond the noise floor, which no candidate meets on
   one machine. `f16` changes 0.08 % of the offers, all at the threshold, less than the storage of
   vectors does: accepted, for both models.
2. **Where the files come from.** They are made here, not downloaded from their publishers. They
   are published once as the assets of the release `models-1` of the project and pinned by their
   hashes like the other files, so the build needs no Python.
3. **Identity.** Another file is another identity, as `docs/models.md` says: `dinov2-small-f16`
   and `sface-2021dec-f16`. An existing library describes its photos and videos again and scans
   its photos for faces again, in the background. What the user said (names, boxes, "not a face",
   rejections) is not touched. Keeping the identities was measured harmless (the stored vectors
   of the two DINOv2 files differ in 3.6 % of their bytes, by one unit) but would have left
   vectors of two files in one library.

Left open: arm64. The release workflow loads both models on arm64 after installing the package;
running the comparisons there is not done.

## 6. SFace

Candidate: `shrink_weights.py` on `face_recognition_sface_2021dec.onnx` (38,696,353 B) gives
`f16.onnx`, 19,446,897 B, SHA-256
`88f6a59e8eadfe4694091be9c72bf6d5fd1a2d29c1a9c0b96916316b4cd4db25`. The model has no `MatMul`, so
the 8-bit candidates of §2 do not apply; OpenCV Zoo's int8 file was three times slower
(`docs/research/faces.md`).

**Measured**, on the graph ONNX Runtime keeps: the source lists its weights among the graph's
inputs, so ONNX Runtime does not treat them as constants. In `f16` they are constants, and the
optimiser goes further (three `BatchNormalization` fused, convolutions in its blocked layout).
The running graph is therefore not the source's: faster, with more memory.

Tool: `cargo run --release -p glister-faces --example compare_embedders -- REFERENCE.onnx
CANDIDATE.onnx THREADS < list`, each line `label<TAB>path`. Each photo is decoded once and analysed
with each embedder: Glister's detection, alignment and embedding, the system's ONNX Runtime. It then counts the pairs of faces that change side at each threshold of
`Thresholds::SFACE`, and runs the people model (`FaceSet::recompute`) on both: each label with two
photos or more is a person named from the best face of up to three of its photos.

[LFW](http://vis-www.cs.umass.edu/lfw/) (`lfw.tgz`, SHA-256
`055f7d9c632d7370e6fb4afc7468d40f970c34a80d4c6f50ffec63f5a8d536c0`): 13,233 photos of 5,749
people, 16,697 faces found, 139,386,556 pairs, 3,191 faces named. The source file compared with
itself differs in nothing.

| `f16` against the source, on LFW | |
|---|---|
| Same face, cosine: minimum, 0.1 %, median | 0.9999607, 0.9999933, 0.9999994 |
| Largest shift of a pair's similarity | 0.0051 |
| `link` 0.74: 65,077 pairs | 38 by the source only, 32 by `f16` only |
| `auto` 0.55: 236,735 pairs | 19 and 17 |
| `suggest` 0.36: 399,036 pairs | 201 and 272 |
| Faces with a person: 8,393 | 1 face placed otherwise |
| Faces in an unnamed cluster: 169 | none clustered otherwise |
| "Is this X?" suggestions: 6 | none differs |

At `suggest` the changes lean one way (272 against 201). The pairs share faces, so they are not
independent, and a paired test on them would overstate it; the net effect is 71 pairs in 399,036.

The synthetic portraits (`docs/showcase-sources.md`, the two sheets cut into 24 cells, 8 people):
no pair changes side at any threshold; named or not, every face is placed and clustered the same.

A sample of hand-named photos of the maintainer's own library (aggregates only, nothing kept):
under 0.1 % of the pairs change side at each threshold, no face is placed or clustered otherwise,
and no suggestion differs.

Speed and memory, `glister-faces-worker` on 300 to 400 LFW photos, alternating:

| | Source | `f16` |
|---|---|---|
| A photo, one thread | 21.6 to 23.8 ms | 19.2 to 19.4 ms |
| Ready after | 61 to 74 ms | 138 to 142 ms |
| Peak memory, one thread | 110 MB | 176 MB |
| Peak memory, eight threads | 558 MB | 579 MB |
