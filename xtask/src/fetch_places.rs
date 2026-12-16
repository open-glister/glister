// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! `cargo xtask fetch-places`: downloads the pinned GeoNames files into
//! `places/`, checks their SHA-256, and builds the place index
//! `places/places.bin` that `glister-places` loads.
//!
//! GeoNames regenerates its dumps every day, so the pinned files are
//! Internet Archive captures of 2026-11-10 (`countryInfo.txt`: 2026-11-07),
//! kept unchanged in release `2` of `open-glister/glister-models`. Sources,
//! licence and the required attribution: `docs/places.md`. Needs `curl`
//! and `unzip`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use glister_places::{Entry, build_index};

use crate::fetch_models::{Asset, fetch};
use crate::workspace_root;

const DIRECTORY: &str = "places";
const INDEX: &str = "places.bin";

const CITIES: Asset = Asset {
    directory: DIRECTORY,
    file: "cities5000.zip",
    url: "https://github.com/open-glister/glister-models/releases/download/2/cities5000.zip",
    sha256: "8fa2f61e0fbe6ab023181a7b7dd19ad7994a895aed94a9ef4d301d95ea18fcf5",
};
const REGIONS: Asset = Asset {
    directory: DIRECTORY,
    file: "admin1CodesASCII.txt",
    url: "https://github.com/open-glister/glister-models/releases/download/2/admin1CodesASCII.txt",
    sha256: "2e4867f5397acb056ea26377601b57af37cb4c81399770225018e9e439e91ad3",
};
const COUNTRIES: Asset = Asset {
    directory: DIRECTORY,
    file: "countryInfo.txt",
    url: "https://github.com/open-glister/glister-models/releases/download/2/countryInfo.txt",
    sha256: "79f8f59ea01cbb40438bf1856dd6c2ff201f03f8fc72d0530b2646aaf603ef04",
};

/// Feature codes of places that no longer exist as such: historical,
/// abandoned, destroyed. Not where a photo is taken today.
const GONE: [&str; 3] = ["PPLH", "PPLQ", "PPLW"];

pub(crate) fn run() -> Result<(), String> {
    for asset in [&CITIES, &REGIONS, &COUNTRIES] {
        fetch(asset)?;
    }
    let directory = workspace_root().join(DIRECTORY);
    let countries = countries(&read(&directory.join(COUNTRIES.file))?)?;
    let regions = regions(&read(&directory.join(REGIONS.file))?)?;
    let cities = unzip(&directory.join(CITIES.file), "cities5000.txt")?;
    let entries = entries(&cities, &countries, &regions)?;

    let index = build_index(&entries);
    let target = directory.join(INDEX);
    let partial = directory.join(format!("{INDEX}.part"));
    fs::write(&partial, &index).map_err(|error| format!("{}: {error}", partial.display()))?;
    fs::rename(&partial, &target).map_err(|error| format!("{}: {error}", target.display()))?;
    println!(
        "{DIRECTORY}/{INDEX}: {} places, {} bytes",
        entries.len(),
        index.len()
    );
    Ok(())
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

/// The UTF-8 text of `member` in the zip archive at `path`.
fn unzip(path: &Path, member: &str) -> Result<String, String> {
    let output = Command::new("unzip")
        .arg("-p")
        .arg(path)
        .arg(member)
        .output()
        .map_err(|error| format!("cannot run unzip: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{}: unzip failed ({})",
            path.display(),
            output.status
        ));
    }
    String::from_utf8(output.stdout).map_err(|_| format!("{member}: not UTF-8"))
}

/// The tab-separated fields of a GeoNames line, checking their count.
fn fields<'a>(line: &'a str, count: usize, file: &str) -> Result<Vec<&'a str>, String> {
    let fields: Vec<&str> = line.split('\t').collect();
    if fields.len() < count {
        return Err(format!("{file}: expected {count} fields in `{line}`"));
    }
    Ok(fields)
}

/// Country names by ISO 3166 code, from `countryInfo.txt` (columns ISO,
/// ISO3, ISO-Numeric, fips, Country, …; `#` starts a comment line).
fn countries(text: &str) -> Result<HashMap<String, String>, String> {
    text.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let fields = fields(line, 5, COUNTRIES.file)?;
            Ok((fields[0].to_owned(), fields[4].to_owned()))
        })
        .collect()
}

/// Region names by `CC.code`, from `admin1CodesASCII.txt` (columns code,
/// name, ASCII name, geonameid).
fn regions(text: &str) -> Result<HashMap<String, String>, String> {
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let fields = fields(line, 2, REGIONS.file)?;
            Ok((fields[0].to_owned(), fields[1].to_owned()))
        })
        .collect()
}

/// The places of `cities5000.txt` (GeoNames main table: 1 name, 4 latitude,
/// 5 longitude, 7 feature code, 8 country code, 10 admin1 code, 14
/// population), minus those [`GONE`]. A region missing from
/// `admin1CodesASCII.txt` is left out; a country missing from
/// `countryInfo.txt` is an error.
fn entries(
    text: &str,
    countries: &HashMap<String, String>,
    regions: &HashMap<String, String>,
) -> Result<Vec<Entry>, String> {
    let mut entries = Vec::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let fields = fields(line, 15, CITIES.file)?;
        if GONE.contains(&fields[7]) {
            continue;
        }
        let coordinate = |field: &str, limit: f64| {
            field
                .parse::<f64>()
                .ok()
                .filter(|value| value.abs() <= limit)
                .ok_or_else(|| format!("{}: bad coordinate in `{line}`", CITIES.file))
        };
        let country_code = fields[8];
        let country = countries
            .get(country_code)
            .ok_or_else(|| format!("{}: unknown country in `{line}`", CITIES.file))?;
        entries.push(Entry {
            latitude: coordinate(fields[4], 90.0)?,
            longitude: coordinate(fields[5], 180.0)?,
            name: fields[1].to_owned(),
            region: regions
                .get(&format!("{country_code}.{}", fields[10]))
                .cloned(),
            country: country.clone(),
            population: fields[14]
                .parse()
                .map_err(|_| format!("{}: bad population in `{line}`", CITIES.file))?,
        });
    }
    Ok(entries)
}
