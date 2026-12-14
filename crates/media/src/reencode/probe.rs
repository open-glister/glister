// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What `ffprobe` says of a file: its container, streams and tags, and the
//! packets of one stream. Both the original and the re-encoded file are
//! read the same way, so the gates compare like with like.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use super::{Kept, Run, failed};

/// One stream of a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Stream {
    pub index: u32,
    /// `video`, `audio`, `data`, `subtitle`…
    pub kind: String,
    /// ffmpeg's name of its codec, empty when it has none.
    pub codec: String,
    /// The four letters of its sample entry (`avc1`, `mebx`).
    pub tag: String,
    pub width: u32,
    pub height: u32,
    pub pixel_format: String,
    pub field_order: String,
    pub transfer: String,
    /// Frames a second, as a fraction; `None` when unknown.
    pub frame_rate: Option<(u64, u64)>,
    /// The unit of its timestamps, in seconds, as a fraction.
    pub time_base: (u64, u64),
    /// A cover picture, not a video track.
    pub attached_picture: bool,
    /// The display matrix's rotation and flip part (`a b c d`, 16.16
    /// fixed point), if it has one.
    pub rotation: Option<[i64; 4]>,
}

impl Stream {
    /// A timestamp of this stream, in seconds.
    pub fn seconds(&self, timestamp: i64) -> f64 {
        let (numerator, denominator) = self.time_base;
        timestamp as f64 * numerator as f64 / denominator.max(1) as f64
    }

    /// How long one frame lasts, in seconds, if the rate is known.
    pub fn frame_duration(&self) -> Option<f64> {
        self.frame_rate
            .filter(|(frames, seconds)| *frames > 0 && *seconds > 0)
            .map(|(frames, seconds)| seconds as f64 / frames as f64)
    }
}

/// A file as `ffprobe` reads it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Probe {
    /// ffmpeg's names of its container, comma-separated.
    pub format: String,
    pub duration: Option<f64>,
    /// When it starts playing, in seconds, if it says.
    pub start: Option<f64>,
    /// The container's tags, their keys as `ffprobe`'s flat output writes
    /// them (`com_apple_quicktime_make`).
    pub tags: BTreeMap<String, String>,
    pub streams: Vec<Stream>,
    /// The indexes of the streams [`Probe::rewritten`] took out of
    /// `streams`.
    pub left_out: Vec<u32>,
}

/// The sample entry of Apple's timed metadata tracks: what an iPhone
/// notes along a video (the faces it saw, how sure it was of where it
/// was), in a table of keys ffmpeg does not write again, so a track it
/// copies comes out unreadable.
const TIMED_METADATA: &str = "mebx";

impl Probe {
    /// The file as ffmpeg writes it again: without Apple's timed metadata
    /// tracks, which nothing Glister shows reads. The movie's own
    /// metadata (dates, place, make and model) is not in them.
    pub fn rewritten(mut self) -> Self {
        let (left_out, streams) = self
            .streams
            .into_iter()
            .partition(|stream| stream.tag == TIMED_METADATA);
        self.streams = streams;
        self.left_out = left_out
            .iter()
            .map(|stream: &Stream| stream.index)
            .collect();
        self
    }

    /// Tells ffmpeg to write every stream of its first input but those
    /// left out.
    pub fn map_streams(&self, command: &mut Command) {
        command.args(["-map", "0"]);
        for index in &self.left_out {
            command.arg("-map").arg(format!("-0:{index}"));
        }
    }

    /// Whether it is an ISO base media file: MP4, QuickTime, 3GP.
    pub fn is_iso_media(&self) -> bool {
        self.format.split(',').any(|name| name == "mp4")
    }
}

/// A fraction: numerator and denominator.
type Fraction = (u64, u64);
/// Each stream's average and nominal frame rates, by its index.
type Rates = BTreeMap<u32, (Option<Fraction>, Option<Fraction>)>;

