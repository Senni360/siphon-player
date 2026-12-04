//! Optional, user-installed Spotify Soloist. Siphon owns only the child it
//! started, and keeps its files and credentials separate from librespot.
pub mod install;
mod owned;
mod protocol;
mod volume;
use crate::{
    credentials::{Grant, Lease},
    http::Http,
    paths::AppDirs,
};
use anyhow::{Context, Result, bail, ensure};
pub use protocol::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::watch;

/// No Debug: a personal Soloist key is a usable secret.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub account: String,
    pub value: String,
}
impl Key {
    pub fn valid(&self) -> bool {
        !self.account.is_empty()
            && !self.value.is_empty()
            && self.value.len() <= 4096
            && self.value.bytes().all(|b| b.is_ascii_graphic())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Status {
    #[default]
    Off,
    Starting,
    NeedsKey,
    Downloading {
        received: u64,
        total: u64,
    },
    Pairing {
        name: String,
        version: String,
    },
    Ready {
        name: String,
        version: String,
        expires: u64,
    },
    Failed(String),
}
impl Status {
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Pairing { name, .. } | Self::Ready { name, .. } => Some(name),
            _ => None,
        }
    }
}
#[derive(Clone, Debug)]
pub enum Update {
    Status(Status),
    Changed {
        queue: bool,
    },
    UpdateReady(String),
    UpdateFailed,
    /// The listener chose this level, 0..=100, to keep for the next start.
    Volume(u8),
    /// The system's default audio output changed, so Soloist is starting again
    /// on it. `playing` is whether it was playing and should carry on.
    OutputMoved {
        playing: bool,
    },
}
pub type Notify = Arc<dyn Fn(Update) + Send + Sync>;

pub struct Handle {
    pub account: String,
    stop: watch::Sender<bool>,
    task: Option<tokio::task::JoinHandle<()>>,
    pub client: Client,
}
impl Handle {
    /// `volume` is the level the listener left Soloist at, which every start
    /// of the player is given again.
    pub fn start(
        dirs: AppDirs,
        account: String,
        key: Option<String>,
        lease: Lease,
        http: Http,
        notify: Notify,
        volume: Option<u8>,
    ) -> Self {
        let (stop, stopped) = watch::channel(false);
        let client = Client::default();
        let running = client.clone();
        let own_account = account.clone();
        let task = tokio::spawn(async move {
            let result = run(
                Run {
                    dirs,
                    account,
                    key,
                    lease,
                    http,
                    notify: notify.clone(),
                    client: running.clone(),
                    volume,
                },
                stopped,
            )
            .await;
            running.clear();
            if let Err(error) = result {
                notify(Update::Status(Status::Failed(error.to_string())));
            }
        });
        Self {
            account: own_account,
            stop,
            task: Some(task),
            client,
        }
    }
    pub fn is_running(&self) -> bool {
        self.task.as_ref().is_some_and(|task| !task.is_finished())
    }
    pub async fn stop(mut self) {
        self.client.clear();
        let _ = self.stop.send(true);
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.client.clear();
        let _ = self.stop.send(true);
    }
}

