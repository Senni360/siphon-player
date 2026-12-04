//! Direct, bounded downloads from Spotify. Installed builds are immutable;
//! replacing a small pointer never overwrites a running Windows executable.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::{Component, Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const CDN: &str = "soloist-builds.spotifycdn.com";
const ARCHIVE_LIMIT: usize = 80 * 1024 * 1024;
const EXPANDED_LIMIT: u64 = 160 * 1024 * 1024;
pub const DAY: u64 = 86_400;
/// A build that runs this long, or plays a song, has proved it works here.
pub(super) const TRIAL: Duration = Duration::from_secs(5 * 60);
/// Early crashes in a row before a build on trial is given up on.
pub(super) const CRASH_LIMIT: u32 = 2;
/// A build that has worked here once gets one more chance.
pub(super) const PROVEN_CRASH_LIMIT: u32 = 3;
/// Bad builds remembered, oldest forgotten first.
const BAD_LIMIT: usize = 8;
const TRIAL_FILE: &str = "trial.json";
/// The build `current.json` named before it last changed. It stays after the
/// new build proves itself, so one that breaks later still has a fallback.
const PREVIOUS: &str = "previous.json";

pub fn artifact(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Some("soloist_release_x86_64.tar.gz"),
        ("linux", "aarch64") => Some("soloist_release_arm64.tar.gz"),
        ("linux", "arm") => Some("soloist_release_arm32.tar.gz"),
        ("macos", "aarch64") => Some("soloist_release_osx_arm64.tar.gz"),
        ("windows", "x86_64") => Some("soloist_release_windows_x86_64.zip"),
        _ => None,
    }
}

pub fn supported() -> bool {
    artifact(std::env::consts::OS, std::env::consts::ARCH).is_some()
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Build {
    pub version: String,
    pub built: u64,
    pub checked: u64,
    pub digest: String,
}
impl Build {
    pub fn path(&self, root: &Path) -> PathBuf {
        root.join(&self.digest).join(executable())
    }
    pub fn usable(&self, at: u64) -> bool {
        self.built <= at.saturating_add(DAY)
            && at < self.built.saturating_add(90 * DAY)
            && self.digest.len() == 64
            && self.digest.bytes().all(|b| b.is_ascii_hexdigit())
    }
    pub fn due(&self, at: u64) -> bool {
        at.saturating_sub(self.built) >= 60 * DAY && at.saturating_sub(self.checked) >= DAY
    }
}
fn executable() -> &'static str {
    if cfg!(windows) {
        "soloist.exe"
    } else {
        "soloist"
    }
}

pub fn private_dir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// A path alone is not an installation identity: two computers commonly have
/// the same username and state directory. Keep a random identity across starts.
pub async fn instance_id(root: &Path) -> Result<String> {
    let path = root.join("instance-id");
    match tokio::fs::read_to_string(&path).await {
        Ok(id) => {
            ensure!(
                id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()),
                "The saved Soloist installation identity is invalid"
            );
            Ok(id)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let id = format!("{:032x}", rand::random::<u128>());
            let bytes = id.as_bytes().to_vec();
            tokio::task::spawn_blocking(move || fastframe_file::write_private(&path, bytes))
                .await??;
            Ok(id)
        }
        Err(error) => Err(error.into()),
    }
}

pub async fn saved(root: &Path, name: &str) -> Option<Build> {
    let build: Build =
        serde_json::from_slice(&tokio::fs::read(root.join(name)).await.ok()?).ok()?;
    if !build.usable(now()) {
        return None;
    }
    let bytes = tokio::fs::read(build.path(root)).await.ok()?;
    (format!("{:x}", Sha256::digest(&bytes)) == build.digest).then_some(build)
}

pub async fn remember(root: &Path, name: &str, build: &Build) -> Result<()> {
    write_json(root.join(name), build).await
}
async fn write_json(path: PathBuf, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    tokio::task::spawn_blocking(move || fastframe_file::write_private(&path, bytes)).await??;
    Ok(())
}

/// Makes `build` the current one. The build it replaces becomes the previous
/// one, unless it has crashed its way onto the bad list.
pub(super) async fn promote(root: &Path, build: &Build, trial: &Trial) -> Result<()> {
    if let Some(old) = saved(root, "current.json").await
        && old.digest != build.digest
        && !trial.is_bad(&old.digest)
    {
        remember(root, PREVIOUS, &old).await?;
    }
    remember(root, "current.json", build).await
}

