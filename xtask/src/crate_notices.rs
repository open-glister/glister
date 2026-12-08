// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! `cargo xtask crate-notices FILE`: the licences and notices of the Rust
//! crates built into Glister's executables, which their licences ask a
//! binary to carry, and where their sources are. `tools/build-deb` writes
//! it for the package (`/usr/share/doc/glister/CRATE-NOTICES`).
//!
//! The crates are those `glister-app` and `glister-faces` (the packages
//! whose executables ship) depend on for this machine's platform, through
//! normal dependencies; build and development dependencies, and procedural
//! macros, which run at build time, are not in the executables. Each crate's
//! own licence files are copied, each text once, after the crates that
//! carry it.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::Value;

/// The workspace packages whose executables the package installs.
const SHIPPED: [&str; 2] = ["glister-app", "glister-faces"];

/// What a file's name holds, upper-cased, when it is a licence or notice.
const NOTICE_NAMES: [&str; 6] = [
    "LICEN",
    "COPYING",
    "COPYRIGHT",
    "NOTICE",
    "THIRD",
    "UNICODE",
];

/// A crate built into the executables.
struct Crate {
    name: String,
    version: String,
    licence: String,
    repository: Option<String>,
    /// Its licence and notice files.
    files: Vec<PathBuf>,
}

pub fn run(args: &[String]) -> Result<(), String> {
    let [out] = args else {
        return Err("crate-notices takes the file to write".to_owned());
    };
    let (version, crates) = shipped_crates()?;
    let text = notices(&version, &crates)?;
    fs::write(out, text).map_err(|error| format!("cannot write {out}: {error}"))?;
    println!("{} crates, written to {out}", crates.len());
    Ok(())
}

fn command_output(command: &mut Command) -> Result<Vec<u8>, String> {
    let output = command
        .output()
        .map_err(|error| format!("cannot run {command:?}: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{command:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(output.stdout)
}

/// Glister's version, and the crates built into its executables, by name.
fn shipped_crates() -> Result<(String, Vec<Crate>), String> {
    let rustc =
        String::from_utf8_lossy(&command_output(Command::new("rustc").arg("-vV"))?).into_owned();
    let host = rustc
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .ok_or("rustc names no host platform")?
        .to_owned();
    let metadata: Value = serde_json::from_slice(&command_output(
        Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned())).args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--filter-platform",
            &host,
        ]),
    )?)
    .map_err(|error| format!("cannot read cargo metadata: {error}"))?;

    let packages: HashMap<&str, &Value> = metadata["packages"]
        .as_array()
        .ok_or("cargo metadata lists no packages")?
        .iter()
        .filter_map(|package| Some((package["id"].as_str()?, package)))
        .collect();
    let nodes: HashMap<&str, &Value> = metadata["resolve"]["nodes"]
        .as_array()
        .ok_or("cargo metadata has no resolved graph")?
        .iter()
        .filter_map(|node| Some((node["id"].as_str()?, node)))
        .collect();
    let field = |id: &str, key: &str| packages.get(id).and_then(|package| package[key].as_str());
    let roots: Vec<&str> = SHIPPED
        .iter()
        .map(|name| {
            packages
                .keys()
                .copied()
                .find(|id| field(id, "name") == Some(name) && field(id, "source").is_none())
                .ok_or(format!("no workspace package {name}"))
        })
        .collect::<Result<_, _>>()?;
    let version = field(roots[0], "version")
        .ok_or("glister-app has no version")?
        .to_owned();
    let proc_macro = |id: &str| {
        packages[id]["targets"].as_array().is_some_and(|targets| {
            targets.iter().any(|target| {
                target["kind"]
                    .as_array()
                    .is_some_and(|kinds| kinds.iter().any(|kind| kind == "proc-macro"))
            })
        })
    };

    // Every package reached through normal dependencies.
    let mut reached: BTreeSet<&str> = BTreeSet::new();
    let mut next = roots.clone();
    while let Some(id) = next.pop() {
        if !reached.insert(id) {
            continue;
        }
        let deps = nodes
            .get(id)
            .and_then(|node| node["deps"].as_array())
            .into_iter()
            .flatten();
        for dep in deps {
            let normal = dep["dep_kinds"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|kind| kind["kind"].is_null()));
            if let Some(dep) = dep["pkg"].as_str()
                && normal
                && !proc_macro(dep)
            {
                next.push(dep);
            }
        }
    }

    let mut crates: Vec<Crate> = reached
        .into_iter()
        // Glister's own packages are the GPL work itself.
        .filter(|id| field(id, "source").is_some())
        .map(|id| {
            let package = packages[id];
            let manifest = PathBuf::from(field(id, "manifest_path").unwrap_or_default());
            let dir = manifest.parent().unwrap_or(Path::new("."));
            let mut files = notice_files(dir)?;
            if let Some(named) = field(id, "license_file") {
                let named = dir.join(named);
                if !files.contains(&named) {
                    files.push(named);
                }
            }
            Ok(Crate {
                name: field(id, "name").unwrap_or_default().to_owned(),
                version: field(id, "version").unwrap_or_default().to_owned(),
                licence: package["license"]
                    .as_str()
                    .unwrap_or("not stated")
                    .to_owned(),
                repository: field(id, "repository").map(str::to_owned),
                files,
            })
        })
        .collect::<Result<_, String>>()?;
    crates.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    Ok((version, crates))
}

