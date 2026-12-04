// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Locating a Motion Photo's video in its file, from synthetic JPEGs with
//! a real video, made with GStreamer, appended, and their XMP in each form
//! cameras write it.

use gstreamer as gst;
use gstreamer::prelude::*;

use super::*;

/// A second of 64 × 48 test pattern in an ISO BMFF file (an `ftyp` box
/// first, as in an MP4), as GStreamer's `qtmux` writes it from
/// `jpegenc`'s frames: both are in every GStreamer install, unlike an
/// H.264 encoder.
fn mp4(dir: &tempfile::TempDir) -> Vec<u8> {
    gst::init().expect("GStreamer");
    let path = dir.path().join("clip.mp4");
    let pipeline = gst::parse::launch(&format!(
        "videotestsrc num-buffers=10 ! video/x-raw,width=64,height=48,framerate=10/1 ! \
         jpegenc ! qtmux ! filesink location=\"{}\"",
        path.display()
    ))
    .expect("an encoding pipeline");
    pipeline.set_state(gst::State::Playing).expect("encode");
    let message = pipeline
        .bus()
        .expect("a bus")
        .timed_pop_filtered(
            gst::ClockTime::from_seconds(30),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        )
        .expect("encoded in time");
    assert!(
        matches!(message.view(), gst::MessageView::Eos(_)),
        "{message:?}"
    );
    pipeline.set_state(gst::State::Null).expect("stop");
    std::fs::read(&path).expect("the clip")
}

/// An XMP packet whose description has `attributes` and holds `body`,
/// with the Google prefixes `camera`, `container` and `item`.
fn packet(prefixes: [&str; 3], attributes: &str, body: &str) -> String {
    let [camera, container, item] = prefixes;
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description rdf:about="" xmlns:{camera}="{NS_GCAMERA}" xmlns:{container}="{NS_CONTAINER}" xmlns:{item}="{NS_ITEM}" {attributes}>{body}</rdf:Description>
        </rdf:RDF></x:xmpmeta>"#,
        NS_GCAMERA = xmp::NS_GCAMERA,
        NS_CONTAINER = xmp::NS_CONTAINER,
        NS_ITEM = xmp::NS_ITEM,
    )
}

/// A GContainer directory in element form, as recent Pixels write it:
/// the primary image, then a video of `length` bytes and `padding`.
fn directory(length: &str, padding: &str) -> String {
    format!(
        r#"<C:Directory><rdf:Seq>
          <rdf:li rdf:parseType="Resource"><C:Item rdf:parseType="Resource">
            <I:Semantic>Primary</I:Semantic><I:Mime>image/jpeg</I:Mime><I:Padding>0</I:Padding>
          </C:Item></rdf:li>
          <rdf:li rdf:parseType="Resource"><C:Item rdf:parseType="Resource">
            <I:Semantic>MotionPhoto</I:Semantic><I:Mime>video/mp4</I:Mime>
            <I:Length>{length}</I:Length><I:Padding>{padding}</I:Padding>
          </C:Item></rdf:li>
        </rdf:Seq></C:Directory>"#
    )
}

/// A plain JPEG with `xmp` as its XMP packet, then `trailer`.
fn jpeg_with(xmp: &str, trailer: &[&[u8]]) -> Vec<u8> {
    let still = synthetic::jpeg(&pixels(), 64, 48, &bare_metadata(ImageFormat::Jpeg), None)
        .expect("encode");
    let payload = [b"http://ns.adobe.com/xap/1.0/\0".as_slice(), xmp.as_bytes()].concat();
    let mut segment = vec![0xFF, 0xE1];
    segment.extend_from_slice(
        &u16::try_from(payload.len() + 2)
            .expect("a short packet")
            .to_be_bytes(),
    );
    segment.extend_from_slice(&payload);
    let mut bytes = without_xmp(&still, &segment);
    for part in trailer {
        bytes.extend_from_slice(part);
    }
    bytes
}

/// What [`read_motion_video`] finds in `bytes`, written to a file, and
/// the bytes it points at. The file is only read.
fn located(dir: &tempfile::TempDir, bytes: &[u8]) -> Option<(FileRange, Vec<u8>)> {
    let path = write_fixture(dir, "motion.jpg", bytes);
    let range = read_motion_video(&path).expect("readable");
    assert_eq!(std::fs::read(&path).expect("read back"), bytes, "untouched");
    range.map(|range| {
        let start = usize::try_from(range.offset).expect("small");
        let end = start + usize::try_from(range.length).expect("small");
        (range, bytes[start..end].to_vec())
    })
}