/// The newest installed build that has not crashed its way onto the bad list:
/// a waiting update, then the current build, then the one before it.
pub(super) async fn installed(root: &Path, trial: &Trial) -> Option<Build> {
    for name in ["pending.json", "current.json", PREVIOUS] {
        if let Some(build) = saved(root, name).await
            && !trial.is_bad(&build.digest)
        {
            return Some(build);
        }
    }
    None
}

/// How the installed builds have fared on this computer. A build is on trial
/// until it plays a song or runs for `TRIAL`; one that keeps crashing before
/// then goes on the bad list and is never started again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Trial {
    /// The last build that proved itself.
    #[serde(default)]
    pub proven: Option<String>,
    /// The build whose early crashes `crashes` counts.
    #[serde(default)]
    pub crashed: Option<String>,
    #[serde(default)]
    pub crashes: u32,
    #[serde(default)]
    pub bad: Vec<String>,
}
impl Trial {
    /// A missing or unreadable file is a fresh trial, never an error: it only
    /// decides which build to try first.
    pub(super) async fn load(root: &Path) -> Self {
        tokio::fs::read(root.join(TRIAL_FILE))
            .await
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }
    pub(super) async fn save(&self, root: &Path) -> Result<()> {
        write_json(root.join(TRIAL_FILE), self).await
    }
    pub(super) fn on_trial(&self, digest: &str) -> bool {
        self.proven.as_deref() != Some(digest)
    }
    /// Early crashes in a row that make `digest` a bad build.
    pub(super) fn limit(&self, digest: &str) -> u32 {
        if self.on_trial(digest) {
            CRASH_LIMIT
        } else {
            PROVEN_CRASH_LIMIT
        }
    }
    /// Counts an early crash of `digest`. Returns whether that made it bad.
    pub(super) fn crashed(&mut self, digest: &str) -> bool {
        if self.crashed.as_deref() != Some(digest) {
            self.crashed = Some(digest.to_owned());
            self.crashes = 0;
        }
        self.crashes = self.crashes.saturating_add(1);
        if self.crashes < self.limit(digest) {
            return false;
        }
        if !self.is_bad(digest) {
            self.bad.push(digest.to_owned());
            while self.bad.len() > BAD_LIMIT {
                self.bad.remove(0);
            }
        }
        true
    }
    /// Records that `digest` works here. Returns whether anything changed.
    pub(super) fn proved(&mut self, digest: &str) -> bool {
        let before = self.clone();
        self.proven = Some(digest.to_owned());
        if self.crashed.as_deref() == Some(digest) {
            self.crashed = None;
            self.crashes = 0;
        }
        *self != before
    }
    pub(super) fn is_bad(&self, digest: &str) -> bool {
        self.bad.iter().any(|bad| bad == digest)
    }
    /// A newly entered key gives every build another chance: a wrong key
    /// also stops Soloist before it is ready, through no fault of the build.
    pub(super) fn forgive(&mut self) {
        self.crashed = None;
        self.crashes = 0;
        self.bad.clear();
    }
}

/// Keeps the build about to run and every build a pointer names. Abandoned
/// staging folders are collected next day.
pub async fn collect(root: &Path, running: &str) -> Result<()> {
    let mut keep = vec![running.to_owned()];
    for name in ["current.json", "pending.json", PREVIOUS] {
        // Read without checking the build: an unusable one is no reason to
        // delete what a pointer names.
        if let Ok(bytes) = tokio::fs::read(root.join(name)).await
            && let Ok(build) = serde_json::from_slice::<Build>(&bytes)
        {
            keep.push(build.digest);
        }
    }
    let mut entries = tokio::fs::read_dir(root).await?;
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name().to_string_lossy().into_owned();
        let old_build = name.len() == 64
            && name.bytes().all(|b| b.is_ascii_hexdigit())
            && !keep.contains(&name);
        let old_stage = name.starts_with("staging-")
            && entry
                .metadata()
                .await?
                .modified()?
                .elapsed()
                .is_ok_and(|age| age > Duration::from_secs(DAY));
        if (old_build || old_stage) && entry.file_type().await?.is_dir() {
            let _ = tokio::fs::remove_dir_all(entry.path()).await;
        }
    }
    Ok(())
}