fn account_dir(dirs: &AppDirs, account: &str) -> PathBuf {
    dirs.state
        .join("soloist")
        .join("accounts")
        .join(format!("{:x}", Sha256::digest(account.as_bytes())))
}
pub async fn forget(dirs: &AppDirs) -> Result<()> {
    let path = dirs.state.join("soloist").join("accounts");
    match tokio::fs::remove_dir_all(path).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

struct Run {
    dirs: AppDirs,
    account: String,
    key: Option<String>,
    lease: Lease,
    http: Http,
    notify: Notify,
    client: Client,
    volume: Option<u8>,
}
async fn run(args: Run, mut stopped: watch::Receiver<bool>) -> Result<()> {
    let Run {
        dirs,
        account,
        key,
        lease,
        http,
        notify,
        client,
        volume,
    } = args;
    ensure!(
        install::supported(),
        "Spotify does not publish Soloist for this platform yet."
    );
    notify(Update::Status(Status::Starting));
    let prepare = async {
        let fresh_key = key.is_some();
        let key = match key {
            Some(value) => {
                let key = Key {
                    account: account.clone(),
                    value: value.trim().into(),
                };
                ensure!(
                    key.valid(),
                    "Enter a valid personal Soloist key from Spotify."
                );
                lease.save(Grant::Soloist(key.clone())).await.context(
                "Could not save the Soloist key. Unlock the system credential store and try again.",
            )?;
                key
            }
            None => match lease.load().await?.grant {
                Some(Grant::Soloist(key)) if key.account == account => key,
                _ => {
                    notify(Update::Status(Status::NeedsKey));
                    return Ok(None);
                }
            },
        };
        let root = dirs.state.join("soloist").join("builds");
        let data = account_dir(&dirs, &account);
        let prepare_root = root.clone();
        let prepare_data = data.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            if let Some(parent) = prepare_root.parent() {
                install::private_dir(parent)?;
            }
            install::private_dir(&prepare_root)?;
            install::private_dir(&prepare_data)?;
            Ok(())
        })
        .await??;
        let instance =
            install::instance_id(root.parent().expect("Soloist state directory")).await?;
        // Include the installation identity as well as the account/profile:
        // different computers can have identical state paths and usernames.
        let suffix = format!(
            "{:x}",
            Sha256::digest(format!("{instance}:{}", data.to_string_lossy()).as_bytes())
        );
        let name = format!("Siphon Soloist ({})", &suffix[..8]);
        let mut trial = install::Trial::load(&root).await;
        if fresh_key {
            trial.forgive();
            remember_trial(&root, &trial).await;
        }
        let progress =
            |received, total| notify(Update::Status(Status::Downloading { received, total }));
        let build = choose(&root, &http, &progress, &trial).await?;
        Ok::<_, anyhow::Error>(Some((key, root, data, name, build, trial)))
    };
    let prepared = tokio::select! {
        _ = stopped.changed() => return Ok(()),
        result = prepare => result?,
    };
    let Some((key, root, data, name, mut build, mut trial)) = prepared else {
        return Ok(());
    };
    let _ = install::collect(&root, &build.digest).await;
    let mut expired_retries = 0;
    let mut restarts = 0;
    // The listener's level outlives each player, so a restart keeps it.
    let mut kept = volume.map(|level| level.min(100));
    let mut output_restarts = OutputRestarts::default();
    loop {
        if *stopped.borrow() {
            return Ok(());
        }
        let current = install::saved(&root, "current.json").await;
        let started = Instant::now();
        let mut health = Health::default();
        let outcome = process(
            Player {
                root: &root,
                data: &data,
                name: &name,
                key: &key,
                build: &build,
                http: &http,
                notify: &notify,
                client: &client,
                trial: &mut trial,
                kept: &mut kept,
                output_restarts: &mut output_restarts,
            },
            stopped.clone(),
            &mut health,
        )
        .await;
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                if early(health.code, health.played, started.elapsed()) {
                    let bad = trial.crashed(&build.digest);
                    remember_trial(&root, &trial).await;
                    if bad {
                        log::warn!(
                            "Soloist {} keeps crashing here; trying another build",
                            build.version
                        );
                        let progress = |received, total| {
                            notify(Update::Status(Status::Downloading { received, total }))
                        };
                        build = tokio::select! {
                            _ = stopped.changed() => return Ok(()),
                            result = choose(&root, &http, &progress, &trial) => result.context(KEEPS_CRASHING)?,
                        };
                        restarts = 0;
                        continue;
                    }
                }
                if let Some(current) =
                    current.filter(|old| old.digest != build.digest && !trial.is_bad(&old.digest))
                {
                    build = current;
                    // Restore the pointer before retrying. If the old player
                    // also fails, it must report the error instead of bouncing
                    // forever between two installed builds.
                    install::remember(&root, "current.json", &build).await?;
                    let _ = tokio::fs::remove_file(root.join("pending.json")).await;
                    notify(Update::UpdateFailed);
                    continue;
                }
                // It stopped after running for a while, so bring it back rather
                // than leave the person without a player. One that keeps
                // stopping at once has a reason to report, such as a bad key.
                if started.elapsed() >= HEALTHY_RUN {
                    restarts = 0;
                }
                if restarts >= RESTART_LIMIT {
                    return Err(error);
                }
                restarts += 1;
                log::warn!("Soloist stopped; starting it again ({restarts}/{RESTART_LIMIT})");
                tokio::select! {
                    _ = stopped.changed() => return Ok(()),
                    _ = tokio::time::sleep(RESTART_DELAY) => {}
                }
                continue;
            }
        };
        match outcome {
            Outcome::Stopped => return Ok(()),
            Outcome::Update(next) => build = next,
            // Not a failure: the same build starts again on the new output,
            // without counting against its restarts or its trial.
            Outcome::OutputChanged => {}
            Outcome::Expired if expired_retries == 0 => {
                expired_retries += 1;
                let progress = |received, total| {
                    notify(Update::Status(Status::Downloading { received, total }))
                };
                build = tokio::select! {
                    _ = stopped.changed() => return Ok(()),
                    result = install::download(&root, &http, &progress) => result?,
                };
                ensure!(!trial.is_bad(&build.digest), KEEPS_CRASHING);
            }
            Outcome::Expired => bail!(
                "Spotify's current Soloist build has expired. Try again when Spotify publishes its replacement."
            ),
        }
    }
}

const KEEPS_CRASHING: &str = "Soloist keeps crashing on this computer. Use the built-in player until Spotify publishes a new build.";

/// The build to start: the newest installed one that has not crashed its way
/// onto the bad list, else what Spotify publishes now unless that has too.
async fn choose(
    root: &std::path::Path,
    http: &Http,
    progress: &(dyn Fn(u64, u64) + Send + Sync),
    trial: &install::Trial,
) -> Result<install::Build> {
    if let Some(build) = install::installed(root, trial).await {
        return Ok(build);
    }
    let build = install::download(root, http, progress).await?;
    ensure!(!trial.is_bad(&build.digest), KEEPS_CRASHING);
    Ok(build)
}

