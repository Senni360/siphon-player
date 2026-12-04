use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use super::client::{ApiClient, ApiError, NetActivity, TokenProvider};
use super::models::Playlist;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AccountId(String);

impl AccountId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PlaylistId(String);

impl PlaylistId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::borrow::Borrow<str> for PlaylistId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionState {
    Unavailable,
    Authorizing,
    Ready { account: AccountId },
}

impl SessionState {
    pub fn account(&self) -> Option<&AccountId> {
        match self {
            Self::Ready { account } => Some(account),
            Self::Unavailable | Self::Authorizing => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaylistAccess {
    Owned,
    Collaborative,
    External,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    CanonicalAccount,
    Playback,
    UserData,
    PlaylistLibrary,
    PlaylistCreation,
    PlaylistSearch,
    CatalogSearch,
    Catalog,
    ArtistTopTracks,
    RelatedArtists,
    PlaylistMetadata(PlaylistAccess),
    PlaylistItems(PlaylistAccess),
    PlaylistMutation(PlaylistAccess),
}

/// The streaming session reads popular tracks, related artists, the whole
/// library, and playlists the personal app can't: other people's, which no
/// personal app may read, and the account's own while the personal app is not
/// ready. A ready personal app keeps its own playlists, which it reads quickly
/// and with every field.
fn session_serves(operation: Operation, ready: bool) -> bool {
    match operation {
        Operation::ArtistTopTracks | Operation::RelatedArtists | Operation::PlaylistLibrary => true,
        Operation::PlaylistMetadata(access) | Operation::PlaylistItems(access) => {
            !ready || matches!(access, PlaylistAccess::External | PlaylistAccess::Unknown)
        }
        _ => false,
    }
}

fn classify_playlist(account: &AccountId, playlist: &Playlist) -> PlaylistAccess {
    if playlist.owner.id.as_deref() == Some(account.as_str()) {
        PlaylistAccess::Owned
    } else if playlist.collaborative {
        PlaylistAccess::Collaborative
    } else if playlist.owner.id.is_some() {
        PlaylistAccess::External
    } else {
        PlaylistAccess::Unknown
    }
}

struct Session {
    // The counter remembers a sign-out even if a new sign-in becomes ready
    // before a waiting request wakes up.
    state: tokio::sync::watch::Sender<(u64, SessionState)>,
    client: RwLock<Arc<ApiClient>>,
}

impl Session {
    fn new(http: crate::http::Http, activity: Arc<NetActivity>) -> Self {
        Self {
            state: tokio::sync::watch::channel((0, SessionState::Unavailable)).0,
            client: RwLock::new(Arc::new(ApiClient::new(http, activity))),
        }
    }

    fn state(&self) -> SessionState {
        self.state.borrow().1.clone()
    }

    fn set_state(&self, state: SessionState) {
        self.state.send_modify(|current| current.1 = state);
    }

    fn client(&self) -> Arc<ApiClient> {
        Arc::clone(&self.client.read().unwrap_or_else(|lock| lock.into_inner()))
    }
}

pub struct ApiGateway {
    personal: Session,
    playlist_access: Mutex<HashMap<PlaylistId, PlaylistAccess>>,
}

impl ApiGateway {
    /// Check identifiers before choosing a Web API or playback-session route.
    pub(crate) fn validate_resources<'a>(
        &self,
        resources: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), ApiError> {
        for resource in resources {
            super::client::reject_foreign_resources(resource, &[], None)?;
        }
        Ok(())
    }

    pub fn new(http: impl Into<crate::http::Http>, activity: Arc<NetActivity>) -> Self {
        Self {
            personal: Session::new(http.into(), activity),
            playlist_access: Mutex::new(HashMap::new()),
        }
    }

    pub fn state(&self) -> SessionState {
        self.personal.state()
    }

    pub fn set_state(&self, state: SessionState) {
        self.personal.set_state(state);
    }

    /// Marks a verified session ready, keeping the token provider that
    /// `begin_verification` installed.
    pub fn install(&self, account: AccountId) {
        self.personal.set_state(SessionState::Ready { account });
    }

    /// Withdraws the old account identity before installing a new grant.
    pub fn begin_verification(&self, provider: TokenProvider) {
        let session = &self.personal;
        // Withdraw the old verified identity before swapping providers. A
        // concurrent Home request must never see a new provider under the
        // previous account's Ready state.
        session.set_state(SessionState::Authorizing);
        let client = session.client().for_authorization(provider);
        *session
            .client
            .write()
            .unwrap_or_else(|lock| lock.into_inner()) = Arc::new(client);
    }

    pub fn verification_client(&self) -> Arc<ApiClient> {
        self.personal.client()
    }

    /// Psst's Home section query also carries a Web API grant as `sp_t`. It
    /// is the personal app's grant, and only when it belongs to the account
    /// that plays.
    pub(crate) async fn home_context_token(
        &self,
        playback_account: &str,
    ) -> Result<String, ApiError> {
        if !self
            .state()
            .account()
            .is_some_and(|account| account.as_str() == playback_account)
        {
            return Err(ApiError::NotSignedIn);
        }
        let client = self.personal.client();
        let token = client.home_context_token().await?;
        // Token refresh may have waited while a different grant was installed.
        // Reject that answer before pairing it with the playback credential.
        if !self.home_context_client_matches(playback_account, &client) {
            return Err(ApiError::NotSignedIn);
        }
        Ok(token)
    }

    /// Rejects a grant replaced or reauthorized while its token was pending.
    fn home_context_client_matches(&self, playback_account: &str, client: &Arc<ApiClient>) -> bool {
        Arc::ptr_eq(client, &self.personal.client())
            && self
                .personal
                .state()
                .account()
                .is_some_and(|account| account.as_str() == playback_account)
    }

    pub fn clear(&self) {
        self.personal.client().set_token_provider(None);
        self.personal.state.send_modify(|current| {
            current.0 += 1;
            current.1 = SessionState::Unavailable;
        });
    }

    pub fn clear_all(&self) {
        self.clear();
        self.playlist_access
            .lock()
            .unwrap_or_else(|lock| lock.into_inner())
            .clear();
    }

    pub fn account(&self) -> Option<AccountId> {
        self.state().account().cloned()
    }

    pub fn ready(&self) -> bool {
        matches!(self.state(), SessionState::Ready { .. })
    }

    /// Reuse configured HTTP transport only after verifying the account.
    /// Pathfinder itself receives the playback session's Login5 credentials.
    pub(crate) fn prerelease_http_client(&self) -> Option<Arc<ApiClient>> {
        self.ready().then(|| self.verification_client())
    }

    pub async fn client_for(&self, operation: Operation) -> Result<Arc<ApiClient>, ApiError> {
        // The counter remembers a sign-out even if a new sign-in becomes
        // ready before a waiting request wakes up.
        let generation = self.personal.state.borrow().0;
        let mut state = self.personal.state.subscribe();
        loop {
            let (current, status) = state.borrow_and_update().clone();
            if current != generation {
                return Err(ApiError::NotSignedIn);
            }
            match status {
                SessionState::Ready { .. } => break,
                SessionState::Unavailable => return Err(ApiError::NotSignedIn),
                // Restoring or verifying a sign-in: wait for its answer.
                SessionState::Authorizing => {
                    state.changed().await.map_err(|_| ApiError::NotSignedIn)?;
                }
            }
        }
        log::debug!("Spotify route operation={operation:?}");
        Ok(self.personal.client())
    }

    /// Whether the streaming session, when up, should answer an operation.
    pub fn session_serves(&self, operation: Operation) -> bool {
        session_serves(operation, self.ready())
    }

    pub fn playlist_access(&self, id: &str) -> PlaylistAccess {
        self.playlist_access
            .lock()
            .unwrap_or_else(|lock| lock.into_inner())
            .get(id)
            .copied()
            .unwrap_or_default()
    }

    pub fn observe_playlist(&self, playlist: &Playlist) {
        if crate::soundcloud::is_uri(&playlist.uri) || playlist.uri.starts_with("spotifast:") {
            return;
        }
        let Some(account) = self.account() else {
            return;
        };
        let access = classify_playlist(&account, playlist);
        self.playlist_access
            .lock()
            .unwrap_or_else(|lock| lock.into_inner())
            .insert(PlaylistId::new(playlist.id.clone()), access);
    }

    pub fn observe_playlists<'a>(&self, playlists: impl IntoIterator<Item = &'a Playlist>) {
        for playlist in playlists {
            self.observe_playlist(playlist);
        }
    }

    pub fn invalidate_playlist_access(&self, id: &PlaylistId) {
        self.playlist_access
            .lock()
            .unwrap_or_else(|lock| lock.into_inner())
            .insert(id.clone(), PlaylistAccess::Unknown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;

    /// Rejects a token whose provider changed while resolution was pending.
    #[tokio::test]
    async fn home_context_grant_stays_bound_to_the_playback_account() {
        let gateway = ApiGateway::new(reqwest::Client::new(), Arc::new(NetActivity::default()));
        gateway.begin_verification(provider("home-alice"));
        gateway.install(AccountId::new("alice"));
        let old = gateway.verification_client();
        assert!(gateway.home_context_client_matches("alice", &old));
        assert!(!gateway.home_context_client_matches("bob", &old));
        assert!(matches!(
            gateway.home_context_token("bob").await,
            Err(ApiError::NotSignedIn)
        ));

        gateway.begin_verification(provider("home-bob"));
        assert!(!gateway.home_context_client_matches("alice", &old));
        gateway.install(AccountId::new("bob"));
        assert!(!gateway.home_context_client_matches("alice", &old));
        let current = gateway.verification_client();
        assert!(!Arc::ptr_eq(&old, &current));
        assert!(gateway.home_context_client_matches("bob", &current));
    }

    #[tokio::test]
    async fn requests_wait_while_the_app_verifies() {
        let gateway = ApiGateway::new(reqwest::Client::new(), Arc::new(NetActivity::default()));
        gateway.set_state(SessionState::Authorizing);
        let mut waiting = Box::pin(gateway.client_for(Operation::PlaylistLibrary));
        std::future::poll_fn(|cx| {
            assert!(waiting.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        gateway.begin_verification(provider("slow-personal"));
        gateway.install(AccountId::new("same"));
        let client = waiting.await.unwrap();
        assert!(Arc::ptr_eq(&client, &gateway.verification_client()));
    }

    #[tokio::test]
    async fn sign_out_cancels_waiting_requests_even_if_sign_in_finishes_before_they_wake() {
        let gateway = ApiGateway::new(reqwest::Client::new(), Arc::new(NetActivity::default()));
        gateway.begin_verification(provider("old-personal"));
        let old_client = gateway.verification_client();
        let mut waiting = Box::pin(gateway.client_for(Operation::PlaylistLibrary));
        std::future::poll_fn(|cx| {
            assert!(waiting.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        gateway.clear_all();
        gateway.begin_verification(provider("new-personal"));
        gateway.install(AccountId::new("new-account"));
        assert!(matches!(waiting.await, Err(ApiError::NotSignedIn)));
        assert!(matches!(old_client.me().await, Err(ApiError::NotSignedIn)));
        let new_client = gateway
            .client_for(Operation::PlaylistLibrary)
            .await
            .unwrap();
        assert!(!Arc::ptr_eq(&old_client, &new_client));
    }

    fn provider(name: &str) -> TokenProvider {
        let path = crate::test_dirs::temp_dir().join(format!("spotifast-{name}-unused-token"));
        let store = crate::credentials::Store::in_memory(crate::paths::AppDirs {
            config: path.join("config"),
            state: path.join("state"),
            cache: path.join("cache"),
        });
        TokenProvider::Web(super::super::client::WebTokens::new(
            reqwest::Client::new(),
            crate::auth::StoredToken::default(),
            store.lease(crate::credentials::Slot::Personal),
            std::sync::Arc::new(|_| {}),
        ))
    }

    #[test]
    fn the_session_reads_what_the_personal_app_cannot() {
        for (operation, ready) in [
            (Operation::PlaylistItems(PlaylistAccess::External), true),
            (Operation::PlaylistMetadata(PlaylistAccess::Unknown), false),
            (Operation::PlaylistMetadata(PlaylistAccess::Owned), false),
            (
                Operation::PlaylistItems(PlaylistAccess::Collaborative),
                false,
            ),
            (Operation::PlaylistLibrary, false),
            (Operation::PlaylistLibrary, true),
        ] {
            assert!(session_serves(operation, ready), "{operation:?}");
        }
        for (operation, ready) in [
            (Operation::PlaylistItems(PlaylistAccess::Owned), true),
            (
                Operation::PlaylistItems(PlaylistAccess::Collaborative),
                true,
            ),
            (Operation::PlaylistMutation(PlaylistAccess::External), true),
            (Operation::Catalog, false),
        ] {
            assert!(!session_serves(operation, ready), "{operation:?}");
        }
    }

    /// Popular tracks use local playback even when a personal Web API app is ready.
    #[test]
    fn artist_popular_tracks_can_use_the_playback_session_with_or_without_personal_access() {
        let gateway = ApiGateway::new(reqwest::Client::new(), Arc::new(NetActivity::default()));
        assert!(gateway.session_serves(Operation::ArtistTopTracks));
        assert!(session_serves(Operation::ArtistTopTracks, true));
    }

    #[test]
    fn related_artists_prefer_the_session() {
        for ready in [false, true] {
            assert!(session_serves(Operation::RelatedArtists, ready));
        }
    }

    /// The listener's own app, the only way to sign in, answers every Web
    /// API request.
    #[tokio::test]
    async fn the_personal_app_answers_everything() {
        let gateway = ApiGateway::new(reqwest::Client::new(), Arc::new(NetActivity::default()));
        gateway.begin_verification(provider("only-personal"));
        gateway.install(AccountId::new("same"));
        let personal = gateway.verification_client();
        for operation in [
            Operation::CanonicalAccount,
            Operation::PlaylistLibrary,
            Operation::PlaylistSearch,
            Operation::PlaylistItems(PlaylistAccess::External),
            Operation::Catalog,
        ] {
            let client = gateway.client_for(operation).await.unwrap();
            assert!(Arc::ptr_eq(&client, &personal), "{operation:?}");
        }
    }

    #[test]
    fn playlist_access_keeps_unknown_explicit() {
        let account = AccountId::new("me");
        let mut playlist = Playlist {
            id: "p".into(),
            ..Playlist::default()
        };
        assert_eq!(
            classify_playlist(&account, &playlist),
            PlaylistAccess::Unknown
        );
        playlist.owner.id = Some("other".into());
        assert_eq!(
            classify_playlist(&account, &playlist),
            PlaylistAccess::External
        );
        playlist.collaborative = true;
        assert_eq!(
            classify_playlist(&account, &playlist),
            PlaylistAccess::Collaborative
        );
        playlist.owner.id = Some("me".into());
        assert_eq!(
            classify_playlist(&account, &playlist),
            PlaylistAccess::Owned
        );
    }

    #[test]
    fn soundcloud_playlist_ids_cannot_replace_spotify_access() {
        let gateway = ApiGateway::new(reqwest::Client::new(), Arc::new(NetActivity::default()));
        gateway.set_state(SessionState::Ready {
            account: AccountId::new("me"),
        });
        let mut playlist = Playlist {
            id: "123".into(),
            uri: "spotify:playlist:123".into(),
            ..Default::default()
        };
        playlist.owner.id = Some("me".into());
        gateway.observe_playlist(&playlist);
        assert_eq!(gateway.playlist_access("123"), PlaylistAccess::Owned);
        playlist.uri = "soundcloud:playlist:123".into();
        playlist.owner.id = Some("uploader".into());
        gateway.observe_playlist(&playlist);
        assert_eq!(gateway.playlist_access("123"), PlaylistAccess::Owned);
        assert!(gateway.validate_resources([playlist.uri.as_str()]).is_err());
    }
}