pub fn parse_version(text: &str, at: u64) -> Result<(String, u64)> {
    let words: Vec<_> = text.split_whitespace().collect();
    ensure!(
        words.first() == Some(&"soloist"),
        "Unexpected Soloist version response"
    );
    let version = words.get(1).context("Missing Soloist version")?.to_string();
    let index = words
        .iter()
        .position(|word| *word == "build")
        .context("Missing Soloist build date")?;
    let built: u64 = words
        .get(index + 1)
        .context("Missing Soloist build date")?
        .parse()?;
    ensure!(
        built <= at.saturating_add(DAY) && at < built.saturating_add(90 * DAY),
        "Spotify's downloaded Soloist build has expired. Check the computer's date and try again later."
    );
    Ok((version, built))
}

fn accepted(path: &Path, exe: &str) -> Result<Option<String>> {
    ensure!(
        path.components()
            .all(|p| matches!(p, Component::Normal(_) | Component::CurDir)),
        "Unsafe path in Soloist archive"
    );
    let name = path
        .file_name()
        .and_then(|p| p.to_str())
        .context("Invalid archive entry")?;
    ensure!(!name.contains('\\'), "Unsafe path in Soloist archive");
    Ok([exe, "THIRD_PARTY_LICENSES.txt", "CHANGELOG.md"]
        .contains(&name)
        .then(|| name.to_string()))
}

fn extract(bytes: &[u8], zipped: bool, destination: &Path, exe: &str) -> Result<()> {
    private_dir(destination)?;
    let mut seen = std::collections::HashSet::new();
    let mut total = 0u64;
    let mut save = |name: &str, size: u64, reader: &mut dyn Read| -> Result<()> {
        total = total.checked_add(size).context("Archive too large")?;
        ensure!(
            total <= EXPANDED_LIMIT && seen.insert(name.to_owned()),
            "Invalid Soloist archive size or duplicate entry"
        );
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination.join(name))?;
        let written = std::io::copy(&mut reader.take(size + 1), &mut file)?;
        ensure!(written == size, "Truncated Soloist archive");
        file.sync_all()?;
        Ok(())
    };
    if zipped {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
        ensure!(archive.len() <= 64, "Too many Soloist archive entries");
        // Reject archives whose local headers tell a different story from
        // their central directory, including aliases and overlapping entries.
        archive.validate_header_consistency()?;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i)?;
            ensure!(!entry.is_symlink(), "Link in Soloist archive");
            let name = accepted(
                Path::new(
                    entry
                        .name()
                        .context("Invalid Soloist archive filename")?
                        .as_ref(),
                ),
                exe,
            )?;
            if entry.is_file()
                && let Some(name) = name
            {
                save(&name, entry.size(), &mut entry)?;
            }
        }
    } else {
        let decoded = flate2::read::GzDecoder::new(bytes).take(EXPANDED_LIMIT + 1);
        let mut archive = tar::Archive::new(decoded);
        for (i, entry) in archive.entries()?.enumerate() {
            ensure!(i < 64, "Too many Soloist archive entries");
            let mut entry = entry?;
            let kind = entry.header().entry_type();
            ensure!(
                kind.is_file() || kind.is_dir(),
                "Link or special file in Soloist archive"
            );
            let name = accepted(&entry.path()?, exe)?;
            if kind.is_file()
                && let Some(name) = name
            {
                save(&name, entry.size(), &mut entry)?;
            }
        }
    }
    ensure!(
        seen.contains(exe),
        "Soloist executable missing from archive"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            destination.join(exe),
            std::fs::Permissions::from_mode(0o700),
        )?;
    }
    Ok(())
}