/// The licence and notice files at the top of a crate's source.
fn notice_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries =
        fs::read_dir(dir).map_err(|error| format!("cannot list {}: {error}", dir.display()))?;
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path.file_name().is_some_and(|name| {
                    let name = name.to_string_lossy().to_uppercase();
                    NOTICE_NAMES.iter().any(|part| name.contains(part))
                })
        })
        .collect();
    files.sort();
    Ok(files)
}

fn notices(version: &str, crates: &[Crate]) -> Result<String, String> {
    let mut text = format!(
        "Rust crates built into Glister {version}\n\
         \n\
         Glister's executables (glister, glister-faces-worker,\n\
         glister-themes-worker) are built with the {count} crates below, at the\n\
         versions that Cargo.lock pins in Glister's source:\n\
         https://github.com/open-glister/glister/tree/v{version}\n\
         Each crate's source, at the version named, is on crates.io\n\
         (https://crates.io/crates/NAME/VERSION); `cargo vendor`, run in\n\
         Glister's source, fetches them all.\n\
         \n\
         The crates, with their licences:\n\n",
        count = crates.len()
    );
    for krate in crates {
        let _ = writeln!(
            text,
            "  {} {}: {}",
            krate.name, krate.version, krate.licence
        );
    }

    // Each text once, after the crates that carry it, in the order of the
    // first of them.
    let mut carried: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut without: Vec<&Crate> = Vec::new();
    for krate in crates {
        if krate.files.is_empty() {
            without.push(krate);
        }
        for file in &krate.files {
            let content = fs::read(file)
                .map_err(|error| format!("cannot read {}: {error}", file.display()))?;
            let content = String::from_utf8_lossy(&content).trim_end().to_owned();
            let name = file
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let entry = carried.entry(content.clone()).or_default();
            if entry.is_empty() {
                order.push(content);
            }
            entry.push(format!("{} {} ({name})", krate.name, krate.version));
        }
    }
    if !without.is_empty() {
        text.push_str(
            "\nThese crates' packages carry no licence text; their licence, and\n\
             where their authors publish it:\n\n",
        );
        for krate in without {
            let _ = writeln!(
                text,
                "  {} {}: {}, {}",
                krate.name,
                krate.version,
                krate.licence,
                krate.repository.as_deref().unwrap_or("no repository given")
            );
        }
    }
    text.push_str("\nTheir licences and notices follow, each text once.\n");
    for content in order {
        text.push_str("\n\n");
        text.push_str(&"=".repeat(72));
        text.push('\n');
        for carrier in &carried[&content] {
            let _ = writeln!(text, "{carrier}");
        }
        text.push_str(&"=".repeat(72));
        text.push_str("\n\n");
        text.push_str(&content);
        text.push('\n');
    }
    Ok(text)
}
