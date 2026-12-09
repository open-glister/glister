# Smaller models in the package: measurements (issue #80)

Status: research, 2026-12-09. DINOv2 is measured; SFace is not started. Nothing here is adopted:
the one candidate that holds is a decision for the maintainer (§5).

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
- **Not measured:** arm64 (does the 16-bit file load and decide the same there), and the noise
  floor between amd64 and arm64 that the issue sets as the bar. SFace.

## 1. Method

Tools: `tools/model-tools/` (`setup.sh` installs onnx 1.23.2 and onnxruntime 1.23.2, the version of
Debian's `libonnxruntime1.23`, into `target/model-tools`).

- `shrink_weights.py MODEL.onnx DIR` writes the candidates of §2. The files are reproducible: two
  runs give the same bytes.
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

Made here from the shipped file (`dinov2_small.onnx`, 88,532,934 B):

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

## 5. What is left to decide

Adopting `f16` for DINOv2 takes 44 MB off the package. Before it can be adopted:

1. **The bar.** The issue asks for no change beyond the noise floor. `f16` changes 0.08 % of the
   offers, all at the threshold, less than the storage of vectors does. Whether that counts as no
   quality loss is the maintainer's call.
2. **arm64.** Load `f16.onnx` with Debian's ONNX Runtime on arm64 and run `compare.py` there.
3. **Where the file comes from.** It is made here, not downloaded. Either `cargo xtask
   fetch-models` converts the pinned download (the build then needs these Python tools, or the
   conversion is rewritten in Rust), or the converted file is published once as a release asset of
   the project and pinned by its hash like the others.
4. **Identity.** Another file is another identity (`docs/models.md`): every photo and video is
   described again in the background. The stored vectors of the two models differ in 3.6 % of
   their bytes, by one unit, so keeping the identity is measured harmless, but it changes that
   rule.

SFace has the same first candidate (37 MB to about 18.5 MB). Its measures (LFW pairs with YuNet
crops, the three thresholds, the clustering of the portrait sheets) are not written yet.
