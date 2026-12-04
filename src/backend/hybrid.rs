//! Runtime adapters only. The authoritative order lives in App's HybridQueue.
use super::*;
use crate::player::{HybridEvent, LoadSpec, PlaybackTag, RepeatMode};
use crate::soundcloud::{api::Client, engine as sc, models as wire};
use std::collections::HashMap;

fn soundcloud_playlist_access(track: &Track) -> Option<(String, String)> {
    let album = track.album.as_ref()?;
    crate::soundcloud::playlist_id(&album.uri)?;
    Some((album.uri.clone(), album.external_urls.spotify.clone()?))
}

#[derive(Clone, Debug)]
pub enum HybridCommand {
    Claim,
    Load {
        tag: PlaybackTag,
        track: Box<Track>,
        position_ms: u32,
        play: bool,
    },
    Preload {
        tag: PlaybackTag,
        track: Box<Track>,
    },
    /// Resolve only the link of the queued song after the next one, so a
    /// second skip is as fast as the first. Never hands a stream to the engine.
    PreloadAhead {
        tag: PlaybackTag,
        track: Box<Track>,
    },
    Playing {
        tag: PlaybackTag,
        playing: bool,
        sequence: u64,
    },
    Seek {
        tag: PlaybackTag,
        position_ms: u32,
    },
    Stop,
    /// An explicit Spotify replacement may proceed only after OutputReleased.
    Release,
    Resolve {
        generation: u64,
        uri: String,
    },
}

pub(super) struct HybridRuntime {
    pub(super) account: crate::soundcloud::account::Account,
    /// Always present: built with the worker, so no SoundCloud path can find
    /// it missing. `init_soundcloud` swaps in the saved public client ID and
    /// `install_soundcloud_account` the signed-in token.
    client: Client,
    pub(super) account_generation: u64,
    pub(super) account_request: u64,
    active_account_request: u64,
    account_lease: Option<crate::credentials::Lease>,
    pub(super) engine: Option<sc::Engine>,
    tag: Option<PlaybackTag>,
    track: Option<Track>,
    position_ms: u32,
    playing: bool,
    pub(super) owned: bool,
    waiting_for_engine: bool,
    claimed: bool,
    pub(super) releasing: bool,
    pending: Option<HybridCommand>,
    pub(super) player_waiting: Vec<PlayerCommand>,
    owner_generation: u64,
    player_waiting_generation: u64,
    streams: HashMap<String, sc::Stream>,
    preload_uri: Option<String>,
    pub(super) restart_pending: bool,
    pub(super) shutdown_pending: bool,
    pub(super) signout_pending: bool,
    pub(super) youtube_load: Option<tokio::task::AbortHandle>,
    pub(super) youtube_preload: Option<tokio::task::AbortHandle>,
    /// Resolution of only the link of the song after the queued next one.
    pub(super) youtube_ahead: Option<tokio::task::AbortHandle>,
    /// The queue row whose after-next link is being found, so the same row
    /// is not asked for twice.
    pub(super) ahead_uri: Option<String>,
    pub(super) youtube_context: Option<tokio::task::AbortHandle>,
    pub(super) youtube_tracks: HashMap<String, tokio::task::AbortHandle>,
    /// Audio links found this session, shared by everything that plays.
    pub(super) youtube_links: Arc<crate::youtube::Links>,
    pub(super) remote_running: bool,
    pub(super) remote_signin: super::remote::Signin,
    pub(super) artist_links: Arc<tokio::sync::Mutex<Option<crate::artist_sources::Links>>>,
    pub(super) youtube_warming: Arc<std::sync::atomic::AtomicUsize>,
    soundcloud_load: Option<tokio::task::AbortHandle>,
    soundcloud_preload: Option<tokio::task::AbortHandle>,
    catalogue_context: Option<tokio::task::AbortHandle>,
}

impl HybridRuntime {
    pub(super) fn new(client: Client) -> Self {
        Self {
            account: Default::default(),
            client,
            account_generation: Default::default(),
            account_request: Default::default(),
            active_account_request: Default::default(),
            account_lease: Default::default(),
            engine: Default::default(),
            tag: Default::default(),
            track: Default::default(),
            position_ms: Default::default(),
            playing: Default::default(),
            owned: Default::default(),
            waiting_for_engine: Default::default(),
            claimed: Default::default(),
            releasing: Default::default(),
            pending: Default::default(),
            player_waiting: Default::default(),
            owner_generation: Default::default(),
            player_waiting_generation: Default::default(),
            streams: Default::default(),
            preload_uri: Default::default(),
            restart_pending: Default::default(),
            shutdown_pending: Default::default(),
            signout_pending: Default::default(),
            youtube_load: Default::default(),
            youtube_preload: Default::default(),
            youtube_ahead: Default::default(),
            ahead_uri: Default::default(),
            youtube_context: Default::default(),
            youtube_tracks: Default::default(),
            youtube_links: Default::default(),
            remote_running: Default::default(),
            remote_signin: Default::default(),
            artist_links: Default::default(),
            youtube_warming: Default::default(),
            soundcloud_load: Default::default(),
            soundcloud_preload: Default::default(),
            catalogue_context: Default::default(),
        }
    }
}

impl Worker {
    pub(super) fn fail_waiting_hybrid(&mut self) {
        if !std::mem::take(&mut self.hybrid.waiting_for_engine) {
            return;
        }
        if let Some(tag) = self.hybrid.tag.take() {
            self.hybrid.playing = false;
            if self.hybrid.claimed {
                self.release_soundcloud();
            }
            self.emit(Event::Hybrid {
                tag,
                event: HybridEvent::Failed(crate::player::LOCAL_PLAYBACK_UNAVAILABLE.into()),
            });
        }
    }

    /// Catalogue adapters clone this handle to share discovery, cooldown and
    /// account scope with playback instead of constructing another client.
    ///
    /// Never `None`; the `Option` stays so optional-source callers keep
    /// their shape. Code that needs the client uses [`Self::soundcloud`].
    pub(super) fn soundcloud_client(&self) -> Option<Client> {
        Some(self.soundcloud())
    }

    pub(super) fn soundcloud(&self) -> Client {
        self.hybrid.client.clone()
    }