#[test]
fn a_motion_photo_v1_locates_its_video_with_or_without_a_gain_map() {
    let dir = tempfile::tempdir().expect("temp dir");
    let video = mp4(&dir);
    for ultra_hdr in [false, true] {
        let mut metadata = bare_metadata(ImageFormat::Jpeg);
        metadata.capture_modes.motion_photo = true;
        metadata.capture_modes.ultra_hdr = ultra_hdr;
        // Attribute form, as `synthetic` and older Pixels write it.
        let bytes = synthetic::jpeg(&pixels(), 64, 48, &metadata, Some(&video)).expect("encode");
        let (range, found) = located(&dir, &bytes).expect("a video");
        assert_eq!(found, video);
        assert_eq!(range.offset + range.length, bytes.len() as u64);
    }
}

#[test]
fn element_form_other_prefixes_and_padding_locate_the_video() {
    let dir = tempfile::tempdir().expect("temp dir");
    let video = mp4(&dir);
    let xmp = packet(
        ["Camera", "C", "I"],
        "",
        &format!(
            "<Camera:MotionPhoto>1</Camera:MotionPhoto>\
             <Camera:MotionPhotoVersion>1</Camera:MotionPhotoVersion>{}",
            directory(&video.len().to_string(), "8")
        ),
    );
    let bytes = jpeg_with(&xmp, &[&video, &[0; 8]]);
    let (range, found) = located(&dir, &bytes).expect("a video");
    assert_eq!(found, video);
    assert_eq!(range.offset + range.length + 8, bytes.len() as u64);
}

#[test]
fn a_legacy_micro_video_is_the_last_bytes_of_the_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let video = mp4(&dir);
    let xmp = packet(
        ["GCamera", "Container", "Item"],
        &format!(
            r#"GCamera:MicroVideo="1" GCamera:MicroVideoVersion="1" GCamera:MicroVideoOffset="{}" GCamera:MicroVideoPresentationTimestampUs="500000""#,
            video.len()
        ),
        "",
    );
    let bytes = jpeg_with(&xmp, &[&video]);
    let (_, found) = located(&dir, &bytes).expect("a video");
    assert_eq!(found, video);
}

#[test]
fn malformed_or_truncated_motion_photos_have_no_video() {
    let dir = tempfile::tempdir().expect("temp dir");
    let video = mp4(&dir);
    let length = video.len().to_string();
    let declared = "<Camera:MotionPhoto>1</Camera:MotionPhoto>";
    let v1 = |motion: &str, length: &str| {
        packet(
            ["Camera", "C", "I"],
            "",
            &format!("{motion}{}", directory(length, "0")),
        )
    };
    let micro = |offset: &str| {
        packet(
            ["GCamera", "Container", "Item"],
            &format!(r#"GCamera:MicroVideo="1" GCamera:MicroVideoOffset="{offset}""#),
            "",
        )
    };
    let longer = (video.len() + 100).to_string();
    let shorter = (video.len() - 100).to_string();
    let cut = &video[..video.len() - 100];
    let cases: [(&str, String, &[u8]); 10] = [
        ("not declared", v1("", &length), &video),
        (
            "declared off",
            v1("<Camera:MotionPhoto>0</Camera:MotionPhoto>", &length),
            &video,
        ),
        ("no length", v1(declared, ""), &video),
        ("not a number", v1(declared, "many"), &video),
        ("longer than the video", v1(declared, &longer), &video),
        ("shorter than the video", v1(declared, &shorter), &video),
        ("video truncated", v1(declared, &length), cut),
        ("video dropped", v1(declared, &length), b""),
        ("offset past the file", micro("99999999"), &video),
        ("offset zero", micro("0"), &video),
    ];
    for (case, xmp, trailer) in cases {
        let bytes = jpeg_with(&xmp, &[trailer]);
        assert_eq!(located(&dir, &bytes), None, "{case}");
        // The badge agrees.
        let path = write_fixture(&dir, "motion.jpg", &bytes);
        let modes = read_photo_metadata(&path).expect("read").capture_modes;
        assert!(!modes.motion_photo, "{case}");
    }
}

#[test]
fn other_files_have_no_motion_video() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut metadata = bare_metadata(ImageFormat::Png);
    metadata.title = Some("XMP, but no video".into());
    let png = synthetic::png(&pixels(), 64, 48, &metadata).expect("encode");
    let plain = synthetic::jpeg(&pixels(), 64, 48, &bare_metadata(ImageFormat::Jpeg), None)
        .expect("encode");
    for (name, bytes) in [
        ("a.png", png.as_slice()),
        ("a.jpg", plain.as_slice()),
        ("a.mp4", FAKE_MP4),
        ("empty.jpg", b"".as_slice()),
    ] {
        let path = write_fixture(&dir, name, bytes);
        assert_eq!(read_motion_video(&path).expect(name), None, "{name}");
    }
    assert!(matches!(
        read_motion_video(&dir.path().join("absent.jpg")),
        Err(MetadataError::Io(_))
    ));
}