/// The trial only steers which build starts, so failing to save it never
/// stops the player.
async fn remember_trial(root: &std::path::Path, trial: &install::Trial) {
    if let Err(error) = trial.save(root).await {
        log::warn!("Could not save how Soloist builds have fared: {error}");
    }
}

/// Whether a run that ended in an error counts against its build: it stopped
/// on its own or was given up on, before it played anything or ran its trial.
/// Exit code 0 is a clean stop and 10 an expired build, neither a crash.
fn early(code: Option<i32>, played: bool, ran: Duration) -> bool {
    !matches!(code, Some(0 | 10)) && !played && ran < install::TRIAL
}

/// How Windows reports a process ended by an access violation.
const ACCESS_VIOLATION: i32 = 0xC000_0005_u32 as i32;

fn stopped_message(code: Option<i32>, ready: bool) -> &'static str {
    match (code == Some(ACCESS_VIOLATION), ready) {
        (true, false) => {
            "Soloist crashed as it started. This build may not run on this computer; Encore will try another."
        }
        (true, true) => "Soloist crashed. Retry in Settings to start it again.",
        (false, false) => {
            "Soloist stopped before it was ready. Check your key and this computer's audio service, then retry."
        }
        (false, true) => "Soloist stopped. Retry in Settings to start it again.",
    }
}

/// What one run showed about its build.
#[derive(Default)]
struct Health {
    /// It played a song.
    played: bool,
    /// Its own exit code, when it stopped by itself.
    code: Option<i32>,
}

