# Face and theme models, and face test photos

People (issue #37, design in `docs/research/faces.md`) uses two ONNX models, and tag
suggestions a third (below).
Neither the models nor the test photos are committed. `cargo xtask fetch-models`
downloads them from the releases of
[open-glister/glister-models](https://github.com/open-glister/glister-models), so that a
build depends on GitHub alone, and checks each SHA-256; the URLs below are their sources. The two embedders are
kept with their weights stored as 16-bit floats, half their size (below, "Smaller
files"):

- models into `models/`;
- test photos into `test-images/faces/`.

Both directories are git-ignored. The application itself never downloads
anything: how the models reach users is a packaging decision (below).

## Models

| Role | File | Size | SHA-256 | Licence |
|---|---|---|---|---|
| Detector, YuNet (dynamic input) | `face_detection_yunet_2026may.onnx` | 229,738 B | `ebafce4e3c118d6554634be5c27ab333b4c047a9a8c3faf1d7cf93101c22f0f0` | MIT, © 2020 Shiqi Yu |
| Embedder, SFace (MobileFaceNet, 16-bit stored weights) | `face_recognition_sface_2021dec_f16.onnx` | 19,446,897 B | `88f6a59e8eadfe4694091be9c72bf6d5fd1a2d29c1a9c0b96916316b4cd4db25` | Apache-2.0 |

Source: [OpenCV Zoo](https://github.com/opencv/opencv_zoo) at commit
`48b10fa505aeb51fbd127fc60a5c660040e823b7`, files served by Git LFS. The detector is the
file there, downloaded from its unchanged copy in release `2` of
`glister-models`; the embedder is made from the file there
(38,696,353 B, SHA-256
`0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79`):

- `https://media.githubusercontent.com/media/opencv/opencv_zoo/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/face_detection_yunet/face_detection_yunet_2026may.onnx`
  ([licence](https://github.com/opencv/opencv_zoo/blob/main/models/face_detection_yunet/LICENSE));
  YuNet was trained in [libfacedetection.train](https://github.com/ShiqiYu/libfacedetection.train).
- `https://media.githubusercontent.com/media/opencv/opencv_zoo/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/face_recognition_sface/face_recognition_sface_2021dec.onnx`
  ([licence](https://github.com/opencv/opencv_zoo/blob/main/models/face_recognition_sface/LICENSE));
  SFace is by Yaoyao Zhong ([paper](https://arxiv.org/abs/2205.12010)), converted to ONNX by
  Chengrui Wang.

Both licences are compatible with GPL-3.0-or-later. Training data is a residual risk:
YuNet was trained on WIDER FACE (non-commercial terms) and SFace's training data is not
disclosed. See `docs/research/faces.md` §1.3.

The int8 variants are not used: they were three times slower on the CPU in the study.

Identities. The code names the pair `yunet-2026may` + `sface-2021dec-f16`
(`glister_faces::Models`). Embeddings and thresholds belong to that pair: a different
file must get a different identity, and its faces are re-embedded, never compared with
the old ones.

## Theme model

Tag suggestions describe each photo with the class token of DINOv2 ViT-S/14
(384 values; short side to 256, bicubic, centre crop 224, ImageNet normalisation;
`glister_faces::theme`). The model looks at the photo's thumbnail in the grid's cache, as
its file shows it (unedited): the reduced copy made once for the grid and for this, rendered
and cached by the pass when the grid has not shown the photo yet.

A video is described by the frames along it, one vector each: one frame for every 5 s of
it, one at least and 24 at most, each the keyframe at the middle of its stretch
(`glister_media::video_frames`). The frames are not kept, only their vectors. A video is
offered for a tag when any of its frames looks like the tag, and counts as one example of
its tag, by its closest frame.

An item is suggested for a tag when the mean similarity of its three closest tagged items
reaches 0.7; the tag needs three tagged items described. A vector is stored as 384 signed
bytes, scaled so that its largest value is 127 or -127 (`item_themes`), and compared as it
is stored.

| Role | File | Size | SHA-256 | Licence |
|---|---|---|---|---|
| Theme embedder, DINOv2 ViT-S/14 (16-bit stored weights) | `dinov2_small_f16.onnx` | 44,531,650 B | `4674886ab6e37eb6581bde639f999ad821f4178106820bc69da8d098d1fe79fd` | Apache-2.0 |

Source: [onnx-community/dinov2-small](https://huggingface.co/onnx-community/dinov2-small)
at revision `8b1f705a3a7f6f062f6bdd21986c1583d3ef105d`, file `onnx/model.onnx`
(88,532,934 B, SHA-256 `f22797eabf810a75e41de68d378541ebea372122b25c4ce3ef25ff618250c20a`),
from which the file above is made. It is an ONNX export of Meta's [facebook/dinov2-small](https://huggingface.co/facebook/dinov2-small)
([DINOv2](https://github.com/facebookresearch/dinov2), Apache-2.0). Its identity in the
database is `dinov2-small-f16`: another file gets another identity, and the photos and
videos are described again.

## Smaller files

The two embedders are not shipped as their sources publish them. Every weight tensor of
1,024 values or more is stored as 16-bit floats and widened to 32-bit floats by a `Cast`
node, which ONNX Runtime runs once when the model loads: the computation stays in fp32,
and the files are half the size (issue #80).

- Made with `tools/model-tools/shrink_weights.py SOURCE.onnx DIR` (its `f16.onnx`), after
  `tools/model-tools/setup.sh`. The same source and the pinned tools give the same bytes.
- Published once as release `1` of
  [open-glister/glister-models](https://github.com/open-glister/glister-models), a repository of
  its own so that Glister's releases list only versions of Glister. `cargo xtask fetch-models`
  downloads them from there.
- What it costs, measured against the sources (`docs/research/smaller-models.md`): about
  one suggestion or face pair in a thousand at a threshold changes side; the people model
  placed 1 face of 16,697 otherwise. The face worker uses up to 60 MB more memory.

## Runtime

`ort` `=2.0.0-rc.15` with `default-features = false` and the features `std`,
`load-dynamic` and `api-23`. Nothing is downloaded or linked at build time: the worker
`dlopen`s Debian's `libonnxruntime.so.1.23` (package `libonnxruntime1.23`, already pulled
in by `gstreamer1.0-plugins-bad` and `libspa-0.2-modules`) on its first job. `api-23`
makes `ort` require API version 23 or newer, so a later library also loads once
`glister_faces::runtime::ONNX_RUNTIME_LIBRARY` names its soname. Only the CPU execution
provider is used.

Debian's library prints `Schema error: Trying to register schema ... already registered`
lines on stderr when it loads. It links the shared `libonnx.so.1`, which apparently
registers the ONNX ML operator schemas a second time. The models do not use those
operators and results are unaffected.

A pure-Rust `tract` backend (`ort-tract`) is not wired in: `ort`'s `alternative-backend`
excludes `load-dynamic`, so it would need a second, exclusive feature set, and it adds a
large dependency tree to the lock file. Revisit if the system library becomes a problem.

## Packaging

The `.deb` ships the three models in the `glister` package under `/usr/share/glister/models/`
and depends on `libonnxruntime1.23` explicitly, since nothing can see a `dlopen`
(`docs/packaging.md`). The build does not fetch them from the network.

## Test photos

Public-domain NASA photographs from Wikimedia Commons (works of the US federal
government, or released by NASA). They are used by the ignored tests
(`cargo test -p glister-faces -p glister-face-scanner -- --include-ignored`, the scanner's
needing the worker built: `cargo build -p glister-faces`) and by the benchmark
(`cargo run --release -p glister-faces --example face_throughput`).

`glister` looks for the models in `/usr/share/glister/models` (where both packaging options
below would put them) unless given `--models DIR`, and for the worker beside its own
executable. `glister --people-scan --models models` scans a development library.

| File | Commons page | SHA-256 | Credit |
|---|---|---|---|
| `apollo11-crew.jpg` | [File:Apollo 11 Crew.jpg](https://commons.wikimedia.org/wiki/File:Apollo_11_Crew.jpg) | `ba9ccc7c8accc044ebe71fbe402255d45f4cb0fec67f2c9afbfb4ed71d671784` | NASA |
| `armstrong-portrait.jpg` | [File:Neil Armstrong pose.jpg](https://commons.wikimedia.org/wiki/File:Neil_Armstrong_pose.jpg) | `2acf38e1ed3f9502daedb95cecdd4f69f1626f62241e4ce42a2ba3979b93dee0` | NASA, S69-31741 |
| `sts135-flight-deck.jpg` | [File:STS-135 crew members on the flight deck.jpg](https://commons.wikimedia.org/wiki/File:STS-135_crew_members_on_the_flight_deck.jpg) | `ee9e1328fd70c5f795bf0400d50ceb2b431a756140e37148f8b8f11719aa3834` | NASA, s135e008715 |
| `sts135-after-zero-g.jpg` | [File:STS-135 crew back from zero-gravity.jpg](https://commons.wikimedia.org/wiki/File:STS-135_crew_back_from_zero-gravity.jpg) | `035a3dae3c76ee3057feab7b1da40081cd42cb0ce2ec2c4a57da5f8b07dba143` | NASA / Bill Ingalls |
| `expedition65-crew.jpg` | [File:Expedition 65 inflight crew portrait (1).jpg](https://commons.wikimedia.org/wiki/File:Expedition_65_inflight_crew_portrait_(1).jpg) | `09ad403329ccd39dc080c9b2c12b6b46e9212538e4122cfb63f8a156825f90b2` | NASA |
| `nasa-2017-class.jpg` | [File:2017 class of NASA astronauts in January 2020.jpg](https://commons.wikimedia.org/wiki/File:2017_class_of_NASA_astronauts_in_January_2020.jpg) | `40352dadcd64c861cef750f8d4983c57f7160076cb6ae8bd158c88ef8e775f24` | NASA / James Blair, jsc2020e000650 |

All six are marked public domain on Commons. The task downloads unchanged copies of the
originals from release `2` of `glister-models`, so a file re-uploaded on Commons changes
nothing here.

Two of them show the same crew (STS-135) and two show the same person (Neil Armstrong),
so recognition can be tested across photos.