    pub(super) fn init_soundcloud(&mut self) {
        // Worker construction and this small cache read run on the backend.
        let saved = std::fs::read_to_string(self.dirs.state.join("soundcloud-client.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<String>(&s).ok());
        self.hybrid.client = Client::new(self.http.clone(), saved, None);
    }

    pub(super) fn connect_soundcloud(
        &mut self,
        input: crate::soundcloud::connect::Input,
        request: u64,
    ) {
        self.hybrid.account_request = request;
        use crate::soundcloud::{
            account::{Account, Connection},
            connect::Input,
        };
        let connection = Connection::begin(&self.credentials);
        let client = self.soundcloud();
        let commands = self.commands.clone();
        let events = self.events.clone();
        let waker = self.waker.clone();
        tokio::spawn(async move {
            let result = match input {
                Input::Profile(input) => {
                    connection
                        .connect_profile(&client, &input)
                        .await
                        .map(|connected| {
                            if let Some(warning) = connected.cleanup_warning {
                                let _ = events.send(Event::Error(warning.to_string()));
                                waker.wake();
                            }
                            Account::Profile(connected.user)
                        })
                }
                Input::Session(token) => connection.connect_session(&client, token).await,
            };
            let _ = commands.send(Command::SoundCloudAccountRestored {
                connection,
                result,
                request,
            });
        });
    }

    pub(super) fn disconnect_soundcloud(&mut self, request: u64) {
        let mut account = crate::soundcloud::account::Account::Disconnected;
        let clear = account.sign_out(&self.credentials);
        let lease = self.credentials.lease(CredentialSlot::SoundCloud);
        self.set_soundcloud_account(account, request);
        let events = self.events.clone();
        let waker = self.waker.clone();
        tokio::spawn(async move {
            if clear.await.is_err() && lease.current() {
                let _ = events.send(Event::Error(
                    "Could not remove the protected SoundCloud session. Disconnect again to retry."
                        .into(),
                ));
                waker.wake();
            }
        });
    }

    pub(super) fn restore_soundcloud_account(&self) {
        let connection = crate::soundcloud::account::Connection::begin(&self.credentials);
        let path = self.dirs.soundcloud_account_file();
        let client = self.soundcloud();
        let commands = self.commands.clone();
        tokio::spawn(async move {
            let state =
                tokio::task::spawn_blocking(move || crate::soundcloud::account::State::load(&path))
                    .await;
            if let Ok(Ok(state)) = state {
                let result = connection.restore(&state, &client).await;
                if connection.current() {
                    let _ = commands.send(Command::SoundCloudAccountRestored {
                        connection,
                        result,
                        request: 0,
                    });
                }
            }
        });
    }

    pub(super) fn set_soundcloud_account(
        &mut self,
        account: crate::soundcloud::account::Account,
        request: u64,
    ) {
        self.hybrid.account_request = request;
        self.install_soundcloud_account(account.clone(), request);
        self.emit(Event::SoundCloudAccount { account, request });
    }

    // Cancel can race a completed verification whose event has not reached
    // the UI. Restore the account the UI kept showing, including its secret.
    pub(super) fn cancel_soundcloud_connect(
        &mut self,
        account: crate::soundcloud::account::Account,
        request: u64,
    ) {
        self.hybrid.account_request = request;
        self.credentials
            .invalidate(crate::credentials::Slot::SoundCloud);
        let lease = self.credentials.lease(crate::credentials::Slot::SoundCloud);
        if self.hybrid.account != account {
            self.install_soundcloud_account(account.clone(), self.hybrid.active_account_request);
        }
        self.hybrid.account_lease = Some(lease.clone());
        let events = self.events.clone();
        let waker = self.waker.clone();
        tokio::spawn(async move {
            let result = if let Some(token) = account.token() {
                lease.save_secret(token.expose().as_bytes().to_vec()).await
            } else {
                lease.clear_secret(true).await
            };
            if result.is_err() && lease.current() {
                let _ = events.send(Event::Error(
                    "Could not restore the previous protected SoundCloud session. Connect again."
                        .into(),
                ));
                waker.wake();
            }
        });
    }

    pub(super) fn install_soundcloud_account(
        &mut self,
        account: crate::soundcloud::account::Account,
        request: u64,
    ) {
        self.hybrid.cancel_soundcloud_work();
        self.track_details.clear();
        let scope = |account: &crate::soundcloud::account::Account| {
            account
                .user()
                .map(|user| (user.user_id, account.token().is_some()))
        };
        // Initial request-zero restoration is the same saved account, not an
        // account switch. Token refresh/name changes and engine restarts keep
        // its measurements. Explicit disconnect also retries failed deletion.
        let initial_restore = self.hybrid.account_generation == 0 && request == 0;
        if !initial_restore && scope(&self.hybrid.account) != scope(&account)
            || request != 0 && matches!(account, crate::soundcloud::account::Account::Disconnected)
        {
            self.invalidate_loudness_cache();
        }
        self.hybrid.active_account_request = request;
        self.hybrid.account_lease = Some(self.credentials.lease(CredentialSlot::SoundCloud));
        let id = self.hybrid.client.client_id();
        self.hybrid.client.revoke();
        let generation = self.hybrid.account_generation.wrapping_add(1);
        let commands = self.commands.clone();
        self.hybrid.client = Client::new(
            self.http.clone(),
            id,
            account.token().map(|s| s.expose().to_owned()),
        )
        .on_session_expired(move || {
            let _ = commands.send(Command::SoundCloudSessionExpired(generation));
        });
        self.hybrid.account_generation = generation;
        self.hybrid.streams.clear();
        self.hybrid.preload_uri = None;
        if let Some(engine) = &self.hybrid.engine {
            engine.command(sc::Command::ClearPreload);
        }
        self.hybrid.account = account;
        if let Some(tag) = self.hybrid.tag
            && self
                .hybrid
                .track
                .as_ref()
                .is_some_and(|track| crate::soundcloud::is_track_uri(&track.uri))
        {
            // Account changes discard in-flight stream resolutions too. Retry
            // the current load or URL refresh at the UI's current position.
            self.emit(Event::Hybrid {
                tag,
                event: HybridEvent::Interrupted,
            });
        }
    }

    pub(super) fn expire_soundcloud_session(&mut self, generation: u64) {
        use crate::soundcloud::account::Account;
        if generation != self.hybrid.account_generation {
            return;
        }
        let Account::Session { user, .. } = &self.hybrid.account else {
            return;
        };
        let public_account = Account::Profile(user.clone());
        if let Some(lease) = self
            .hybrid
            .account_lease
            .as_ref()
            .filter(|lease| lease.current())
            .cloned()
        {
            let clear = lease.clear_secret(true);
            let events = self.events.clone();
            let waker = self.waker.clone();
            tokio::spawn(async move {
                if clear.await.is_err() && lease.current() {
                    let _ = events.send(Event::Error("Could not remove the expired protected SoundCloud session. Disconnect SoundCloud to retry.".into()));
                    waker.wake();
                }
            });
        }
        // Expiry is an account boundary too. A successful private response
        // already in flight must not repopulate the queue or stream cache.
        self.install_soundcloud_account(public_account, self.hybrid.active_account_request);
        self.emit(Event::SoundCloudSessionExpired {
            request: self.hybrid.active_account_request,
        });
    }

    pub(super) async fn hybrid_command(&mut self, command: HybridCommand) {
        match command {
            HybridCommand::Claim => {
                // Also enforce output ownership for restored queues and runtime
                // callers, independently of the UI's explicit handoff.
                if self.soloist.is_some() {
                    self.stop_soloist().await;
                    self.emit(Event::Soloist(crate::soloist::Update::Status(
                        crate::soloist::Status::Off,
                    )));
                }
                log::info!(
                    "Playback ownership: hybrid; local_engine_ready={}",
                    self.engine.is_some()
                );
                self.hybrid.new_owner_intent();
                self.hybrid.owned = true;
                self.hybrid.tag = None;
                self.hybrid.pending = None;
                self.resume = None;
                self.resume_verify = None;
                if self.hybrid.claimed {
                    self.release_soundcloud();
                } else if let Some(engine) = &self.engine
                    && let Err(error) = engine.stop_for_handoff().await
                {
                    self.emit(Event::Error(error.to_string()));
                }
            }
            HybridCommand::Resolve { generation, uri } => {
                self.resolve_hybrid_context(generation, uri);
            }
            HybridCommand::Load {
                tag,
                track,
                position_ms,
                play,
            } => {
                log::debug!(
                    "Playback timing: backend received hybrid Load after {} ms",
                    crate::player::clicked_ago_ms()
                );
                self.hybrid.preload_uri = None;
                self.hybrid.new_owner_intent();
                self.hybrid.owned = true;
                self.hybrid.tag = Some(tag);
                self.hybrid.track = Some(*track.clone());
                self.hybrid.position_ms = position_ms;
                self.hybrid.playing = play;
                self.resume = None;
                self.resume_verify = None;
                log::info!(
                    "Hybrid playback: load source={} generation={} play={play} position_ms={position_ms} local_engine_ready={}",
                    if crate::youtube::is_track_uri(&track.uri) {
                        "youtube"
                    } else if crate::soundcloud::is_track_uri(&track.uri) {
                        "soundcloud"
                    } else if crate::shared_songs::is_song(&track.uri) {
                        "shared"
                    } else {
                        "spotify"
                    },
                    tag.generation,
                    self.engine.is_some(),
                );
                // Only the newest intent survives a handoff in flight.
                if self.hybrid.releasing {
                    self.hybrid.pending = Some(HybridCommand::Load {
                        tag,
                        track,
                        position_ms,
                        play,
                    });
                    return;
                }
                if self.engine.is_none() {
                    if self.engine_busy {
                        // Connection/initial indexing is in flight. Ready
                        // emits Interrupted for this tag to load the latest
                        // selection and transport intent on the new engine.
                        log::info!("Hybrid playback: waiting for local decoder initialization");
                        self.hybrid.waiting_for_engine = true;
                        return;
                    }
                    self.hybrid.playing = false;
                    self.hybrid.tag = None;
                    self.hybrid.preload_uri = None;
                    if self.hybrid.claimed {
                        self.release_soundcloud();
                    }
                    self.emit(Event::Hybrid {
                        tag,
                        event: HybridEvent::Failed(
                            crate::player::LOCAL_PLAYBACK_UNAVAILABLE.into(),
                        ),
                    });
                    return;
                }
                if !crate::youtube::is_external(&track.uri) {
                    if self.hybrid.claimed {
                        self.hybrid.pending = Some(HybridCommand::Load {
                            tag,
                            track,
                            position_ms,
                            play,
                        });
                        self.release_soundcloud();
                        return;
                    }
                    if let Some(engine) = &self.engine {
                        let spec = LoadSpec {
                            uris: vec![track.uri],
                            offset_index: Some(0),
                            position_ms,
                            play,
                            shuffle: Some(false),
                            repeat: Some(RepeatMode::Off),
                            autoplay: false,
                            ..LoadSpec::default()
                        };
                        if let Err(error) =
                            engine.hybrid_load(tag, spec, self.engine_notify()).await
                        {
                            self.emit(Event::Hybrid {
                                tag,
                                event: HybridEvent::Failed(error.to_string()),
                            });
                        }
                    } else {
                        self.emit(Event::Hybrid {
                            tag,
                            event: HybridEvent::Failed(
                                crate::player::LOCAL_PLAYBACK_UNAVAILABLE.into(),
                            ),
                        });
                    }
                } else if let Some(stream) = self
                    .hybrid
                    .streams
                    .get(&track.uri)
                    .filter(|stream| !crate::youtube::url_expired(&stream.url))
                    .cloned()
                {
                    self.load_soundcloud(tag, stream).await;
                } else {
                    let playlist_access = soundcloud_playlist_access(&track);
                    self.resolve_soundcloud_stream(
                        tag,
                        track.uri,
                        track.external_urls.spotify,
                        playlist_access,
                        false,
                        None,
                    );
                }
            }
            HybridCommand::Preload { tag, track } => {
                if self.hybrid.tag != Some(tag) || self.engine.is_none() || !self.hybrid.playing {
                    return;
                }
                if self.hybrid.preload_uri.as_ref() == Some(&track.uri) {
                    return;
                }
                if let Some(task) = self.hybrid.youtube_preload.take() {
                    task.abort();
                }
                if let Some(task) = self.hybrid.soundcloud_preload.take() {
                    task.abort();
                }
                self.hybrid.preload_uri = Some(track.uri.clone());
                if crate::youtube::is_external(&track.uri) {
                    if let Some(stream) = self
                        .hybrid
                        .streams
                        .get(&track.uri)
                        .filter(|stream| !crate::youtube::url_expired(&stream.url))
                        .cloned()
                    {
                        if let Some(engine) = &self.hybrid.engine {
                            engine.command(sc::Command::Preload(stream));
                        }
                    } else {
                        let playlist_access = soundcloud_playlist_access(&track);
                        self.resolve_soundcloud_stream(
                            tag,
                            track.uri,
                            track.external_urls.spotify,
                            playlist_access,
                            true,
                            None,
                        );
                    }
                } else if let Some(engine) = &self.engine {
                    let _ = engine.preload(&track.uri);
                }
            }
            HybridCommand::PreloadAhead { tag, track } => {
                // Whose link is wanted: the row after the preloaded next one.
                // Only the session's in-memory link cache keeps the answer; a
                // superseded or late result is discarded, like any other
                // overwritten lookahead, instead of handed to the engine.
                if self.hybrid.tag != Some(tag) || !self.hybrid.playing {
                    return;
                }
                if self.hybrid.ahead_uri.as_ref() == Some(&track.uri) {
                    return;
                }
                self.hybrid.ahead_uri = Some(track.uri.clone());
                self.resolve_youtube_stream(
                    tag,
                    track.uri,
                    super::youtube::StreamSlot::After,
                    None,
                );
            }
            HybridCommand::Playing {
                tag,
                playing,
                sequence,
            } => {
                if self.hybrid.tag != Some(tag) {
                    return;
                }
                self.hybrid.playing = playing;
                if !playing {
                    for task in [
                        &mut self.hybrid.soundcloud_preload,
                        &mut self.hybrid.youtube_preload,
                        &mut self.hybrid.youtube_ahead,
                    ] {
                        if let Some(task) = task.take() {
                            task.abort();
                        }
                    }
                    // The app reissues the upcoming row on Play. Forget this
                    // request so its cancelled/queued reply cannot refill it.
                    self.hybrid.preload_uri = None;
                    self.hybrid.ahead_uri = None;
                }
                if let Some(HybridCommand::Load { play, .. }) = &mut self.hybrid.pending {
                    *play = playing;
                }
                if self.hybrid.claimed {
                    if let Some(engine) = &self.hybrid.engine {
                        engine.command(if playing {
                            sc::Command::Play
                        } else {
                            sc::Command::Pause
                        });
                    }
                } else if self
                    .hybrid
                    .track
                    .as_ref()
                    .is_some_and(|t| !crate::youtube::is_external(&t.uri))
                    && let Some(engine) = &self.engine
                {
                    engine.hybrid_transport(playing);
                }
                self.emit(Event::Hybrid {
                    tag,
                    event: HybridEvent::PlayingAcknowledged { sequence },
                });
            }
            HybridCommand::Seek { tag, position_ms } => {
                if self.hybrid.tag != Some(tag) {
                    return;
                }
                self.hybrid.position_ms = position_ms;
                if let Some(HybridCommand::Load {
                    position_ms: pending,
                    ..
                }) = &mut self.hybrid.pending
                {
                    *pending = position_ms;
                }
                if self.hybrid.claimed {
                    if let Some(engine) = &self.hybrid.engine {
                        engine.command(sc::Command::Seek(position_ms));
                    }
                } else if self
                    .hybrid
                    .track
                    .as_ref()
                    .is_some_and(|t| !crate::youtube::is_external(&t.uri))
                    && let Some(engine) = &self.engine
                {
                    engine.hybrid_seek(position_ms);
                }
            }
            command @ (HybridCommand::Stop | HybridCommand::Release) => {
                let release = matches!(command, HybridCommand::Release);
                if release {
                    self.cancel_youtube();
                    self.hybrid.cancel_soundcloud_work();
                }
                // Stop also represents waiting for an unresolved context after
                // Next exhausts the known manual rows. Its catalogue request
                // must survive until it can supply the remaining queue.
                self.hybrid.new_owner_intent();
                log::info!(
                    "Playback ownership: {}",
                    if release {
                        "Spotify Connect"
                    } else {
                        "hybrid stopped"
                    }
                );
                self.hybrid.tag = None;
                self.hybrid.pending = None;
                self.hybrid.playing = false;
                self.hybrid.owned = !release;
                if self.hybrid.claimed {
                    self.release_soundcloud();
                } else if let Some(engine) = &self.engine {
                    let _ = engine.stop_for_handoff().await;
                }
            }
        }
    }

    pub(super) fn release_soundcloud(&mut self) {
        if !self.hybrid.releasing {
            self.hybrid.releasing = true;
            if let Some(engine) = &self.hybrid.engine {
                engine.command(sc::Command::Stop);
            }
        }
    }

    async fn load_soundcloud(&mut self, tag: PlaybackTag, stream: sc::Stream) {
        if self.hybrid.tag != Some(tag) {
            return;
        }
        let result = async {
            let spotify = self
                .engine
                .as_ref()
                .ok_or_else(|| crate::player::LOCAL_PLAYBACK_UNAVAILABLE.to_owned())?;
            if !self.hybrid.claimed {
                spotify
                    .stop_for_handoff()
                    .await
                    .map_err(|e| e.to_string())?;
            }
            if self.hybrid.engine.is_none() {
                let output = spotify.external_output().ok_or_else(|| {
                    "The audio output is not ready. Try playing again.".to_owned()
                })?;
                let commands = self.commands.clone();
                let notify: sc::Notify = Arc::new(move |event| {
                    let _ = commands.send(Command::SoundCloudEngine(event));
                });
                self.hybrid.engine = Some(
                    sc::Engine::new(
                        tokio::runtime::Handle::current(),
                        self.http.clone(),
                        output,
                        notify,
                    )
                    .map_err(|e| e.to_string())?,
                );
            }
            self.hybrid.claimed = true;
            log::info!(
                "SoundCloud playback: loading shared output generation={} protocol={:?}",
                tag.generation,
                stream.protocol
            );
            self.hybrid
                .engine
                .as_ref()
                .unwrap()
                .command(sc::Command::Tagged {
                    tag,
                    command: Box::new(sc::Command::Load {
                        stream,
                        start_position_ms: self.hybrid.position_ms,
                        autoplay: self.hybrid.playing,
                    }),
                });
            if let Some(stream) = self
                .hybrid
                .preload_uri
                .as_ref()
                .and_then(|uri| self.hybrid.streams.get(uri))
                .cloned()
            {
                self.hybrid
                    .engine
                    .as_ref()
                    .unwrap()
                    .command(sc::Command::Preload(stream));
            }
            Ok::<_, String>(())
        }
        .await;
        if let Err(error) = result {
            self.emit(Event::Hybrid {
                tag,
                event: HybridEvent::Failed(error),
            });
        }
    }

    /// Asks the group service where a shared song is, then plays it like any stream.
    fn resolve_shared_song(
        &mut self,
        tag: PlaybackTag,
        uri: String,
        preload: bool,
        refresh: Option<u64>,
    ) {
        let credentials = self.credentials.clone();
        let http = self.http.clone();
        let commands = self.commands.clone();
        let duration_ms = self
            .hybrid
            .track
            .as_ref()
            .filter(|track| track.uri == uri)
            .map_or(0, |track| track.duration_ms);
        let task = tokio::spawn(async move {
            let result = async {
                let id = crate::shared_songs::song_id(&uri).ok_or("That song is gone.")?;
                let identity = crate::friends::saved_identity(&credentials)
                    .await
                    .ok_or("Connect to your group to play this song.")?;
                let client = crate::friends::Client::configured(http)?;
                let (url, mime) = client.song_stream(&identity, id).await?;
                Ok::<_, String>(sc::Stream {
                    uri,
                    url,
                    protocol: sc::Protocol::Progressive,
                    mime,
                    duration_ms,
                    is_preview: false,
                })
            }
            .await
            .map_err(|error| error.to_string());
            let _ = commands.send(Command::YouTubeStream {
                tag,
                preload,
                refresh,
                result,
            });
        })
        .abort_handle();
        let slot = if preload {
            &mut self.hybrid.youtube_preload
        } else {
            &mut self.hybrid.youtube_load
        };
        if let Some(old) = slot.replace(task) {
            old.abort();
        }
    }

    fn resolve_soundcloud_stream(
        &mut self,
        tag: PlaybackTag,
        uri: String,
        share_url: Option<String>,
        playlist_access: Option<(String, String)>,
        preload: bool,
        refresh: Option<u64>,
    ) {
        if crate::youtube::is_track_uri(&uri) {
            self.resolve_youtube_stream(
                tag,
                uri,
                if preload {
                    super::youtube::StreamSlot::Next
                } else {
                    super::youtube::StreamSlot::Current
                },
                refresh,
            );
            return;
        }
        if crate::shared_songs::is_song(&uri) {
            self.resolve_shared_song(tag, uri, preload, refresh);
            return;
        }
        let account_generation = self.hybrid.account_generation;
        let client = self.soundcloud();
        let commands = self.commands.clone();
        let path = self.dirs.state.join("soundcloud-client.json");
        let task = tokio::spawn(async move {
            log::debug!(
                "SoundCloud playback: resolving stream generation={} preload={preload} refresh={}",
                tag.generation,
                refresh.is_some()
            );
            let result = async {
                let id = crate::soundcloud::track_id(&uri)
                    .ok_or_else(|| "Invalid SoundCloud track".to_owned())?;
                let track = client
                    .track_for_playback(
                        &uri,
                        share_url.as_deref(),
                        playlist_access
                            .as_ref()
                            .map(|(uri, url)| (uri.as_str(), url.as_str())),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                let info = client
                    .resolve_stream(&track)
                    .await
                    .map_err(|e| e.to_string())?;
                log::info!("SoundCloud playback: resolved track_id={id} protocol={:?} codec={} duration_ms={} preview={}", info.protocol, info.codec, info.duration_ms, info.is_preview);
                Ok(sc::Stream {
                    uri: uri.clone(),
                    url: info.url,
                    protocol: match info.protocol {
                        wire::Protocol::Hls => sc::Protocol::Hls,
                        wire::Protocol::Progressive => sc::Protocol::Progressive,
                    },
                    mime: info.mime,
                    duration_ms: info.duration_ms,
                    is_preview: info.is_preview,
                })
            }
            .await;
            persist_client_id(&client, path).await;
            let _ = commands.send(Command::SoundCloudStream {
                account_generation,
                tag,
                preload,
                refresh,
                result,
            });
        }).abort_handle();
        let slot = if preload {
            &mut self.hybrid.soundcloud_preload
        } else {
            &mut self.hybrid.soundcloud_load
        };
        if let Some(previous) = slot.replace(task) {
            previous.abort();
        }
    }

    pub(super) async fn soundcloud_stream(
        &mut self,
        tag: PlaybackTag,
        preload: bool,
        refresh: Option<u64>,
        result: Result<sc::Stream, String>,
    ) {
        if self.hybrid.tag != Some(tag) {
            return;
        }
        match result {
            Ok(stream) => {
                if preload && self.hybrid.preload_uri.as_deref() != Some(&stream.uri) {
                    return;
                }
                self.hybrid.streams.retain(|uri, _| {
                    self.hybrid.track.as_ref().is_some_and(|t| &t.uri == uri)
                        || self.hybrid.preload_uri.as_ref() == Some(uri)
                });
                self.hybrid
                    .streams
                    .insert(stream.uri.clone(), stream.clone());
                if let Some(request_id) = refresh {
                    if let Some(engine) = &self.hybrid.engine {
                        engine.command(sc::Command::Refresh { request_id, stream });
                    }
                } else if preload {
                    if let Some(engine) = &self.hybrid.engine {
                        engine.command(sc::Command::Preload(stream));
                    }
                } else {
                    self.load_soundcloud(tag, stream).await;
                }
            }
            Err(error) if !preload => self.emit(Event::Hybrid {
                tag,
                event: HybridEvent::Failed(error),
            }),
            Err(_) => {} // A failed lookahead must not interrupt the current track.
        }
    }

    pub(super) async fn soundcloud_event(&mut self, tagged: sc::Event) {
        let (tag, event) = match tagged {
            sc::Event::Tagged { tag, event } => (tag, *event),
            _ => return,
        };
        if matches!(event, sc::Event::OutputReleased) {
            self.hybrid.claimed = false;
            self.hybrid.releasing = false;
            if self.hybrid.shutdown_pending {
                self.hybrid.shutdown_pending = false;
                let _ = self.commands.send(Command::Shutdown);
                return;
            }
            if self.hybrid.signout_pending {
                self.hybrid.signout_pending = false;
                let _ = self.commands.send(Command::SignOut);
                return;
            }
            if self.hybrid.restart_pending {
                self.hybrid.restart_pending = false;
                self.hybrid.engine = None;
                self.replace_engine();
                return;
            }
            if let Some(command) = self.hybrid.pending.take() {
                self.hybrid_command(command).await;
            } else if let Some(engine) = &self.engine {
                for command in self.hybrid.take_player_waiting() {
                    let _ = engine.command(command);
                }
            }
            return;
        }
        if self.hybrid.tag != Some(tag) || self.hybrid.releasing {
            return;
        }
        let event = match event {
            sc::Event::State(state) => HybridEvent::State(state),
            sc::Event::EndOfTrack { .. } => HybridEvent::EndOfTrack,
            sc::Event::Error { error, .. } => HybridEvent::Failed(error.to_string()),
            sc::Event::RefreshRequired {
                request_id, uri, ..
            } => {
                let Some(track) = self.hybrid.track.as_ref().filter(|track| track.uri == uri)
                else {
                    return;
                };
                self.resolve_soundcloud_stream(
                    tag,
                    uri,
                    track.external_urls.spotify.clone(),
                    soundcloud_playlist_access(track),
                    false,
                    Some(request_id),
                );
                return;
            }
            _ => return,
        };
        self.emit(Event::Hybrid { tag, event });
    }

    fn resolve_hybrid_context(&mut self, generation: u64, uri: String) {
        if let Some(task) = self.hybrid.catalogue_context.take() {
            task.abort();
        }
        if let Some(task) = self.hybrid.youtube_context.take() {
            task.abort();
        }
        if crate::youtube::is_track_uri(&uri) {
            self.resolve_youtube_context(generation, uri);
            return;
        }
        let account_generation = self.hybrid.account_generation;
        let client = self.soundcloud();
        let api = Arc::clone(&self.api);
        let engine = self.engine.clone();
        let commands = self.commands.clone();
        let path = self.dirs.state.join("soundcloud-client.json");
        self.hybrid.catalogue_context = Some(tokio::spawn(async move {
            let result = async {
                if let Some(id) = uri.strip_prefix("spotify:album:") {
                    let api = api.client_for(Operation::Catalog).await.map_err(|e| e.to_string())?;
                    let mut album = api.album(id).await.map_err(|e| e.to_string())?;
                    album.tracks = None;
                    let mut tracks = Vec::new();
                    loop {
                        let page = api.album_tracks(id, tracks.len() as u32, 50).await.map_err(|e| e.to_string())?;
                        let empty = page.items.is_empty();
                        tracks.extend(page.items.into_iter().map(|mut track| { track.album = Some(album.clone()); track }));
                        if tracks.len() >= page.total as usize { break; }
                        if empty || tracks.len() > 100_000 { return Err("Could not load the complete album".into()); }
                    }
                    return Ok(crate::hybrid_queue::Context { uri: uri.clone(), name: album.name, tracks });
                }
                if uri.starts_with("spotify:") && uri.ends_with(":collection") {
                    let api = api.client_for(Operation::UserData).await.map_err(|e| e.to_string())?;
                    let mut tracks = Vec::new();
                    loop {
                        let page = api.saved_tracks(tracks.len() as u32, 50).await.map_err(|e| e.to_string())?;
                        let empty = page.items.is_empty();
                        tracks.extend(page.items.into_iter().map(|saved| saved.track));
                        if tracks.len() >= page.total as usize { break; }
                        if empty || tracks.len() > 100_000 { return Err("Could not load every liked song".into()); }
                    }
                    return Ok(crate::hybrid_queue::Context { uri: uri.clone(), name: "Liked Songs".into(), tracks });
                }
                if let Some(id) = uri.strip_prefix("spotify:playlist:") {
                    let engine = engine.ok_or_else(|| {
                        "Enable local playback to load this mixed playlist".to_owned()
                    })?;
                    let header = session_reads::playlist(engine.session(), id)
                        .await
                        .map_err(|_| "Could not read the Spotify playlist".to_owned())?;
                    let mut tracks = Vec::new();
                    let mut offset = 0;
                    loop {
                        let page = session_reads::items(engine.session(), id, offset, 100)
                            .await
                            .map_err(|_| {
                                "Could not read every row of the Spotify playlist".to_owned()
                            })?;
                        let count = page.items.len() as u32;
                        for item in page.items {
                            // Preserve null positions as unavailable rows for overlay anchors.
                            tracks.push(match item.playable() {
                                Some(PlayableItem::Track(t)) => t.clone(),
                                _ => Track {
                                    is_playable: Some(false),
                                    ..Track::default()
                                },
                            });
                        }
                        offset += count;
                        if offset >= page.total {
                            break;
                        }
                        if count == 0 || tracks.len() > 100_000 {
                            return Err("The playlist is too large or incomplete".into());
                        }
                    }
                    return Ok(crate::hybrid_queue::Context {
                        uri: uri.clone(),
                        name: header.name,
                        tracks,
                    });
                }
                if let Some(id) = uri.strip_prefix("soundcloud:likes:").and_then(|id| id.parse::<u64>().ok()) {
                    let page = super::soundcloud_library::refresh_likes(&client, id, usize::MAX).await.map_err(|error| error.to_string())?;
                    return Ok(crate::hybrid_queue::Context { uri: uri.clone(), name: "SoundCloud Likes".into(), tracks: page.collection });
                }
                if uri.starts_with("spotify:") { return Err("Open a complete song list to keep the mixed queue when starting this collection".into()); }
                let resolved = if let Some(id) = crate::soundcloud::track_id(&uri) {
                    wire::Resolved::Track(client.track(id).await.map_err(|e| e.to_string())?)
                } else if let Some(id) = crate::soundcloud::playlist_id(&uri) {
                    wire::Resolved::Playlist(client.playlist(id).await.map_err(|e| e.to_string())?)
                } else {
                    client.resolve(&uri).await.map_err(|e| e.to_string())?
                };
                match resolved {
                    wire::Resolved::Track(track) => Ok(crate::hybrid_queue::Context {
                        uri: crate::soundcloud::track_uri(track.id),
                        name: track.title.clone().unwrap_or_else(|| "SoundCloud".into()),
                        tracks: vec![track.to_track(None)],
                    }),
                    wire::Resolved::Playlist(playlist) => Ok(crate::hybrid_queue::Context {
                        uri: crate::soundcloud::playlist_uri(playlist.id),
                        name: playlist.title.clone(),
                        tracks: playlist.to_tracks(),
                    }),
                    _ => Err("Open a SoundCloud song or playlist link to play it".into()),
                }
            }
            .await;
            persist_client_id(&client, path).await;
            let _ = commands.send(Command::HybridContextResolved {
                account_generation,
                generation,
                result,
            });
        }).abort_handle());
    }
}

impl HybridRuntime {
    fn new_owner_intent(&mut self) {
        for task in [
            &mut self.soundcloud_load,
            &mut self.soundcloud_preload,
            &mut self.youtube_load,
            &mut self.youtube_preload,
        ] {
            if let Some(task) = task.take() {
                task.abort();
            }
        }
        self.waiting_for_engine = false;
        self.owner_generation = self.owner_generation.wrapping_add(1);
        self.player_waiting.clear();
    }

    pub(super) fn defer_player(&mut self, command: PlayerCommand) {
        self.player_waiting_generation = self.owner_generation;
        self.player_waiting.push(command);
    }

    fn take_player_waiting(&mut self) -> Vec<PlayerCommand> {
        if self.owned || self.player_waiting_generation != self.owner_generation {
            self.player_waiting.clear();
        }
        std::mem::take(&mut self.player_waiting)
    }

    pub(super) fn holds_output(&self) -> bool {
        self.claimed || self.releasing
    }
    pub(super) fn tag(&self) -> Option<PlaybackTag> {
        self.tag
    }

    pub(super) fn cancel_soundcloud_work(&mut self) {
        for task in [
            &mut self.soundcloud_load,
            &mut self.soundcloud_preload,
            &mut self.catalogue_context,
        ] {
            if let Some(task) = task.take() {
                task.abort();
            }
        }
    }
}

impl Drop for HybridRuntime {
    fn drop(&mut self) {
        self.cancel_soundcloud_work();
    }
}

pub(super) async fn persist_client_id(client: &Client, path: std::path::PathBuf) {
    if let Some(id) = client.client_id() {
        // Public client ID only. Signed URLs and account tokens never go here.
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(bytes) = serde_json::to_vec(&id) {
                let _ = fastframe_file::write(&path, bytes);
            }
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct HangingApi {
        base: String,
        requests: tokio::sync::mpsc::UnboundedReceiver<String>,
        closed: tokio::sync::mpsc::UnboundedReceiver<String>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for HangingApi {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    impl HangingApi {
        async fn new() -> Self {
            use tokio::io::AsyncReadExt;
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}/", listener.local_addr().unwrap());
            let (seen, requests) = tokio::sync::mpsc::unbounded_channel();
            let (ended, closed) = tokio::sync::mpsc::unbounded_channel();
            let task = tokio::spawn(async move {
                let mut clients = tokio::task::JoinSet::new();
                loop {
                    tokio::select! {
                        accepted = listener.accept() => {
                            let (mut socket, _) = accepted.unwrap();
                            let seen = seen.clone();
                            let ended = ended.clone();
                            clients.spawn(async move {
                                let mut request = Vec::new();
                                while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                                    let Ok(byte) = socket.read_u8().await else { return; };
                                    request.push(byte);
                                    assert!(request.len() < 8192);
                                }
                                let request = String::from_utf8(request).unwrap();
                                let path = request.split_whitespace().nth(1).unwrap()
                                    .split('?').next().unwrap().to_owned();
                                let _ = seen.send(path.clone());
                                // Never respond. Aborting the caller must close
                                // this connection, not wait for its HTTP timeout.
                                let _ = socket.read(&mut [0; 1]).await;
                                let _ = ended.send(path);
                            });
                        }
                        _ = clients.join_next(), if !clients.is_empty() => {}
                    }
                }
            });
            Self {
                base,
                requests,
                closed,
                task,
            }
        }

        fn client(&self) -> Client {
            Client::with_test_base(
                reqwest::Client::builder().no_proxy().build().unwrap(),
                &self.base,
            )
        }

        async fn request(&mut self) -> String {
            tokio::time::timeout(Duration::from_secs(3), self.requests.recv())
                .await
                .unwrap()
                .unwrap()
        }

        async fn closed(&mut self) -> String {
            tokio::time::timeout(Duration::from_secs(3), self.closed.recv())
                .await
                .unwrap()
                .unwrap()
        }
    }

    /// Link-ahead lookups behave like preloads: only the newest target runs,
    /// a stale tag starts nothing, and pausing cancels and forgets the wait.
    /// The lookup itself is never run here, so no helper is needed.
    #[test]
    fn youtube_link_ahead_is_deduplicated_superseded_and_cancelled() {
        let (runtime, mut worker, _) =
            super::super::authorization_tests::worker("youtube-link-ahead");
        let tag = PlaybackTag {
            generation: 1,
            occurrence: crate::hybrid_queue::EntryId(1),
        };
        let stale = PlaybackTag {
            generation: 2,
            occurrence: crate::hybrid_queue::EntryId(2),
        };
        runtime.block_on(async {
            worker.hybrid.tag = Some(tag);
            worker.hybrid.playing = true;
            worker
                .hybrid_command(HybridCommand::PreloadAhead {
                    tag,
                    track: Box::new(Track {
                        uri: "youtube:video:abcdefghijk".into(),
                        ..Default::default()
                    }),
                })
                .await;
            assert_eq!(
                worker.hybrid.ahead_uri.as_deref(),
                Some("youtube:video:abcdefghijk")
            );
            assert!(worker.hybrid.youtube_ahead.is_some());
            // The same row is not asked for twice; a repeated command must not
            // replace the lookup that is already finding the link.
            let running = worker.hybrid.youtube_ahead.take();
            worker
                .hybrid_command(HybridCommand::PreloadAhead {
                    tag,
                    track: Box::new(Track {
                        uri: "youtube:video:abcdefghijk".into(),
                        ..Default::default()
                    }),
                })
                .await;
            assert!(
                worker.hybrid.youtube_ahead.is_none(),
                "a repeated row keeps its running lookup"
            );
            worker.hybrid.youtube_ahead = running;
            // A stale tag starts nothing.
            worker
                .hybrid_command(HybridCommand::PreloadAhead {
                    tag: stale,
                    track: Box::new(Track {
                        uri: "youtube:video:1234567890_".into(),
                        ..Default::default()
                    }),
                })
                .await;
            assert_eq!(
                worker.hybrid.ahead_uri.as_deref(),
                Some("youtube:video:abcdefghijk")
            );
            // The next song becomes the newest target, replacing the old one.
            worker
                .hybrid_command(HybridCommand::PreloadAhead {
                    tag,
                    track: Box::new(Track {
                        uri: "youtube:video:1234567890_".into(),
                        ..Default::default()
                    }),
                })
                .await;
            assert_eq!(
                worker.hybrid.ahead_uri.as_deref(),
                Some("youtube:video:1234567890_")
            );
            assert!(worker.hybrid.youtube_ahead.is_some());
            // Pausing cancels and forgets the wait, exactly like a preload.
            worker
                .hybrid_command(HybridCommand::Playing {
                    tag,
                    playing: false,
                    sequence: 1,
                })
                .await;
            assert!(worker.hybrid.youtube_ahead.is_none());
            assert_eq!(worker.hybrid.ahead_uri, None);
        });
    }

    #[test]
    fn superseded_soundcloud_stream_resolutions_cancel_stalled_http_requests() {
        let (runtime, mut worker, _) =
            super::super::authorization_tests::worker("soundcloud-resolver-cancel");
        runtime.block_on(async {
            let mut server = HangingApi::new().await;
            worker.hybrid.client = server.client();
            let tag = PlaybackTag {
                generation: 1,
                occurrence: crate::hybrid_queue::EntryId(1),
            };
            worker.hybrid.tag = Some(tag);
            worker.resolve_soundcloud_stream(
                tag,
                "soundcloud:track:10".into(),
                None,
                None,
                false,
                None,
            );
            assert_eq!(server.request().await, "/tracks/10");
            worker.resolve_soundcloud_stream(
                tag,
                "soundcloud:track:11".into(),
                None,
                None,
                false,
                None,
            );
            assert_eq!(server.request().await, "/tracks/11");
            assert_eq!(server.closed().await, "/tracks/10");
            worker.resolve_soundcloud_stream(
                tag,
                "soundcloud:track:20".into(),
                None,
                None,
                true,
                None,
            );
            assert_eq!(server.request().await, "/tracks/20");
            worker.resolve_soundcloud_stream(
                tag,
                "soundcloud:track:21".into(),
                None,
                None,
                true,
                None,
            );
            assert_eq!(server.request().await, "/tracks/21");
            assert_eq!(server.closed().await, "/tracks/20");
            worker
                .hybrid_command(HybridCommand::Playing {
                    tag,
                    playing: false,
                    sequence: 1,
                })
                .await;
            assert_eq!(server.closed().await, "/tracks/21");
            assert!(
                !worker
                    .hybrid
                    .soundcloud_load
                    .as_ref()
                    .unwrap()
                    .is_finished(),
                "pausing cancels lookahead while retaining the current load"
            );
            worker.hybrid_command(HybridCommand::Stop).await;
            assert_eq!(server.closed().await, "/tracks/11");
            assert!(worker.hybrid.soundcloud_load.is_none());
            assert!(worker.hybrid.soundcloud_preload.is_none());
        });
    }

    #[test]
    fn context_survives_manual_load_and_stop_but_release_and_account_switch_cancel_it() {
        let (runtime, mut worker, _) =
            super::super::authorization_tests::worker("soundcloud-context-cancel");
        runtime.block_on(async {
            let mut server = HangingApi::new().await;
            worker.hybrid.client = server.client();
            worker.resolve_hybrid_context(1, "soundcloud:track:30".into());
            assert_eq!(server.request().await, "/tracks/30");
            worker.resolve_hybrid_context(2, "soundcloud:track:31".into());
            assert_eq!(server.request().await, "/tracks/31");
            assert_eq!(server.closed().await, "/tracks/30");
            worker
                .hybrid_command(HybridCommand::Load {
                    tag: PlaybackTag {
                        generation: 1,
                        occurrence: crate::hybrid_queue::EntryId(1),
                    },
                    track: Box::new(Track {
                        uri: "soundcloud:track:40".into(),
                        ..Default::default()
                    }),
                    position_ms: 0,
                    play: true,
                })
                .await;
            assert!(
                !worker
                    .hybrid
                    .catalogue_context
                    .as_ref()
                    .unwrap()
                    .is_finished(),
                "a manual row must not discard its still-loading context tail"
            );
            worker.hybrid_command(HybridCommand::Stop).await;
            assert!(
                worker.hybrid.catalogue_context.is_some(),
                "Next may stop audio while waiting for this context"
            );
            worker.hybrid_command(HybridCommand::Release).await;
            assert_eq!(server.closed().await, "/tracks/31");
            assert!(worker.hybrid.catalogue_context.is_none());
            worker.resolve_hybrid_context(3, "soundcloud:track:32".into());
            assert_eq!(server.request().await, "/tracks/32");
            worker.install_soundcloud_account(crate::soundcloud::account::Account::Disconnected, 1);
            assert_eq!(server.closed().await, "/tracks/32");
            assert!(worker.hybrid.catalogue_context.is_none());
        });
    }

    #[test]
    fn youtube_context_can_finish_after_stop_but_release_cancels_it() {
        let (runtime, mut worker, _) =
            super::super::authorization_tests::worker("youtube-context-stop");
        runtime.block_on(async {
            let (finish, result) = tokio::sync::oneshot::channel();
            let context = tokio::spawn(async { result.await.unwrap() });
            worker.hybrid.youtube_context = Some(context.abort_handle());
            worker.hybrid_command(HybridCommand::Stop).await;
            finish.send(7).unwrap();
            assert_eq!(context.await.unwrap(), 7);

            let context = tokio::spawn(std::future::pending::<()>());
            worker.hybrid.youtube_context = Some(context.abort_handle());
            worker.hybrid_command(HybridCommand::Release).await;
            assert!(context.await.unwrap_err().is_cancelled());
            assert!(worker.hybrid.youtube_context.is_none());
        });
    }

    #[test]
    fn dropping_the_backend_cancels_soundcloud_resolvers_without_an_explicit_stop() {
        let (runtime, mut worker, _) =
            super::super::authorization_tests::worker("soundcloud-resolver-drop");
        runtime.block_on(async {
            let mut server = HangingApi::new().await;
            worker.hybrid.client = server.client();
            let tag = PlaybackTag {
                generation: 1,
                occurrence: crate::hybrid_queue::EntryId(1),
            };
            worker.resolve_soundcloud_stream(
                tag,
                "soundcloud:track:50".into(),
                None,
                None,
                false,
                None,
            );
            assert_eq!(server.request().await, "/tracks/50");
            worker.resolve_hybrid_context(1, "soundcloud:track:51".into());
            assert_eq!(server.request().await, "/tracks/51");
            drop(worker);
            let closed =
                std::collections::BTreeSet::from([server.closed().await, server.closed().await]);
            assert_eq!(
                closed,
                std::collections::BTreeSet::from([
                    "/tracks/50".to_owned(),
                    "/tracks/51".to_owned()
                ])
            );
        });
    }

    fn seed_loudness_cache(worker: &Worker) -> std::path::PathBuf {
        use sha1::{Digest, Sha1};
        let directory = worker.engine_config.volume_dir.join("loudness");
        std::fs::create_dir_all(&directory).unwrap();
        let uri = "soundcloud:track:7";
        std::fs::write(
            directory.join(format!("{:x}.json", Sha1::digest(uri.as_bytes()))),
            serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "uri": uri,
                "lufs": -8.0,
                "frames": 176400,
                "complete": true,
            }))
            .unwrap(),
        )
        .unwrap();
        directory
    }

    fn loudness_cached(directory: &std::path::Path) -> bool {
        let mut processor = crate::loudness::Processor::new(true, Some(directory));
        processor.begin_track("soundcloud:track:7", true);
        !processor.needs_lookahead()
    }

    async fn wait_for_loudness_clear(directory: &std::path::Path) {
        tokio::time::timeout(Duration::from_secs(2), async {
            while directory.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }

    #[test]
    fn restored_loudness_survives_same_account_but_not_a_switch_without_an_engine() {
        use crate::soundcloud::account::{Account, Profile};
        let (runtime, mut worker, _) =
            super::super::authorization_tests::worker("loudness-account-switch");
        runtime.block_on(async {
            let directory = seed_loudness_cache(&worker);
            let profile = |user_id, name: &str| {
                Account::Profile(Profile {
                    user_id,
                    username: name.into(),
                    permalink: name.into(),
                    avatar: None,
                })
            };
            worker.install_soundcloud_account(profile(1, "saved"), 0);
            assert!(
                loudness_cached(&directory),
                "startup restoration keeps measurements"
            );
            worker.install_soundcloud_account(profile(1, "renamed"), 1);
            assert!(
                loudness_cached(&directory),
                "same account keeps measurements"
            );
            assert!(worker.engine.is_none());
            worker.install_soundcloud_account(profile(2, "other"), 2);
            assert!(
                !loudness_cached(&directory),
                "new loads cannot read old measurements"
            );
            wait_for_loudness_clear(&directory).await;
        });
    }

    #[test]
    fn spotify_signout_clears_loudness_without_an_active_sink() {
        let (runtime, mut worker, _) =
            super::super::authorization_tests::worker("loudness-signout");
        runtime.block_on(async {
            let directory = seed_loudness_cache(&worker);
            assert!(loudness_cached(&directory));
            assert!(worker.engine.is_none());
            worker.sign_out();
            assert!(!loudness_cached(&directory));
            wait_for_loudness_clear(&directory).await;
        });
    }

    #[test]
    fn a_background_engine_failure_does_not_interrupt_an_active_child() {
        let (_runtime, mut worker, events) =
            super::super::authorization_tests::worker("hybrid-active-child-reconnect");
        let tag = PlaybackTag {
            generation: 1,
            occurrence: crate::hybrid_queue::EntryId(1),
        };
        for external in [false, true] {
            worker.hybrid.owned = true;
            worker.hybrid.tag = Some(tag);
            worker.hybrid.playing = true;
            worker.hybrid.claimed = external;
            worker.fail_waiting_hybrid();
            assert_eq!(worker.hybrid.tag, Some(tag));
            assert!(worker.hybrid.playing);
            assert!(!worker.hybrid.releasing);
            assert!(!events.try_iter().any(|event| matches!(
                event,
                Event::Hybrid {
                    event: HybridEvent::Failed(_),
                    ..
                }
            )));
        }
    }

    #[test]
    fn hybrid_waits_for_initializing_decoder_and_retains_pause_intent() {
        let (runtime, mut worker, events) =
            super::super::authorization_tests::worker("hybrid-decoder-initializing");
        worker.engine_busy = true;
        runtime.block_on(async {
            let tag = PlaybackTag { generation: 1, occurrence: crate::hybrid_queue::EntryId(1) };
            worker.hybrid_command(HybridCommand::Load {
                tag, track: Box::new(Track { uri: "soundcloud:track:7".into(), ..Default::default() }), position_ms: 0, play: true,
            }).await;
            assert_eq!(worker.hybrid.tag, Some(tag));
            assert!(!events.try_iter().any(|event| matches!(event, Event::Hybrid { event: HybridEvent::Failed(_), .. })));
            worker.hybrid_command(HybridCommand::Playing { tag, playing: false, sequence: 1 }).await;
            assert!(!worker.hybrid.playing);
            worker.fail_waiting_hybrid();
            assert!(worker.hybrid.tag.is_none());
            assert!(events.try_iter().any(|event| matches!(event, Event::Hybrid { tag: actual, event: HybridEvent::Failed(message) } if actual == tag && message == crate::player::LOCAL_PLAYBACK_UNAVAILABLE)));
        });
    }

    #[test]
    fn spotify_load_waits_for_decoder_initialization_instead_of_reporting_missing_setup() {
        let (runtime, mut worker, events) =
            super::super::authorization_tests::worker("spotify-decoder-initializing");
        worker.engine_busy = true;
        let spec = LoadSpec {
            uris: vec!["spotify:track:a".into()],
            play: true,
            ..Default::default()
        };
        let (commands, receiver) = mpsc::unbounded_channel();
        commands
            .send(Command::Player(PlayerCommand::Load(spec.clone())))
            .unwrap();
        commands.send(Command::Shutdown).unwrap();
        runtime.block_on(worker.run(receiver));
        assert!(matches!(worker.resume, Some(PlaybackResume::Track(actual)) if actual == spec));
        assert!(!events.try_iter().any(|event| matches!(event, Event::Error(message) if message == crate::player::LOCAL_PLAYBACK_UNAVAILABLE)));
    }

    #[test]
    fn invalid_spotify_load_cancels_the_older_initialization_request() {
        let (runtime, mut worker, events) =
            super::super::authorization_tests::worker("spotify-invalid-initializing");
        worker.engine_busy = true;
        let (commands, receiver) = mpsc::unbounded_channel();
        for spec in [
            LoadSpec {
                uris: vec!["spotify:track:a".into()],
                play: true,
                ..Default::default()
            },
            LoadSpec::default(),
        ] {
            commands
                .send(Command::Player(PlayerCommand::Load(spec)))
                .unwrap();
        }
        commands.send(Command::Shutdown).unwrap();
        runtime.block_on(worker.run(receiver));
        assert!(worker.resume.is_none());
        assert!(events.try_iter().any(
            |event| matches!(event, Event::Error(message) if message.contains("nothing to play"))
        ));
    }

    #[test]
    fn hybrid_without_local_engine_reports_setup_before_resolving_either_source() {
        let (runtime, mut worker, events) =
            super::super::authorization_tests::worker("hybrid-playback-setup");
        runtime.block_on(async {
            // No reachable SoundCloud: this must fail before any resolver
            // access, for Spotify and SoundCloud alike.
            for uri in ["spotify:track:a", "soundcloud:track:7"] {
                let tag = PlaybackTag {
                    generation: 1,
                    occurrence: crate::hybrid_queue::EntryId(1),
                };
                worker
                    .hybrid_command(HybridCommand::Load {
                        tag,
                        track: Box::new(Track {
                            uri: uri.into(),
                            ..Default::default()
                        }),
                        position_ms: 0,
                        play: true,
                    })
                    .await;
                assert!(events.try_iter().any(|event| matches!(event,
                    Event::Hybrid { tag: actual, event: HybridEvent::Failed(message) }
                    if actual == tag && message == crate::player::LOCAL_PLAYBACK_UNAVAILABLE
                )));
                assert!(!worker.hybrid.playing);
                assert!(worker.hybrid.tag.is_none());
            }
        });
    }

    #[test]
    fn review_hybrid_new_claim_discards_older_deferred_spotify_load() {
        let (runtime, mut worker, _) =
            super::super::authorization_tests::worker("hybrid-superseded-handoff");
        runtime.block_on(async {
            // SoundCloud A -> pure Spotify X is waiting for OutputReleased.
            // A newer mixed start B arrives before that acknowledgement.
            worker.hybrid.releasing = true;
            worker.hybrid.claimed = true;
            worker
                .hybrid
                .player_waiting
                .push(PlayerCommand::Load(LoadSpec {
                    uris: vec!["spotify:track:old-intent".into()],
                    play: true,
                    ..Default::default()
                }));
            worker.hybrid_command(HybridCommand::Claim).await;
            assert!(
                worker.hybrid.player_waiting.is_empty(),
                "the old pure Spotify load must not run when the new mixed queue stops"
            );
        });
    }

    #[test]
    fn review_hybrid_account_change_rejects_old_private_stream_resolution() {
        let (runtime, mut worker, _) =
            super::super::authorization_tests::worker("hybrid-old-account-stream");
        runtime.block_on(async {
            let tag = PlaybackTag {
                generation: 4,
                occurrence: crate::hybrid_queue::EntryId(6),
            };
            worker.hybrid.tag = Some(tag);
            worker.hybrid.preload_uri = Some("soundcloud:track:7".into());
            // The old account's resolution was already in flight when the
            // account was disconnected. Its result must not refill the cache.
            worker.set_soundcloud_account(crate::soundcloud::account::Account::Disconnected, 0);
            worker
                .soundcloud_stream(
                    tag,
                    true,
                    None,
                    Ok(sc::Stream {
                        uri: "soundcloud:track:7".into(),
                        url: "https://audio.example/private-old-account".into(),
                        protocol: sc::Protocol::Progressive,
                        mime: "audio/mpeg".into(),
                        duration_ms: 120_000,
                        is_preview: false,
                    }),
                )
                .await;
            assert!(
                worker.hybrid.streams.is_empty(),
                "a result authorized by the old account cannot be reused after disconnect"
            );
        });
    }

    #[test]
    fn newer_ownership_intents_replace_deferred_legacy_commands() {
        let (runtime, mut worker, _) =
            super::super::authorization_tests::worker("hybrid-intent-generations");
        runtime.block_on(async {
            worker.hybrid.releasing = true;
            worker.hybrid_command(HybridCommand::Release).await;
            worker.hybrid.defer_player(PlayerCommand::Load(LoadSpec {
                uris: vec!["spotify:track:old".into()],
                ..Default::default()
            }));
            let old_generation = worker.hybrid.owner_generation;
            worker.hybrid_command(HybridCommand::Release).await;
            assert_ne!(worker.hybrid.owner_generation, old_generation);
            let latest = PlayerCommand::Load(LoadSpec {
                uris: vec!["spotify:track:new".into()],
                ..Default::default()
            });
            worker.hybrid.defer_player(latest.clone());
            assert_eq!(worker.hybrid.take_player_waiting(), vec![latest]);
            worker.hybrid.defer_player(PlayerCommand::Toggle);
            worker.hybrid_command(HybridCommand::Claim).await;
            worker.hybrid_command(HybridCommand::Stop).await;
            assert!(worker.hybrid.take_player_waiting().is_empty());
        });
    }

    #[test]
    fn verified_soundcloud_accounts_wait_for_the_ui_to_accept_them() {
        use crate::soundcloud::account::{Account, Connection, Profile};
        let (runtime, mut worker, events) =
            super::super::authorization_tests::worker("soundcloud-account-acceptance");
        let previous = Account::Profile(Profile {
            user_id: 1,
            username: "Previous account".into(),
            permalink: "previous".into(),
            avatar: None,
        });
        let verified = Account::Profile(Profile {
            user_id: 2,
            username: "Verified account".into(),
            permalink: "verified".into(),
            avatar: None,
        });
        worker.hybrid.account = previous.clone();
        worker.hybrid.account_request = 1;
        let connection = Connection::begin(&worker.credentials);
        let (commands, receiver) = mpsc::unbounded_channel();
        commands
            .send(Command::SoundCloudAccountRestored {
                connection,
                result: Ok(verified.clone()),
                request: 1,
            })
            .unwrap();
        commands.send(Command::Shutdown).unwrap();
        runtime.block_on(worker.run(receiver));
        assert!(worker.hybrid.account == previous);
        assert!(events.try_iter().any(|event| matches!(event,
            Event::SoundCloudAccount { account, request: 1 } if account == verified
        )));
    }

    #[test]
    fn soundcloud_account_acceptance_rejects_superseded_requests() {
        use crate::soundcloud::account::{Account, Profile};
        for request in [1, 2] {
            let (runtime, mut worker, _) = super::super::authorization_tests::worker(&format!(
                "soundcloud-account-acceptance-{request}"
            ));
            worker.hybrid.account_request = 2;
            let account = Account::Profile(Profile {
                user_id: 42,
                username: "Accepted account".into(),
                permalink: "accepted".into(),
                avatar: None,
            });
            let (commands, receiver) = mpsc::unbounded_channel();
            commands
                .send(Command::AcceptSoundCloudAccount {
                    account: account.clone(),
                    request,
                })
                .unwrap();
            commands.send(Command::Shutdown).unwrap();
            runtime.block_on(worker.run(receiver));
            assert_eq!(worker.hybrid.account == account, request == 2);
        }
    }

    #[test]
    fn canceling_a_connection_keeps_the_displayed_accounts_in_flight_context() {
        use crate::soundcloud::account::{Account, Profile};
        let (runtime, mut worker, events) =
            super::super::authorization_tests::worker("soundcloud-cancel-context");
        let account = Account::Profile(Profile {
            user_id: 42,
            username: "Current listener".into(),
            permalink: "current-listener".into(),
            avatar: None,
        });
        worker.hybrid.account = account.clone();
        let (commands, receiver) = mpsc::unbounded_channel();
        commands
            .send(Command::CancelSoundCloudConnect {
                account,
                request: 1,
            })
            .unwrap();
        commands
            .send(Command::HybridContextResolved {
                account_generation: 0,
                generation: 7,
                result: Ok(crate::hybrid_queue::Context {
                    uri: "soundcloud:playlist:7".into(),
                    name: "Current context".into(),
                    tracks: vec![],
                }),
            })
            .unwrap();
        commands.send(Command::Shutdown).unwrap();
        runtime.block_on(worker.run(receiver));
        assert!(events.try_iter().any(|event| matches!(
            event,
            Event::HybridContext {
                generation: 7,
                result: Ok(_)
            }
        )));
    }

    #[test]
    fn session_expiry_rejects_in_flight_private_streams_and_contexts() {
        use crate::soundcloud::account::{Account, Profile, SessionToken};
        let (runtime, mut worker, events) =
            super::super::authorization_tests::worker("soundcloud-expired-private-replies");
        worker.hybrid.account = Account::Session {
            user: Profile {
                user_id: 42,
                username: "Expired listener".into(),
                permalink: "expired-listener".into(),
                avatar: None,
            },
            token: SessionToken::parse("2-000000-dummy_session_token").unwrap(),
        };
        worker.hybrid.account_request = 9; // A reconnect is being verified.
        let tag = PlaybackTag {
            generation: 4,
            occurrence: crate::hybrid_queue::EntryId(6),
        };
        worker.hybrid.tag = Some(tag);
        worker.hybrid.track = Some(Track {
            uri: "soundcloud:track:7".into(),
            ..Default::default()
        });
        let (commands, receiver) = mpsc::unbounded_channel();
        commands.send(Command::SoundCloudSessionExpired(0)).unwrap();
        commands
            .send(Command::SoundCloudStream {
                account_generation: 0,
                tag,
                preload: false,
                refresh: None,
                result: Ok(sc::Stream {
                    uri: "soundcloud:track:7".into(),
                    url: "https://audio.example/private".into(),
                    protocol: sc::Protocol::Progressive,
                    mime: "audio/mpeg".into(),
                    duration_ms: 100,
                    is_preview: false,
                }),
            })
            .unwrap();
        for account_generation in [0, 1] {
            commands
                .send(Command::HybridContextResolved {
                    account_generation,
                    generation: account_generation + 10,
                    result: Ok(crate::hybrid_queue::Context {
                        uri: "soundcloud:playlist:7".into(),
                        name: "Set".into(),
                        tracks: vec![],
                    }),
                })
                .unwrap();
        }
        commands.send(Command::Shutdown).unwrap();
        runtime.block_on(worker.run(receiver));
        assert!(matches!(worker.hybrid.account, Account::Profile(_)));
        assert!(worker.hybrid.streams.is_empty());
        let events: Vec<_> = events.try_iter().collect();
        assert!(
            events
                .iter()
                .any(|event| matches!(event, Event::SoundCloudSessionExpired { request: 0 }))
        );
        assert!(events.iter().any(|event| matches!(event,
            Event::Hybrid { tag: actual, event: HybridEvent::Interrupted } if *actual == tag
        )));
        let contexts: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::HybridContext { generation, .. } => Some(*generation),
                _ => None,
            })
            .collect();
        assert_eq!(contexts, [11]);
    }

    #[test]
    fn account_generation_filters_stream_and_context_replies_in_command_loop() {
        let (runtime, mut worker, events) =
            super::super::authorization_tests::worker("hybrid-account-replies");
        let tag = PlaybackTag {
            generation: 4,
            occurrence: crate::hybrid_queue::EntryId(6),
        };
        worker.hybrid.tag = Some(tag);
        worker.hybrid.track = Some(Track {
            uri: "soundcloud:track:7".into(),
            ..Default::default()
        });
        let (commands, receiver) = mpsc::unbounded_channel();
        commands
            .send(Command::SoundCloudAccount(
                crate::soundcloud::account::Account::Disconnected,
            ))
            .unwrap();
        for account_generation in [0, 1] {
            commands
                .send(Command::SoundCloudStream {
                    account_generation,
                    tag,
                    preload: false,
                    refresh: None,
                    result: Ok(sc::Stream {
                        uri: format!("soundcloud:track:{}", account_generation + 10),
                        url: "https://audio.example/stream".into(),
                        protocol: sc::Protocol::Progressive,
                        mime: "audio/mpeg".into(),
                        duration_ms: 100,
                        is_preview: false,
                    }),
                })
                .unwrap();
            commands
                .send(Command::HybridContextResolved {
                    account_generation,
                    generation: account_generation + 10,
                    result: Ok(crate::hybrid_queue::Context {
                        uri: "soundcloud:playlist:7".into(),
                        name: "Set".into(),
                        tracks: vec![],
                    }),
                })
                .unwrap();
        }
        commands.send(Command::Shutdown).unwrap();
        runtime.block_on(worker.run(receiver));
        assert_eq!(worker.hybrid.streams.len(), 1);
        assert!(worker.hybrid.streams.contains_key("soundcloud:track:11"));
        let events: Vec<_> = events.try_iter().collect();
        assert!(events.iter().any(|event| matches!(event,
            Event::Hybrid { tag: actual, event: HybridEvent::Interrupted } if *actual == tag
        )));
        let contexts: Vec<_> = events
            .into_iter()
            .filter_map(|event| match event {
                Event::HybridContext { generation, .. } => Some(generation),
                _ => None,
            })
            .collect();
        assert_eq!(contexts, [11]);
    }

    #[test]
    fn shared_volume_does_not_wait_in_a_superseded_owner_generation() {
        let (runtime, mut worker, _) =
            super::super::authorization_tests::worker("hybrid-volume-handoff");
        worker.hybrid.releasing = true;
        worker.hybrid.claimed = true;
        let (commands, receiver) = mpsc::unbounded_channel();
        commands
            .send(Command::Player(PlayerCommand::Volume(123)))
            .unwrap();
        commands
            .send(Command::Player(PlayerCommand::VolumePreview(456)))
            .unwrap();
        commands
            .send(Command::SoundCloudEngine(sc::Event::Tagged {
                tag: PlaybackTag {
                    generation: 1,
                    occurrence: crate::hybrid_queue::EntryId(1),
                },
                event: Box::new(sc::Event::OutputReleased),
            }))
            .unwrap();
        commands.send(Command::Shutdown).unwrap();
        runtime.block_on(worker.run(receiver));
        assert!(
            worker.hybrid.player_waiting.is_empty(),
            "shared volume must be dispatched immediately, not invalidated by the next Claim"
        );
    }

    #[test]
    fn empty_spotify_load_does_not_release_hybrid_ownership() {
        let (runtime, mut worker, events) =
            super::super::authorization_tests::worker("hybrid-invalid-replacement");
        worker.hybrid.owned = true;
        let (commands, receiver) = mpsc::unbounded_channel();
        commands
            .send(Command::Player(PlayerCommand::Load(LoadSpec::default())))
            .unwrap();
        commands.send(Command::Shutdown).unwrap();
        runtime.block_on(worker.run(receiver));
        assert!(worker.hybrid.owned);
        assert!(events.try_iter().any(
            |event| matches!(event, Event::Error(message) if message.contains("nothing to play"))
        ));
    }

    #[test]
    fn hybrid_handoff_keeps_controls_used_before_output_release() {
        let (runtime, mut worker, _) = super::super::authorization_tests::worker("hybrid-handoff");
        runtime.block_on(async {
            worker.hybrid.releasing = true;
            worker.hybrid.claimed = true;
            let tag = PlaybackTag { generation: 4, occurrence: crate::hybrid_queue::EntryId(6) };
            worker.hybrid_command(HybridCommand::Load { tag, track: Box::new(Track { uri: "spotify:track:next".into(), ..Default::default() }), position_ms: 0, play: true }).await;
            worker.hybrid_command(HybridCommand::Playing { tag, playing: false, sequence: 1 }).await;
            worker.hybrid_command(HybridCommand::Seek { tag, position_ms: 12_000 }).await;
            assert!(matches!(worker.hybrid.pending, Some(HybridCommand::Load { tag: actual, position_ms: 12_000, play: false, .. }) if actual == tag));
            let stale = PlaybackTag { generation: 3, ..tag };
            worker.hybrid_command(HybridCommand::Playing { tag: stale, playing: true, sequence: 2 }).await;
            assert!(!worker.hybrid.playing);
        });
    }

    #[test]
    fn hybrid_backend_refuses_remote_requests_before_dispatching() {
        let (runtime, mut worker, events) =
            super::super::authorization_tests::worker("hybrid-remote");
        let _entered = runtime.enter();
        worker.hybrid.owned = true;
        worker.dispatch(ApiRequest::Transfer {
            device_id: "speaker".into(),
            play: true,
        });
        worker.activate_receiver(crate::zeroconf::Receiver {
            name: "Cast".into(),
            device_id: None,
            address: "127.0.0.1".parse().unwrap(),
            port: 8009,
            path: String::new(),
            cast: true,
        });
        let events: Vec<_> = events.try_iter().collect();
        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|event| matches!(event, Event::Error(message) if message.contains("only on this computer"))));
    }
}
