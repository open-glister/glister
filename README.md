<h1>
  <img src=".github/assets/logo.svg" alt="" height="48" align="left" />
  Glister
</h1>

A photo and video library for Linux, built in Rust and GTK4.

[Glister website](https://open-glister.github.io/glister/)

![Glister's Mosaic timeline mid-scroll, with colours from the photos showing through the frosted header](website/assets/timeline.webp)

<p align="center">
  <img src="website/assets/square.webp" alt="Glister's timeline in Square style, with the sidebar listing the library, albums and tags" width="49%" />
  <img src="website/assets/viewer.webp" alt="A photo fills Glister's viewer, with nearby images in the filmstrip" width="49%" />
</p>

> I've used Shotwell ever since I left macOS. It served me alright for years: I never really enjoyed it, but it did the job.
> These days its performance just isn't bearable anymore, and fixing that doesn't seem to be on anyone's list.
> So I'm doing for photos what I did for iTunes with [Sustain](https://github.com/open-sustain/sustain).
> Glister won't try to do everything. It's meant to be my (and maybe your) everyday family photo library, done right.

Picture first: frosted glass chrome, a fast timeline over tens of thousands of
photos, imports from your phone that never freeze the window, and your files
left where they are unless you ask Glister to keep them organised.

Status: early alpha. The timeline, the viewer, People (face recognition, on your
machine only), tags and their suggestions, events, albums, search, duplicates, phone
and Shotwell imports work; camera raw files and a Flatpak do not yet. Debian packages
for amd64 and arm64 are on the [releases page](https://github.com/open-glister/glister/releases).
See [the plan](docs/plan.html).

## Support

Glister is free and stays free. Donations fund the time I put into it:
[donate via PayPal](https://www.paypal.com/donate/?hosted_button_id=P95XQMESC7BK2).

## Formats

Photos: JPEG, PNG, TIFF, BMP, WebP, HEIC, AVIF, JPEG XL and GIF (its first
frame), as far as your system's glycin loaders decode them (Debian's do).
Videos: whatever your GStreamer plugins play, in the viewer through GStreamer's
GTK 4 sink (`gstreamer1.0-gtk4` on Debian), hardware-decoded where a VA-API
decoder is installed (`gstreamer1.0-plugins-bad`). Camera raw files are not
supported yet.

## Stack

* Language: Rust
* UI: GTK4
* Images: glycin
* Video: GStreamer
* Database: SQLite

## License

GPL-3.0-or-later. The code ported from Shotwell (`crates/shotwell_edits`) keeps its
LGPL-2.1-or-later licence (`LICENSES/LGPL-2.1-or-later.txt`). The package's notices for
third-party work are `data/NOTICE` and the crate notices `cargo xtask crate-notices`
writes.
