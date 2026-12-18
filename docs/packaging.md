# Packaging

## Debian package

`tools/build-deb` builds `target/debian/glister_<version>_<arch>.deb` with
[cargo-deb](https://github.com/kornelski/cargo-deb) (`cargo install cargo-deb`), from the
`[package.metadata.deb]` table of `crates/app/Cargo.toml`. Install it with
`apt install ./target/debian/glister_*.deb`, which also installs what it depends on.

The build downloads nothing. The face and theme models, the place index and the map are not
committed, so fetch them once beforehand: `cargo xtask fetch-models`, `cargo xtask fetch-places`
and `cargo xtask fetch-map`.

One package holds everything:

| Installed | What |
|---|---|
| `/usr/bin/glister`, `/usr/bin/glister-faces-worker`, `/usr/bin/glister-themes-worker` | The application, its face worker and its tag-suggestion worker |
| `/usr/share/glister/models/` | The two face models and the theme model (`docs/models.md`), about 64 MB |
| `/usr/share/glister/places.bin` | The place index (`docs/places.md`) |
| `/usr/share/glister/map.bin` | The map of "Set place…", about 10 MB (`docs/places.md`) |
| `/usr/share/doc/glister/NOTICE` | Glister's licence and where its source is; the credits and notices Shotwell's ported code, GeoNames, Natural Earth and the models require |
| `/usr/share/doc/glister/CRATE-NOTICES` | The licences and notices of the Rust crates built into the executables, written by `cargo xtask crate-notices` at each build |
| `/usr/share/doc/glister/RUST-LIBRARY-NOTICES.html` | The Rust standard library's, copied from the toolchain (`COPYRIGHT-library.html`) |

A build from a Git checkout adds the commit's date and hash to the version
(`0.1.0~alpha.1+202612051030.abc1234`), so each build installs over the previous one and
`apt policy glister` says which commit is installed. A build of a commit tagged
`v<version>`, the workspace's version, is that release and keeps the plain version.

Dependencies `cargo-deb` cannot find by itself are listed by hand in `depends`:
`libonnxruntime1.23` (loaded with `dlopen`), `glycin-loaders` and the GStreamer plugins.
When Debian moves to another ONNX runtime, change both this and the `ort` feature
(`docs/models.md`).

The package is for personal installs. It does not follow Debian policy for an archive
upload (no `debian/` directory, vendored crates, models built elsewhere).

## Releases

The [release workflow](../.github/workflows/release.yml) builds the package for amd64 and
arm64 in Debian testing, on GitHub's runner of each architecture. Debian stable (trixie) cannot
build it: it has neither ONNX runtime 1.23 nor glycin 2. The workflow then installs each package
in Debian testing and Ubuntu 26.04, and attaches both to the tag's GitHub release as
`glister_amd64.deb` and `glister_arm64.deb`. These names leave out the version so that
`https://github.com/open-glister/glister/releases/latest/download/<name>` always fetches the
newest: the website's download buttons and the README link them, so keep the names. Every
release, an alpha or a beta too, is published as the latest (not a pre-release), so that the
repository's Releases card offers it: GitHub never shows a pre-release there. The workflow then
deletes every other release: GitHub lists one version, the latest. Each earlier one stays a tag,
with its source.

A version commit is a release. Run the full gate on it, then tag it with the workspace's version
and push the tag with it:

```sh
git tag v0.1.0-beta.2
git push origin v0.1.0-beta.2
```

The workflow refuses a tag that is not the workspace's version. Only a tag push publishes:
dispatched by hand, it builds and checks the packages and keeps them as the run's artifacts. A
tag's run that failed on a transient error is retried with "Re-run failed jobs".

## Flatpak

Not done yet.