pub async fn download(
    root: &Path,
    http: &crate::http::Http,
    progress: &(dyn Fn(u64, u64) + Send + Sync),
) -> Result<Build> {
    let artifact = artifact(std::env::consts::OS, std::env::consts::ARCH)
        .context("Spotify does not publish Soloist for this platform")?;
    let mut response = http
        .client()
        .map_err(anyhow::Error::msg)?
        .get(format!("https://{CDN}/{artifact}"))
        .timeout(Duration::from_secs(180))
        .send()
        .await?
        .error_for_status()?;
    ensure!(
        response.url().scheme() == "https" && response.url().host_str() == Some(CDN),
        "Soloist download left Spotify's download server"
    );
    let total = response.content_length().unwrap_or(0);
    ensure!(
        total <= ARCHIVE_LIMIT as u64,
        "Soloist download is too large"
    );
    let mut bytes = Vec::new();
    let mut reported = std::time::Instant::now();
    progress(0, total);
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes.len().saturating_add(chunk.len()) <= ARCHIVE_LIMIT,
            "Soloist download is too large"
        );
        bytes.extend_from_slice(&chunk);
        if reported.elapsed() >= Duration::from_millis(150) {
            progress(bytes.len() as u64, total);
            reported = std::time::Instant::now();
        }
    }
    let stage = root.join(format!("staging-{:016x}", rand::random::<u64>()));
    let extracting = stage.clone();
    let result = tokio::task::spawn_blocking(move || {
        extract(
            &bytes,
            artifact.ends_with(".zip"),
            &extracting,
            executable(),
        )
    })
    .await?;
    if let Err(error) = result {
        let _ = tokio::fs::remove_dir_all(&stage).await;
        return Err(error);
    }
    let result = async {
        let mut command = tokio::process::Command::new(stage.join(executable()));
        command.arg("--version").kill_on_drop(true);
        #[cfg(windows)] command.creation_flags(0x08000000);
        let output = tokio::time::timeout(Duration::from_secs(10), command.output()).await??;
        ensure!(output.status.success(), "Downloaded Soloist could not run on this computer");
        let (version, built) = parse_version(std::str::from_utf8(&output.stdout)?, now())?;
        let digest = format!("{:x}", Sha256::digest(tokio::fs::read(stage.join(executable())).await?));
        let build = Build { version, built, checked: now(), digest };
        let destination = root.join(&build.digest);
        if !destination.exists() { tokio::fs::rename(&stage, &destination).await?; }
        else if saved_build_matches(&build, root).await { /* The same official build is already present. */ }
        else { bail!("The installed Soloist build failed its integrity check. Remove it and try again."); }
        Ok(build)
    }.await;
    let _ = tokio::fs::remove_dir_all(&stage).await;
    result
}
async fn saved_build_matches(build: &Build, root: &Path) -> bool {
    tokio::fs::read(build.path(root))
        .await
        .is_ok_and(|bytes| format!("{:x}", Sha256::digest(bytes)) == build.digest)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn platform_matrix_and_expiry_use_build_date() {
        assert!(artifact("macos", "x86_64").is_none());
        assert!(artifact("windows", "aarch64").is_none());
        assert!(artifact("windows", "x86_64").unwrap().ends_with(".zip"));
        for arch in ["arm", "aarch64", "x86_64"] {
            assert!(artifact("linux", arch).is_some());
        }
        let at = 1_800_000_000;
        assert!(parse_version(&format!("soloist 1.3 build {} (date)", at - 89 * DAY), at).is_ok());
        assert!(parse_version(&format!("soloist 1.3 build {} (date)", at - 90 * DAY), at).is_err());
        assert!(parse_version("soloist 1.3 build nonsense", at).is_err());
        assert!(parse_version(&format!("soloist 1.3 build {}", at + 2 * DAY), at).is_err());
    }
    #[test]
    fn rejects_traversal_and_windows_paths() {
        for path in ["../soloist", "/soloist", "C:\\soloist", "foo/../../soloist"] {
            assert!(accepted(Path::new(path), "soloist").is_err());
        }
        assert_eq!(
            accepted(Path::new("./soloist"), "soloist")
                .unwrap()
                .as_deref(),
            Some("soloist")
        );
    }
    fn scratch() -> PathBuf {
        crate::test_dirs::temp_dir().join(format!("soloist-archive-test-{}", rand::random::<u64>()))
    }
    #[tokio::test]
    async fn installation_identity_survives_restart_and_differs_between_computers() {
        let first = scratch();
        let second = scratch();
        private_dir(&first).unwrap();
        private_dir(&second).unwrap();
        let id = instance_id(&first).await.unwrap();
        assert_eq!(id, instance_id(&first).await.unwrap());
        assert_ne!(id, instance_id(&second).await.unwrap());
        std::fs::write(first.join("instance-id"), b"broken").unwrap();
        assert!(instance_id(&first).await.is_err());
        std::fs::remove_dir_all(first).unwrap();
        std::fs::remove_dir_all(second).unwrap();
    }
    fn tarball(entries: &[(&str, &[u8], tar::EntryType)]) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for (name, bytes, kind) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o700);
            header.set_entry_type(*kind);
            if kind.is_symlink() {
                header.set_link_name("/outside").unwrap();
            }
            header.set_cksum();
            tar.append_data(&mut header, name, *bytes).unwrap();
        }
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut gzip, &tar.into_inner().unwrap()).unwrap();
        gzip.finish().unwrap()
    }
    #[test]
    fn archive_extracts_only_the_player_and_notices() {
        let dir = scratch();
        let bytes = tarball(&[
            ("soloist", b"executable", tar::EntryType::Regular),
            (
                "THIRD_PARTY_LICENSES.txt",
                b"licenses",
                tar::EntryType::Regular,
            ),
            ("surprise.sh", b"other", tar::EntryType::Regular),
        ]);
        extract(&bytes, false, &dir, "soloist").unwrap();
        assert_eq!(std::fs::read(dir.join("soloist")).unwrap(), b"executable");
        assert!(dir.join("THIRD_PARTY_LICENSES.txt").exists());
        assert!(!dir.join("surprise.sh").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn rejects_links_duplicates_and_missing_executables() {
        for entries in [
            vec![("soloist", b"".as_slice(), tar::EntryType::Symlink)],
            vec![
                ("soloist", b"a".as_slice(), tar::EntryType::Regular),
                ("soloist", b"b".as_slice(), tar::EntryType::Regular),
            ],
            vec![("README", b"x".as_slice(), tar::EntryType::Regular)],
        ] {
            let dir = scratch();
            assert!(extract(&tarball(&entries), false, &dir, "soloist").is_err());
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    #[test]
    fn extracts_windows_zip_and_checks_crc() {
        use std::io::Write;
        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        archive
            .start_file(
                "soloist.exe",
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
        archive.write_all(b"executable").unwrap();
        let mut bytes = archive.finish().unwrap().into_inner();
        let dir = scratch();
        extract(&bytes, true, &dir, "soloist.exe").unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let start = bytes.windows(10).position(|w| w == b"executable").unwrap();
        bytes[start] ^= 1;
        assert!(extract(&bytes, true, &dir, "soloist.exe").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn zip_header_disagreements_and_traversal_never_overwrite_outside_files() {
        use std::io::Write;
        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        archive
            .start_file("soloist.exe", zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(b"executable").unwrap();
        let bytes = archive.finish().unwrap().into_inner();
        let local = bytes.windows(4).position(|w| w == b"PK\x03\x04").unwrap() + 30;
        let central = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap() + 46;
        for offsets in [vec![local], vec![central], vec![local, central]] {
            let root = scratch();
            private_dir(&root).unwrap();
            let outside = root.join("evil.exe");
            std::fs::write(&outside, b"leave alone").unwrap();
            let mut forged = bytes.clone();
            for offset in offsets {
                forged[offset..offset + 11].copy_from_slice(b"../evil.exe");
            }
            assert!(extract(&forged, true, &root.join("build"), "soloist.exe").is_err());
            assert_eq!(std::fs::read(outside).unwrap(), b"leave alone");
            std::fs::remove_dir_all(root).unwrap();
        }
    }
    #[test]
    #[ignore = "requires SOLOIST_QA_ZIP pointing to Spotify's current official Windows archive"]
    fn official_windows_archive_extracts() {
        let bytes = std::fs::read(std::env::var("SOLOIST_QA_ZIP").unwrap()).unwrap();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "soloist-windows-archive-qa-{}",
                rand::random::<u64>()
            ));
        let result = extract(&bytes, true, &root, "soloist.exe");
        let _ = std::fs::remove_dir_all(root);
        result.unwrap();
    }
    #[tokio::test]
    async fn corrupted_build_is_never_restored_and_updates_are_due_before_expiry() {
        let root = scratch();
        let bytes = b"executable";
        let build = Build {
            version: "test".into(),
            built: now() - 65 * DAY,
            checked: now() - 2 * DAY,
            digest: format!("{:x}", Sha256::digest(bytes)),
        };
        assert!(build.due(now()));
        assert!(build.usable(now()));
        private_dir(build.path(&root).parent().unwrap()).unwrap();
        std::fs::write(build.path(&root), bytes).unwrap();
        remember(&root, "current.json", &build).await.unwrap();
        assert!(saved(&root, "current.json").await.is_some());
        std::fs::write(build.path(&root), b"modified").unwrap();
        assert!(saved(&root, "current.json").await.is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
    fn digest(n: u8) -> String {
        format!("{n:064x}")
    }
    #[test]
    fn crashes_count_in_a_row_and_a_proven_build_gets_one_more() {
        let mut trial = Trial::default();
        let (a, b, c) = (digest(1), digest(2), digest(3));
        assert!(trial.on_trial(&a));
        assert!(!trial.crashed(&a));
        assert!(trial.crashed(&a));
        assert!(trial.is_bad(&a));
        // Another build's crash breaks the run.
        assert!(!trial.crashed(&b));
        assert!(!trial.crashed(&c));
        assert!(!trial.crashed(&b));
        assert!(!trial.is_bad(&b));
        // Proving clears the count, and a proven build gets one more chance.
        assert!(trial.proved(&b));
        assert!(!trial.proved(&b));
        assert_eq!(trial.limit(&b), PROVEN_CRASH_LIMIT);
        assert!(!trial.crashed(&b));
        assert!(!trial.crashed(&b));
        assert!(trial.crashed(&b));
        assert!(trial.is_bad(&b));
        // The bad list keeps only the latest.
        for n in 10..20 {
            assert!(!trial.crashed(&digest(n)));
            assert!(trial.crashed(&digest(n)));
        }
        assert_eq!(trial.bad.len(), BAD_LIMIT);
        assert!(!trial.is_bad(&a));
        assert!(trial.is_bad(&digest(19)));
        trial.forgive();
        assert!(trial.bad.is_empty());
        assert_eq!(trial.proven.as_deref(), Some(b.as_str()));
    }
    fn install_fake(root: &Path, bytes: &[u8]) -> Build {
        let build = Build {
            version: String::from_utf8_lossy(bytes).into_owned(),
            built: now() - DAY,
            checked: now(),
            digest: format!("{:x}", Sha256::digest(bytes)),
        };
        private_dir(build.path(root).parent().unwrap()).unwrap();
        std::fs::write(build.path(root), bytes).unwrap();
        build
    }
    #[tokio::test]
    async fn a_proven_build_that_starts_crashing_falls_back_to_the_one_before() {
        let root = scratch();
        private_dir(&root).unwrap();
        let mut trial = Trial::default();
        let old = install_fake(&root, b"old");
        let new = install_fake(&root, b"new");
        promote(&root, &old, &trial).await.unwrap();
        assert!(saved(&root, PREVIOUS).await.is_none());
        promote(&root, &new, &trial).await.unwrap();
        assert!(trial.proved(&new.digest));
        assert_eq!(saved(&root, PREVIOUS).await.unwrap().digest, old.digest);
        assert_eq!(installed(&root, &trial).await.unwrap().digest, new.digest);
        // The previous build is kept for that day.
        collect(&root, &new.digest).await.unwrap();
        assert!(old.path(&root).exists() && new.path(&root).exists());
        // Weeks later the proven build starts crashing.
        assert!(!trial.crashed(&new.digest));
        assert!(!trial.crashed(&new.digest));
        assert!(trial.crashed(&new.digest));
        assert_eq!(installed(&root, &trial).await.unwrap().digest, old.digest);
        // Going back does not make the bad build the fallback.
        promote(&root, &old, &trial).await.unwrap();
        assert_eq!(saved(&root, PREVIOUS).await.unwrap().digest, old.digest);
        // A build no pointer names any more is removed.
        let stray = root.join(digest(9));
        std::fs::create_dir(&stray).unwrap();
        collect(&root, &old.digest).await.unwrap();
        assert!(!stray.exists() && !new.path(&root).exists());
        assert!(old.path(&root).exists());
        // When the one before has crashed too, nothing installed is left.
        assert!(!trial.crashed(&old.digest));
        assert!(trial.crashed(&old.digest));
        assert!(installed(&root, &trial).await.is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[tokio::test]
    async fn a_missing_or_corrupt_trial_file_is_a_fresh_trial() {
        let root = scratch();
        private_dir(&root).unwrap();
        assert_eq!(Trial::load(&root).await, Trial::default());
        let corrupt: [&[u8]; 4] = [b"not json", b"", b"[1,2]", br#"{"crashes":-1}"#];
        for corrupt in corrupt {
            std::fs::write(root.join(TRIAL_FILE), corrupt).unwrap();
            assert_eq!(Trial::load(&root).await, Trial::default());
        }
        // A file from an older or newer Encore keeps what it shares.
        std::fs::write(root.join(TRIAL_FILE), br#"{"proven":"abc","later":true}"#).unwrap();
        assert_eq!(Trial::load(&root).await.proven.as_deref(), Some("abc"));
        let mut trial = Trial::default();
        trial.crashed(&digest(1));
        trial.save(&root).await.unwrap();
        assert_eq!(Trial::load(&root).await, trial);
        std::fs::remove_dir_all(root).unwrap();
    }
}