/// Reads `path`'s container, streams and tags.
pub(crate) fn probe(path: &Path, run: &Run) -> Result<Probe, Kept> {
    let mut command = Command::new("ffprobe");
    command
        .args(["-v", "error", "-show_entries"])
        .arg(
            "format=format_name,start_time,duration:format_tags:stream=index,codec_type,codec_name,codec_tag_string,width,\
             height,pix_fmt,field_order,color_transfer,avg_frame_rate,r_frame_rate,time_base:\
             stream_disposition=attached_pic:stream_side_data",
        )
        .args(["-of", "flat"])
        .args(super::LOCAL_FILES)
        .arg(path);
    let mut probe = Probe::default();
    let mut rates = Rates::new();
    run.lines(command, "ffprobe", &mut |line| {
        if let Some((key, value)) = line.split_once('=') {
            read_entry(&mut probe, &mut rates, key, &unquote(value));
        }
    })?;
    for stream in &mut probe.streams {
        let (average, nominal) = rates.get(&stream.index).copied().unwrap_or_default();
        stream.frame_rate = average.or(nominal);
    }
    if probe.streams.is_empty() {
        return Err(failed("ffprobe found no stream in", path.display()));
    }
    Ok(probe)
}

/// One `key=value` line of the flat output.
fn read_entry(probe: &mut Probe, rates: &mut Rates, key: &str, value: &str) {
    if let Some(tag) = key.strip_prefix("format.tags.") {
        probe.tags.insert(tag.to_owned(), value.to_owned());
        return;
    }
    match key {
        "format.format_name" => probe.format = value.to_owned(),
        "format.duration" => probe.duration = value.parse().ok(),
        "format.start_time" => probe.start = value.parse().ok(),
        _ => {}
    }
    let Some(rest) = key.strip_prefix("streams.stream.") else {
        return;
    };
    let Some((index, field)) = rest.split_once('.') else {
        return;
    };
    let Ok(index) = index.parse::<usize>() else {
        return;
    };
    while probe.streams.len() <= index {
        probe.streams.push(Stream::default());
    }
    let stream = &mut probe.streams[index];
    match field {
        "index" => stream.index = value.parse().unwrap_or_default(),
        "codec_type" => stream.kind = value.to_owned(),
        "codec_name" => stream.codec = value.to_owned(),
        "codec_tag_string" => stream.tag = value.to_owned(),
        "width" => stream.width = value.parse().unwrap_or_default(),
        "height" => stream.height = value.parse().unwrap_or_default(),
        "pix_fmt" => stream.pixel_format = value.to_owned(),
        "field_order" => stream.field_order = value.to_owned(),
        "color_transfer" => stream.transfer = value.to_owned(),
        "time_base" => stream.time_base = fraction(value).unwrap_or((1, 1)),
        "disposition.attached_pic" => stream.attached_picture = value == "1",
        "avg_frame_rate" => rates.entry(index as u32).or_default().0 = fraction(value),
        "r_frame_rate" => rates.entry(index as u32).or_default().1 = fraction(value),
        _ if field.starts_with("side_data_list.") && field.ends_with(".displaymatrix") => {
            stream.rotation = matrix(value);
        }
        _ => {}
    }
}

/// `"30000/1001"`, if both parts are numbers and the second is not 0.
fn fraction(text: &str) -> Option<(u64, u64)> {
    let (numerator, denominator) = text.split_once('/')?;
    let (numerator, denominator) = (numerator.parse().ok()?, denominator.parse().ok()?);
    (numerator > 0 && denominator > 0).then_some((numerator, denominator))
}

/// The rotation and flip part of a display matrix as `ffprobe` prints it:
/// three rows of an offset and three numbers.
fn matrix(text: &str) -> Option<[i64; 4]> {
    let numbers: Vec<i64> = text
        .lines()
        .filter_map(|row| row.split_once(':'))
        .flat_map(|(_, values)| values.split_whitespace())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    (numbers.len() == 9).then(|| [numbers[0], numbers[1], numbers[3], numbers[4]])
}

/// A value of the flat output, its quotes and escapes undone.
fn unquote(value: &str) -> String {
    let Some(inner) = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
    else {
        return value.to_owned();
    };
    let mut out = String::with_capacity(inner.len());
    let mut characters = inner.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        match characters.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// The packets of one stream: how many, when the first starts and the
/// last ends, and, when asked, a digest of every payload in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Packets {
    pub count: u64,
    /// In the stream's time base.
    pub start: Option<i64>,
    pub end: Option<i64>,
    /// `ffprobe`'s SHA-256 of each payload, in file order.
    pub hashes: Vec<String>,
}

