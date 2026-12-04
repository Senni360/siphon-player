//! Rules the agent guide used to state in prose, checked instead.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn rust_files(dir: &Path, into: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, into);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            into.push(path);
        }
    }
}

/// The source without the items behind `#[cfg(test)]`, which may wait as
/// long as they like. Braces are counted line by line, which is exact enough
/// for formatted code.
fn shipped(source: &str) -> Vec<(usize, &str)> {
    let mut kept = Vec::new();
    let mut lines = source.lines().enumerate();
    while let Some((index, line)) = lines.next() {
        if line.trim() != "#[cfg(test)]" {
            kept.push((index + 1, line));
            continue;
        }
        let mut depth = 0_i32;
        let mut opened = false;
        for (_, line) in lines.by_ref() {
            depth += line.matches('{').count() as i32;
            opened |= line.contains('{');
            depth -= line.matches('}').count() as i32;
            if (opened && depth <= 0) || (!opened && line.trim_end().ends_with(';')) {
                break;
            }
        }
    }
    kept
}

/// Views draw and emit actions. Anything that waits for the network, the
/// disk or the clock belongs to the backend's runtime or the player engine.
#[test]
fn views_do_no_blocking_work() {
    const BLOCKING: &[&str] = &[
        "block_on(",
        "reqwest::blocking",
        "thread::sleep(",
        "fs::write(",
        "fs::rename(",
        "fs::copy(",
        "fs::remove_file(",
        "fs::remove_dir",
        "fs::create_dir",
        "File::create(",
        "fastframe_file::write",
        "TcpStream::connect(",
        ".recv_timeout(",
    ];
    let mut files = Vec::new();
    rust_files(&root().join("src/ui"), &mut files);
    assert!(!files.is_empty());
    let mut found = Vec::new();
    for file in files {
        if file.components().any(|part| part.as_os_str() == "tests") {
            continue;
        }
        let source = fs::read_to_string(&file).unwrap();
        for (number, line) in shipped(&source) {
            let code = line.split("//").next().unwrap_or_default();
            for call in BLOCKING {
                if code.contains(call) {
                    found.push(format!(
                        "{}:{number}: {call}",
                        file.strip_prefix(root()).unwrap().display()
                    ));
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "views must not wait: send a Command to the backend and draw its answer\n{}",
        found.join("\n")
    );
}

/// The crates of one fork share types, so they move to a new revision
/// together: one `rev` or `tag` for each git repository in Cargo.toml.
#[test]
fn each_forked_repository_is_pinned_at_one_revision() {
    let manifest = fs::read_to_string(root().join("Cargo.toml")).unwrap();
    let mut pins: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let Some(url) = quoted_after(line, "git = ") else {
            continue;
        };
        let pin = ["rev = ", "tag = ", "branch = "]
            .iter()
            .find_map(|key| quoted_after(line, key))
            .unwrap_or("unpinned");
        pins.entry(url.to_owned())
            .or_default()
            .insert(pin.to_owned());
    }
    assert!(
        pins.keys().any(|url| url.ends_with("/egui")),
        "the egui fork is no longer patched in; drop it from this test's expectations"
    );
    for (url, revisions) in pins {
        assert!(
            revisions.len() == 1 && !revisions.contains("unpinned"),
            "{url} is pinned at {revisions:?}; move all its crates together"
        );
    }
}

fn quoted_after<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = &line[line.find(key)? + key.len()..];
    let rest = rest.strip_prefix('"')?;
    Some(&rest[..rest.find('"')?])
}

/// The egui fork shapes right-to-left runs itself and wants logical text, so
/// only `crate::bidi` may work out visual order.
#[test]
fn only_the_bidi_module_reorders_text() {
    let mut files = Vec::new();
    rust_files(&root().join("src"), &mut files);
    let outside: Vec<_> = files
        .into_iter()
        .filter(|file| !file.ends_with("src/bidi.rs") && !file.ends_with("src\\bidi.rs"))
        .filter(|file| fs::read_to_string(file).unwrap().contains("unicode_bidi"))
        .collect();
    assert!(
        outside.is_empty(),
        "pass logical text to crate::bidi instead of reordering it: {outside:?}"
    );
}

/// The release script and the updater agree on what a release zip holds.
#[test]
fn the_release_script_builds_what_the_updater_expects() {
    let script = fs::read_to_string(root().join("packaging/release.sh")).unwrap();
    assert!(
        script.contains("STEM=siphon-$TAG-x86_64-pc-windows-msvc"),
        "the updater finds the app in the zip's siphon-vVERSION-x86_64-pc-windows-msvc folder"
    );
    assert!(
        script.contains("packaging/siphon-portable.txt \"dist/$STEM/\""),
        "siphon-portable.txt ships beside siphon.exe"
    );
    assert!(
        script.contains("checksums.txt"),
        "the updater verifies checksums.txt"
    );
    let marker = fs::read_to_string(root().join("packaging/siphon-portable.txt")).unwrap();
    let paths = fs::read_to_string(root().join("src/paths.rs")).unwrap();
    assert!(
        paths.contains(&format!(
            "{:?}",
            format!(
                "{}
",
                marker.trim_end()
            )
        )),
        "packaging/siphon-portable.txt holds the marker src/paths.rs writes"
    );
}

/// Every file the agent guide points at exists, so a pointer cannot go stale
/// without a failing test.
#[test]
fn the_agent_guide_names_files_that_exist() {
    let guide = fs::read_to_string(root().join("AGENTS.md")).unwrap();
    let mut checked = 0;
    for name in guide.split('`').skip(1).step_by(2) {
        let looks_like_a_path = !name.contains(' ')
            && !name.starts_with('~')
            && !name.contains("VERSION")
            && (name.contains('/') || name.ends_with(".md"));
        if !looks_like_a_path {
            continue;
        }
        let path = name.trim_end_matches('/').trim_end_matches(".*");
        let exists = if name.ends_with(".*") {
            let path = root().join(path);
            let stem = path.file_name().unwrap().to_string_lossy().into_owned();
            fs::read_dir(path.parent().unwrap()).is_ok_and(|mut entries| {
                entries.any(|entry| {
                    entry
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with(&stem)
                })
            })
        } else {
            root().join(path).exists()
        };
        assert!(exists, "AGENTS.md names `{name}`, which does not exist");
        checked += 1;
    }
    assert!(checked > 0, "AGENTS.md names no files at all");
}
