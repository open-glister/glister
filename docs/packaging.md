# Packaging

## Debian package

`tools/build-deb` builds `target/debian/glister_<version>_amd64.deb` with
[cargo-deb](https://github.com/kornelski/cargo-deb) (`cargo install cargo-deb`), from the
`[package.metadata.deb]` table of `crates/app/Cargo.toml`. Install it with
`apt install ./target/debian/glister_*.deb`, which also installs what it depends on.

The build downloads nothing. The face and theme models and the place index are not committed, so
fetch them once beforehand: `cargo xtask fetch-models` and `cargo xtask fetch-places`.

One package holds everything:

| Installed | What |
|---|---|
| `/usr/bin/glister`, `/usr/bin/glister-faces-worker` | The application and its face worker |
| `/usr/share/glister/models/` | The two face models and the theme model (`docs/models.md`), about 128 MB |
| `/usr/share/glister/places.bin` | The place index (`docs/places.md`) |
| `/usr/share/doc/glister/NOTICE` | The notices GeoNames and the models require |

A build from a Git checkout adds the commit's date and hash to the version
(`0.1.0~alpha.1+202612051030.abc1234`), so each build installs over the previous one and
`apt policy glister` says which commit is installed.

Dependencies `cargo-deb` cannot find by itself are listed by hand in `depends`:
`libonnxruntime1.23` (loaded with `dlopen`), `glycin-loaders` and the GStreamer plugins.
When Debian moves to another ONNX runtime, change both this and the `ort` feature
(`docs/models.md`).

The package is for personal installs. It does not follow Debian policy for an archive
upload (no `debian/` directory, vendored crates, models built elsewhere).

## Flatpak

Not done yet.