/// Reads the packets of `stream` in `path`, with each payload's SHA-256
/// if `hashed`.
pub(crate) fn packets(path: &Path, stream: u32, hashed: bool, run: &Run) -> Result<Packets, Kept> {
    let mut command = Command::new("ffprobe");
    command
        .args(["-v", "error", "-select_streams"])
        .arg(stream.to_string())
        .arg("-show_entries");
    if hashed {
        command.args([
            "packet=pts,dts,duration,data_hash",
            "-show_data_hash",
            "SHA256",
        ]);
    } else {
        command.arg("packet=pts,dts,duration");
    }
    command
        .args(["-of", "compact=p=0"])
        .args(super::LOCAL_FILES)
        .arg(path);
    let mut packets = Packets::default();
    run.lines(command, "ffprobe", &mut |line| {
        let mut time = None;
        let mut duration = 0;
        for field in line.split('|') {
            match field.split_once('=') {
                // The presentation time, or the decoding time without one.
                Some(("pts", value)) => time = value.parse::<i64>().ok().or(time),
                Some(("dts", value)) if time.is_none() => time = value.parse().ok(),
                Some(("duration", value)) => duration = value.parse().unwrap_or_default(),
                Some(("data_hash", value)) => packets.hashes.push(value.to_owned()),
                _ => {}
            }
        }
        packets.count += 1;
        if let Some(time) = time {
            packets.start = Some(packets.start.map_or(time, |start| start.min(time)));
            let end = time + duration;
            packets.end = Some(packets.end.map_or(end, |last| last.max(end)));
        }
    })?;
    Ok(packets)
}

/// One packet of a stream, as the file stores it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Packet {
    /// When it shows, or is decoded without that, in the stream's time
    /// base.
    pub time: Option<i64>,
    /// When it is decoded.
    pub decoded: Option<i64>,
    /// How long it lasts, in the stream's time base.
    pub duration: Option<i64>,
    /// It starts a keyframe: decoding may start there.
    pub key: bool,
    /// `ffprobe`'s SHA-256 of its payload.
    pub hash: String,
    /// Where its payload starts in the file, and its length in bytes.
    pub position: Option<u64>,
    pub size: u64,
}

/// Every packet of `stream` in `path`, in file order.
pub(crate) fn packet_list(path: &Path, stream: u32, run: &Run) -> Result<Vec<Packet>, Kept> {
    let mut command = Command::new("ffprobe");
    command
        .args(["-v", "error", "-select_streams"])
        .arg(stream.to_string())
        .args([
            "-show_entries",
            "packet=pts,dts,duration,flags,data_hash,pos,size",
        ])
        .args(["-show_data_hash", "SHA256", "-of", "compact=p=0"])
        .args(super::LOCAL_FILES)
        .arg(path);
    let mut list = Vec::new();
    run.lines(command, "ffprobe", &mut |line| {
        let mut packet = Packet::default();
        for field in line.split('|') {
            match field.split_once('=') {
                Some(("pts", value)) => packet.time = value.parse().ok().or(packet.time),
                Some(("dts", value)) => {
                    packet.decoded = value.parse().ok();
                    packet.time = packet.time.or(packet.decoded);
                }
                Some(("duration", value)) => packet.duration = value.parse().ok(),
                Some(("flags", value)) => packet.key = value.starts_with('K'),
                Some(("data_hash", value)) => packet.hash = value.to_owned(),
                Some(("pos", value)) => packet.position = value.parse().ok(),
                Some(("size", value)) => packet.size = value.parse().unwrap_or_default(),
                _ => {}
            }
        }
        list.push(packet);
    })?;
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_values_and_display_matrices_are_read() {
        assert_eq!(unquote("\"a \\\"b\\\"\\\\c\""), "a \"b\"\\c");
        assert_eq!(unquote("42"), "42");
        let printed = "\n00000000:            0      -65536           0\n00000001:        65536           0           0\n00000002:            0           0  1073741824\n";
        assert_eq!(matrix(printed), Some([0, -65536, 65536, 0]));
        assert_eq!(matrix("nonsense"), None);
        assert_eq!(fraction("30000/1001"), Some((30000, 1001)));
        assert_eq!(fraction("0/0"), None);
    }
}