enum Outcome {
    Stopped,
    Update(install::Build),
    Expired,
    /// The default audio output moved, so the player starts again on it.
    OutputChanged,
}
struct Player<'a> {
    root: &'a std::path::Path,
    data: &'a std::path::Path,
    name: &'a str,
    key: &'a Key,
    build: &'a install::Build,
    http: &'a Http,
    notify: &'a Notify,
    client: &'a Client,
    trial: &'a mut install::Trial,
    kept: &'a mut Option<u8>,
    output_restarts: &'a mut OutputRestarts,
}
/// Ends a task when dropped.
struct AbortOnDrop(tokio::task::AbortHandle);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
async fn process(
    player: Player<'_>,
    mut stopped: watch::Receiver<bool>,
    health: &mut Health,
) -> Result<Outcome> {
    let Player {
        root,
        data,
        name,
        key,
        build,
        http,
        notify,
        client,
        trial,
        kept,
        output_restarts,
    } = player;
    for file in ["ws.addr", "ws.port"] {
        let _ = tokio::fs::remove_file(data.join(file)).await;
    }
    let reclaim_builds = root.to_path_buf();
    let reclaim_data = data.to_path_buf();
    let _ = tokio::task::spawn_blocking(move || reclaim(&reclaim_builds, &reclaim_data)).await;
    let mut command = tokio::process::Command::new(build.path(root));
    command
        .args([
            "--device-name",
            name,
            "--api-key",
            &key.value,
            "--ws",
            "127.0.0.1:0",
            "--cache-size",
            "512",
        ])
        .arg("--data-dir")
        .arg(data)
        .arg("--cache-dir")
        .arg(data.join("cache"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    // Soloist currently requires the key in argv. Never log this command or
    // the child's output. See the documented upstream limitation.
    let (mut child, bond) = owned::spawn(command).await.context(
        "Soloist could not start. Check that this operating system supports Spotify's build.",
    )?;
    let trial_ends = tokio::time::Instant::now() + install::TRIAL;
    // Soloist plays to the output that was the default when it started.
    let (mut outputs, _watching_outputs) = watch_default_output();
    keep_output(&data.join("soloist-output.log"), &key.value, &mut child).await;
    let mut cancellation = stopped.clone();
    let work = async {
        let port = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if let Some(exit) = child.try_wait()? {
                    health.code = exit.code();
                    if exit.code() == Some(10) {
                        return Ok(None);
                    }
                    bail!(stopped_message(exit.code(), false));
                }
                if let Ok(text) = tokio::fs::read_to_string(data.join("ws.port")).await
                    && let Ok(port) = text.trim().parse::<u16>()
                    && port != 0
                {
                    let address = tokio::fs::read_to_string(data.join("ws.addr")).await?;
                    ensure!(
                        address.trim() == "127.0.0.1",
                        "Soloist did not bind its API to this computer"
                    );
                    break Ok(Some(port));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .context("Soloist took too long to start. Retry after checking the audio service.")??;
        let Some(port) = port else {
            return Ok(Outcome::Expired);
        };
        let mut socket =
            tokio::time::timeout(Duration::from_secs(5), protocol::connect(port)).await??;
        install::promote(root, build, trial).await?;
        let _ = tokio::fs::remove_file(root.join("pending.json")).await;
        client.listening(Some(port));
        notify(Update::Status(Status::Pairing {
            name: name.into(),
            version: build.version.clone(),
        }));
        let mut idle = false;
        let mut active = true;
        let mut player_idle = false;
        let mut logged_in = false;
        let mut pending = None;
        let mut downloading: Option<tokio::task::JoinHandle<Result<install::Build>>> = None;
        let mut cancel_download = None;
        let mut checked = build.checked;
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        let mut changed = Instant::now() - Duration::from_secs(10);
        let mut changes = tokio::time::interval(Duration::from_millis(400));
        changes.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut pending_change = false;
        let mut pending_queue = false;
        let mut last_reconnect = None;
        let mut proven = false;
        let mut volume = volume::ListeningVolume::default();
        let mut watching = true;
        let mut output_moved = false;
        let mut playing = false;
        loop {
            let mut reconnected = false;
            tokio::select! {
                _ = stopped.changed() => return Ok(Outcome::Stopped),
                exit = child.wait() => {
                    health.code = exit?.code();
                    if health.code == Some(10) { return Ok(Outcome::Expired); }
                    bail!(stopped_message(health.code, true));
                }
                _ = tokio::time::sleep_until(trial_ends), if !proven => {
                    proven = true;
                    prove(root, trial, &build.digest).await;
                }
                seen = outputs.changed(), if watching => match seen {
                    Ok(()) => output_moved = *outputs.borrow_and_update(),
                    Err(_) => watching = false,
                },
                _ = changes.tick(), if pending_change => {
                    changed = Instant::now();
                    pending_change = false;
                    notify(Update::Changed { queue: std::mem::take(&mut pending_queue) });
                }
                _ = tick.tick() => {
                    reconnected |= protocol::send_reconnecting(&mut socket, port, json!({"command":"get_auth_state"})).await?;
                    if logged_in { reconnected |= protocol::send_reconnecting(&mut socket, port, json!({"command":"get_state"})).await?; }
                    let mut current = build.clone();
                    current.checked = checked;
                    if current.due(install::now()) && downloading.is_none() && pending.is_none() {
                        checked = install::now();
                        let root = root.to_owned();
                        let http = http.clone();
                        let task = tokio::spawn(async move { install::download(&root, &http, &|_, _| {}).await });
                        cancel_download = Some(AbortOnDrop(task.abort_handle()));
                        downloading = Some(task);
                    }
                    if downloading.as_ref().is_some_and(|task| task.is_finished()) {
                        let result = downloading.take().expect("finished download").await?;
                        drop(cancel_download.take());
                        match result {
                            Ok(mut next) => {
                                next.checked = checked;
                                if next.digest != build.digest && next.built > build.built && !trial.is_bad(&next.digest) {
                                    install::remember(root, "pending.json", &next).await?;
                                    notify(Update::UpdateReady(next.version.clone()));
                                    pending = Some(next);
                                } else {
                                    let mut same = build.clone(); same.checked = checked;
                                    install::remember(root, "current.json", &same).await?;
                                }
                            }
                            Err(_) => notify(Update::UpdateFailed),
                        }
                    }
                }
                message = protocol::receive_reconnecting(&mut socket, port) => {
                    let message = message?;
                    reconnected |= message.is_none();
                    // A replaced connection has no event; everything below
                    // reads fields that are then simply absent.
                    let message = message.unwrap_or_default();
                    let kind = message["type"].as_str().unwrap_or_default();
                    if let Some(value) = message["is_active"].as_bool() { active = value; client.active(active); }
                    if kind == "auth_state" {
                        let authenticated = message["logged_in"].as_bool().unwrap_or(false);
                        if authenticated != logged_in {
                            logged_in = authenticated;
                            if logged_in { notify(Update::Status(Status::Ready { name: name.into(), version: build.version.clone(), expires: build.built + 90 * install::DAY })); }
                            else { client.bind(None); notify(Update::Status(Status::Pairing { name: name.into(), version: build.version.clone() })); }
                        }
                    }
                    // Pausing retains the queue and context in the live child.
                    // Only an inactive device or an idle player may restart.
                    if matches!(kind, "playback_state" | "playback_changed") {
                        if message["status"] == "idle" { player_idle = true; }
                        else if matches!(message["status"].as_str(), Some("playing" | "buffering" | "paused")) { player_idle = false; }
                        if let Some(status) = message["status"].as_str() { playing = matches!(status, "playing" | "buffering"); }
                        if message["status"] == "playing" && !health.played {
                            health.played = true;
                            if !proven { proven = true; prove(root, trial, &build.digest).await; }
                        }
                    }
                    idle = !active || player_idle;
                    let now = Instant::now();
                    // An ask the last player restarted under is the listener's
                    // level now, so the restore below sends it.
                    if let Some(level) = client.take_stranded_volume() && Some(level) != *kept {
                        *kept = Some(level);
                        notify(Update::Volume(level));
                    }
                    let (send, chosen) = volume.observe(&message, logged_in && active, *kept, client.recent_volume(now), now);
                    if let Some(level) = send {
                        reconnected |= protocol::send_reconnecting(&mut socket, port, json!({"command":"set_volume", "volume":level})).await?;
                    }
                    if let Some(level) = chosen && Some(level) != *kept {
                        *kept = Some(level);
                        notify(Update::Volume(level));
                    }
                    if matches!(kind, "track_changed" | "playback_changed" | "device_changed" | "context_changed" | "options_changed" | "queue_changed" | "position_sync" | "volume_changed") {
                        pending_queue |= matches!(kind, "queue_changed" | "track_changed" | "options_changed");
                        if changed.elapsed() >= Duration::from_millis(400) {
                            changed = Instant::now();
                            pending_change = false;
                            notify(Update::Changed { queue: std::mem::take(&mut pending_queue) });
                        } else { pending_change = true; }
                    }
                }
            }
            if reconnected {
                // Soloist drops this connection as a matter of course while it
                // keeps playing, so it never ends the player. Dropping it again
                // at once only slows the retries.
                log::info!("Reconnected to Soloist's local API");
                if last_reconnect.is_some_and(|at: Instant| at.elapsed() < RECONNECT_PAUSE) {
                    tokio::time::sleep(RECONNECT_PAUSE).await;
                }
                last_reconnect = Some(Instant::now());
                notify(Update::Changed { queue: true });
            }
            if idle && let Some(next) = pending.take() {
                return Ok(Outcome::Update(next));
            }
            // A paused session keeps its place in this player until it plays
            // again or ends; a player that is playing or idle moves now.
            if restarts_for_output(output_moved, playing, idle)
                && output_restarts.allows(Instant::now())
            {
                output_restarts.record(Instant::now());
                log::info!("The default audio output changed; starting Soloist again on it");
                let resume = playing && pause_before_restart(&mut socket, port, PAUSE_WAIT).await;
                notify(Update::OutputMoved { playing: resume });
                return Ok(pending
                    .take()
                    .map_or(Outcome::OutputChanged, Outcome::Update));
            }
        }
    };
    let result = tokio::select! {
        _ = cancellation.changed() => Ok(Outcome::Stopped),
        result = work => result,
    };
    client.listening(None);
    // Always reap our own child before another launch or sign-out cleanup.
    let _ = child.kill().await;
    let _ = child.wait().await;
    bond.release();
    result
}

/// Records that a build works here, so a later crash gets a proven build's
/// extra chance and the build it replaced stays as the fallback.
async fn prove(root: &std::path::Path, trial: &mut install::Trial, digest: &str) {
    if trial.proved(digest) {
        remember_trial(root, trial).await;
    }
}

/// How often the system's default output is read.
const OUTPUT_CHECK: Duration = Duration::from_secs(2);
/// How many readings in a row must agree before the default has moved, so a
/// Bluetooth headset switching profiles or a dock reconnecting is not a move.
const OUTPUT_READINGS: u8 = 2;
/// At most this many starts for a new output in `OUTPUT_RESTART_WINDOW`.
const OUTPUT_RESTART_LIMIT: usize = 3;
const OUTPUT_RESTART_WINDOW: Duration = Duration::from_secs(120);
/// How long a player that is moving waits to hear that it paused.
const PAUSE_WAIT: Duration = Duration::from_secs(2);
/// Then this long for Spotify to take in where it paused.
const PAUSE_SETTLE: Duration = Duration::from_millis(300);

/// The one Soloist websocket, as `protocol` connects it.
type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Follows the system's default output for one running player.
#[derive(Debug, Default)]
struct DefaultOutput {
    /// The default the player started on. Soloist stays there until it
    /// starts again, which follows a new `DefaultOutput`.
    launched: Option<fastframe_audio::DeviceId>,
    /// The default once it has settled: the same reading `OUTPUT_READINGS`
    /// times in a row.
    current: Option<fastframe_audio::DeviceId>,
    /// Another default, and how many readings in a row have shown it.
    candidate: Option<(fastframe_audio::DeviceId, u8)>,
}
impl DefaultOutput {
    /// Takes one reading, [`None`] when there is no default or the list could
    /// not be read. When the settled default changes, returns whether it is
    /// now away from the player's output: a default that comes back to it,
    /// while a move is held back, takes the move back too.
    fn moved(&mut self, reading: Option<fastframe_audio::DeviceId>) -> Option<bool> {
        let Some(id) = reading else {
            self.candidate = None;
            return None;
        };
        if self.launched.is_none() {
            self.launched = Some(id.clone());
            self.current = Some(id);
            return None;
        }
        if self.current.as_ref() == Some(&id) {
            self.candidate = None;
            return None;
        }
        let seen = match &self.candidate {
            Some((candidate, seen)) if *candidate == id => seen.saturating_add(1),
            _ => 1,
        };
        if seen >= OUTPUT_READINGS {
            let moved = self.launched.as_ref() != Some(&id);
            self.current = Some(id);
            self.candidate = None;
            return Some(moved);
        }
        self.candidate = Some((id, seen));
        None
    }
}

/// Starts for a new output, kept across the players of one run, so a default
/// that keeps changing cannot keep restarting Soloist.
#[derive(Debug, Default)]
struct OutputRestarts {
    at: std::collections::VecDeque<Instant>,
    capped: bool,
}
impl OutputRestarts {
    fn allows(&mut self, now: Instant) -> bool {
        while self
            .at
            .front()
            .is_some_and(|at| now.duration_since(*at) >= OUTPUT_RESTART_WINDOW)
        {
            self.at.pop_front();
        }
        if self.at.len() < OUTPUT_RESTART_LIMIT {
            self.capped = false;
            return true;
        }
        if !self.capped {
            self.capped = true;
            log::warn!(
                "The default audio output keeps changing; Soloist stays on its output for now"
            );
        }
        false
    }
    fn record(&mut self, now: Instant) {
        self.at.push_back(now);
    }
}

/// Whether a player whose output moved starts again now. One that is paused
/// keeps its queue and place until it plays again or ends.
fn restarts_for_output(moved: bool, playing: bool, idle: bool) -> bool {
    moved && (playing || idle)
}

/// Reads the default output every `OUTPUT_CHECK` and holds whether it has
/// moved away from the player's output, changed each time that changes.
/// Only Windows is followed; elsewhere the channel just closes.
fn watch_default_output() -> (watch::Receiver<bool>, AbortOnDrop) {
    let (moved, receiver) = watch::channel(false);
    let task = tokio::spawn(async move {
        if !cfg!(windows) {
            return;
        }
        let mut output = DefaultOutput::default();
        let mut check = tokio::time::interval(OUTPUT_CHECK);
        check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            check.tick().await;
            let reading = tokio::task::spawn_blocking(default_output)
                .await
                .ok()
                .flatten();
            if let Some(away) = output.moved(reading)
                && moved.send(away).is_err()
            {
                return;
            }
        }
    });
    (receiver, AbortOnDrop(task.abort_handle()))
}

fn default_output() -> Option<fastframe_audio::DeviceId> {
    #[cfg(windows)]
    {
        fastframe_audio::output_devices()
            .ok()?
            .into_iter()
            .find(|device| device.is_default)
            .map(|device| device.id)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// What Soloist reporting its state after a pause says: [`Some`] `true` when it
/// paused and its session carries on, `false` when the session ended.
fn carries_on_after_pause(message: &serde_json::Value) -> Option<bool> {
    if !matches!(
        message["type"].as_str(),
        Some("playback_state" | "playback_changed")
    ) {
        return None;
    }
    match message["status"].as_str()? {
        "paused" => Some(true),
        "idle" => Some(false),
        _ => None,
    }
}

/// Pauses a playing player before it is stopped, so Spotify keeps the song
/// and its place for the new one. Returns whether playback should carry on:
/// yes unless Soloist says its session ended, even when it does not answer.
async fn pause_before_restart(socket: &mut Socket, port: u16, wait: Duration) -> bool {
    if protocol::send_reconnecting(socket, port, json!({"command":"pause"}))
        .await
        .is_err()
    {
        return true;
    }
    let carries_on = tokio::time::timeout(wait, async {
        loop {
            match protocol::receive_reconnecting(socket, port).await {
                Ok(Some(message)) => {
                    if let Some(answer) = carries_on_after_pause(&message) {
                        return answer;
                    }
                }
                Ok(None) => {}
                Err(_) => return true,
            }
        }
    })
    .await
    .unwrap_or(true);
    if carries_on {
        tokio::time::sleep(PAUSE_SETTLE).await;
    }
    carries_on
}

/// A connection dropped again this soon waits this long before the next try.
const RECONNECT_PAUSE: Duration = Duration::from_secs(1);
/// How many times in a row a player that stopped is started again.
const RESTART_LIMIT: u32 = 3;
const RESTART_DELAY: Duration = Duration::from_secs(2);
/// A run this long was working, so a stop after it starts the count afresh.
const HEALTHY_RUN: Duration = Duration::from_secs(60);
const OUTPUT_LIMIT: usize = 1 << 20;

/// Soloist's own account of why it stopped goes to a file beside its data, with
/// the key removed. Each start replaces the file, and a long run stops at
/// `OUTPUT_LIMIT`, so what led to an early exit is what stays.
async fn keep_output(path: &std::path::Path, key: &str, child: &mut tokio::process::Child) {
    let Ok(file) = tokio::fs::File::create(path).await else {
        return;
    };
    let file = Arc::new(tokio::sync::Mutex::new((file, 0)));
    if let Some(stdout) = child.stdout.take() {
        tokio::spawn(copy_output(stdout, key.to_owned(), file.clone()));
    }
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(copy_output(stderr, key.to_owned(), file));
    }
}

/// Drains one of the child's streams to the end, as a full pipe would stall it.
async fn copy_output(
    stream: impl tokio::io::AsyncRead + Unpin,
    key: String,
    file: Arc<tokio::sync::Mutex<(tokio::fs::File, usize)>>,
) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let mut lines = tokio::io::BufReader::new(stream).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let line = format!("{}\n", line.replace(&key, "<key>"));
        let mut file = file.lock().await;
        if file.1 + line.len() <= OUTPUT_LIMIT {
            file.1 += line.len();
            let _ = file.0.write_all(line.as_bytes()).await;
            let _ = file.0.flush().await;
        }
    }
}

/// Stops a Soloist an earlier run left behind, for example after Encore was
/// force-closed. It still holds the data folder's lock, so a new player would
/// exit before it is ready. Only a process started from our own builds is
/// stopped, because the recorded id may now belong to another program.
fn reclaim(builds: &std::path::Path, data: &std::path::Path) {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let Some(pid) = std::fs::read_to_string(data.join("soloist.pid"))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .map(Pid::from_u32)
    else {
        return;
    };
    let Ok(builds) = builds.canonicalize() else {
        return;
    };
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let Some(process) = system.process(pid) else {
        return;
    };
    let ours = process
        .exe()
        .and_then(|exe| exe.canonicalize().ok())
        .is_some_and(|exe| exe.starts_with(&builds));
    if !ours || !process.kill() {
        return;
    }
    log::info!("Stopped a Soloist left running by an earlier run");
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if owned::exited(&mut system, pid) || Instant::now() >= deadline {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys_are_account_scoped_and_reject_control_characters() {
        assert!(
            Key {
                account: "a".into(),
                value: "dummy-key".into()
            }
            .valid()
        );
        assert!(
            !Key {
                account: "".into(),
                value: "dummy-key".into()
            }
            .valid()
        );
        assert!(
            !Key {
                account: "a".into(),
                value: "key\n--pair".into()
            }
            .valid()
        );
    }
    #[test]
    fn a_crash_before_ready_counts_as_early() {
        let moment = Duration::from_secs(1);
        // Windows reports an access violation as this negative code.
        assert_eq!(ACCESS_VIOLATION, -1_073_741_819);
        assert!(early(Some(ACCESS_VIOLATION), false, moment));
        assert!(early(Some(1), false, moment));
        // Killed after timing out or losing its API.
        assert!(early(None, false, moment));
        // A clean stop or an expired build is not the build's fault.
        assert!(!early(Some(0), false, moment));
        assert!(!early(Some(10), false, moment));
        // Neither is a stop after it played or outlasted its trial.
        assert!(!early(Some(ACCESS_VIOLATION), true, moment));
        assert!(!early(Some(ACCESS_VIOLATION), false, install::TRIAL));
        assert!(stopped_message(Some(ACCESS_VIOLATION), false).starts_with("Soloist crashed"));
        assert!(stopped_message(Some(1), false).contains("before it was ready"));
    }
    fn output(name: &str) -> Option<fastframe_audio::DeviceId> {
        Some(fastframe_audio::DeviceId::new(name))
    }
    #[test]
    fn the_default_output_moves_after_two_readings_in_a_row() {
        let mut default = DefaultOutput::default();
        assert_eq!(default.moved(output("speakers")), None);
        assert_eq!(default.moved(output("speakers")), None);
        assert_eq!(default.moved(output("headphones")), None);
        assert_eq!(default.moved(output("headphones")), Some(true));
        // Said once; the player stays on the speakers until it starts again.
        assert_eq!(default.moved(output("headphones")), None);
        assert_eq!(default.launched, output("speakers"));
        assert_eq!(default.current, output("headphones"));
    }
    #[test]
    fn the_first_default_seen_is_the_one_the_player_started_on() {
        let mut default = DefaultOutput::default();
        assert_eq!(default.moved(None), None);
        assert_eq!(default.moved(output("dock")), None);
        assert_eq!(default.launched, output("dock"));
        assert_eq!(default.moved(output("dock")), None);
    }
    #[test]
    fn no_default_or_a_failed_listing_is_never_a_move() {
        let mut default = DefaultOutput::default();
        default.moved(output("speakers"));
        assert_eq!(default.moved(output("headphones")), None);
        // A gap in between starts the count again.
        assert_eq!(default.moved(None), None);
        assert_eq!(default.moved(output("headphones")), None);
        for _ in 0..5 {
            assert_eq!(default.moved(None), None);
        }
        assert_eq!(default.launched, output("speakers"));
    }
    #[test]
    fn a_default_that_flaps_back_is_not_a_move() {
        let mut default = DefaultOutput::default();
        default.moved(output("speakers"));
        // A Bluetooth headset switching profiles, or a dock reconnecting.
        for _ in 0..4 {
            assert_eq!(default.moved(output("headset-hands-free")), None);
            assert_eq!(default.moved(output("speakers")), None);
        }
        // Two different devices in a row are not the same reading twice.
        assert_eq!(default.moved(output("headset-stereo")), None);
        assert_eq!(default.moved(output("headset-hands-free")), None);
        assert_eq!(default.moved(output("headset-hands-free")), Some(true));
    }
    /// A paused or capped player holds its move back. A default that comes
    /// back to the player's output meanwhile takes the move back, so playing
    /// again does not restart Soloist onto the output it is already on.
    #[test]
    fn a_default_that_comes_back_to_the_player_s_output_takes_the_move_back() {
        let mut default = DefaultOutput::default();
        let mut moved = false;
        let mut read = |default: &mut DefaultOutput, id| {
            if let Some(away) = default.moved(output(id)) {
                moved = away;
            }
            moved
        };
        read(&mut default, "speakers");
        read(&mut default, "headphones");
        assert!(read(&mut default, "headphones"));
        // Another move away still leaves the player's output behind.
        read(&mut default, "dock");
        assert!(read(&mut default, "dock"));
        read(&mut default, "speakers");
        assert!(!read(&mut default, "speakers"), "back where it plays");
        assert_eq!(default.launched, output("speakers"));
        // And away again is a move again.
        read(&mut default, "headphones");
        assert!(read(&mut default, "headphones"));
    }
    #[test]
    fn only_a_playing_or_idle_player_restarts_for_a_new_output() {
        // (moved, playing, idle)
        assert!(restarts_for_output(true, true, false));
        assert!(restarts_for_output(true, false, true));
        assert!(restarts_for_output(true, true, true));
        // Paused: it keeps its place until it plays again or ends.
        assert!(!restarts_for_output(true, false, false));
        assert!(!restarts_for_output(false, true, false));
        assert!(!restarts_for_output(false, false, true));
    }
    #[test]
    fn a_default_that_keeps_changing_restarts_soloist_three_times_in_two_minutes() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut restarts = OutputRestarts::default();
        for second in [0, 10, 20] {
            assert!(restarts.allows(at(second)));
            restarts.record(at(second));
        }
        assert!(!restarts.allows(at(30)));
        assert!(!restarts.allows(at(119)));
        // The first start has left the window.
        assert!(restarts.allows(at(120)));
        restarts.record(at(120));
        assert!(!restarts.allows(at(125)));
    }
    #[test]
    fn a_pause_says_whether_the_session_carries_on() {
        assert_eq!(
            carries_on_after_pause(&json!({"type":"playback_changed","status":"paused"})),
            Some(true)
        );
        assert_eq!(
            carries_on_after_pause(&json!({"type":"playback_state","status":"idle"})),
            Some(false)
        );
        assert_eq!(
            carries_on_after_pause(&json!({"type":"playback_changed","status":"playing"})),
            None
        );
        assert_eq!(
            carries_on_after_pause(&json!({"type":"command_result","command":"pause"})),
            None
        );
        assert_eq!(carries_on_after_pause(&serde_json::Value::Null), None);
    }
    #[tokio::test]
    async fn a_player_leaving_its_output_pauses_first() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        // Soloist's answer, and whether playback carries on after the restart.
        for (answer, carries_on) in [(Some("paused"), true), (Some("idle"), false), (None, true)] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                let command = socket.next().await.unwrap().unwrap();
                let command: serde_json::Value =
                    serde_json::from_str(command.to_text().unwrap()).unwrap();
                assert_eq!(command["command"], "pause");
                if let Some(status) = answer {
                    for event in [
                        json!({"type":"command_result","command":"pause"}),
                        json!({"type":"playback_changed","status":status}),
                    ] {
                        socket
                            .send(Message::Text(event.to_string().into()))
                            .await
                            .unwrap();
                    }
                }
                // Held open until the player has its answer.
                let _ = socket.next().await;
            });
            let mut socket = protocol::connect(port).await.unwrap();
            assert_eq!(
                pause_before_restart(&mut socket, port, Duration::from_millis(300)).await,
                carries_on,
                "{answer:?}"
            );
            drop(socket);
            server.await.unwrap();
        }
    }
    /// Explicit live smoke test, never run by normal tests or CI. The caller
    /// provides a personal key via a secret manager. No playback is started.
    #[tokio::test]
    #[ignore = "downloads and starts Spotify Soloist; requires SOLOIST_QA_KEY from a secret manager"]
    async fn native_start_and_stop() {
        let value = std::env::var("SOLOIST_QA_KEY").expect("SOLOIST_QA_KEY is required");
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("soloist-smoke-{}", rand::random::<u64>()));
        let dirs = AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        };
        let store = crate::credentials::Store::in_memory(dirs.clone());
        let (events, mut receive) = tokio::sync::mpsc::unbounded_channel();
        let handle = Handle::start(
            dirs,
            "native-smoke-test".into(),
            Some(value),
            store.lease(crate::credentials::Slot::Soloist),
            Http::default(),
            Arc::new(move |event| {
                let _ = events.send(event);
            }),
            None,
        );
        let result = tokio::time::timeout(Duration::from_secs(120), async {
            while let Some(event) = receive.recv().await {
                match event {
                    Update::Status(Status::Pairing { version, .. }) => {
                        println!("Official Soloist {version} started and exposed its loopback API");
                        return Ok(());
                    }
                    Update::Status(Status::Failed(error)) => return Err(error),
                    _ => {}
                }
            }
            Err("Soloist ended without a setup status".into())
        })
        .await;
        handle.stop().await;
        tokio::fs::remove_dir_all(root).await.unwrap();
        assert!(
            matches!(&result, Ok(Ok(()))),
            "Live smoke test failed: {result:?}"
        );
    }
}
