//! Durable grants and proxy passwords: sealed with DPAPI for the Windows
//! user in the state directory on Windows, and in the Keychain on macOS.
//!
//! All native calls run on one dedicated thread. A locked store cannot hold
//! the UI, command loop, or runtime shutdown hostage. Generation checks reject
//! work from before sign-out, including a write that returns after sign-out.
//! Non-secret revocation markers prevent restoration after a failed deletion.

use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use std::time::Duration;

use librespot_core::authentication::Credentials;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{auth::StoredToken, paths::AppDirs};

const SERVICE: &str = crate::brand::APP_ID;
const LEGACY_SERVICE: &str = "rocks.spotifast.Spotifast";
const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Slot {
    /// Retired. A grant saved before 0.14.2 through the app Siphon used to
    /// share is only ever deleted: at start and on sign-out.
    Shared,
    Personal,
    Playback,
    Proxy,
    SoundCloud,
    Friends,
    Soloist,
    YouTube,
}

impl Slot {
    pub const SPOTIFY: [Self; 3] = [Self::Shared, Self::Personal, Self::Playback];
    pub const ALL: [Self; 8] = [
        Self::Shared,
        Self::Personal,
        Self::Playback,
        Self::Proxy,
        Self::SoundCloud,
        Self::Friends,
        Self::Soloist,
        Self::YouTube,
    ];
    pub(crate) fn index(self) -> usize {
        self as usize
    }
    fn name(self) -> &'static str {
        match self {
            Self::Shared => "shared-web",
            Self::Personal => "personal-web",
            Self::Playback => "playback",
            Self::Proxy => "proxy-password",
            Self::SoundCloud => "soundcloud-session",
            Self::Friends => "friends-session",
            Self::Soloist => "soloist-key",
            Self::YouTube => "youtube-account",
        }
    }
}

/// Deliberately has no Debug implementation: it contains usable secrets.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum Grant {
    Web(StoredToken),
    Playback(Credentials),
    Proxy(ProxyPassword),
    Soloist(crate::soloist::Key),
}

/// No Debug implementation: the password is usable, and the username is private.
/// A saved password belongs to one network endpoint and username.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ProxyPassword {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
}

impl ProxyPassword {
    fn valid(&self) -> bool {
        let settings = crate::settings::Settings {
            proxy_host: self.host.clone(),
            proxy_port: self.port.to_string(),
            proxy_username: self.username.clone(),
            proxy_password: self.password.clone(),
            ..Default::default()
        };
        settings.proxy_password_record().ok().flatten().as_ref() == Some(self)
    }
}

impl Grant {
    fn valid_for(&self, slot: Slot) -> bool {
        match (slot, self) {
            // The slot says which session a grant belongs to. A retired shared
            // grant carries the client ID it was issued to; it is still read
            // so that it can be found and deleted.
            (Slot::Shared | Slot::Personal, Self::Web(token)) => {
                !token.client_id.is_empty() && !token.refresh_token.is_empty()
            }
            (Slot::Playback, Self::Playback(credentials)) => {
                credentials
                    .username
                    .as_deref()
                    .is_some_and(|name| !name.is_empty())
                    && !credentials.auth_data.is_empty()
            }
            (Slot::Proxy, Self::Proxy(password)) => password.valid(),
            (Slot::Soloist, Self::Soloist(key)) => key.valid(),
            _ => false,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Record {
    version: u32,
    slot: Slot,
    grant: Grant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error(
        "The system credential store is unavailable. Unlock or enable it to remember this sign-in."
    )]
    Unavailable,
    #[error(
        "The system credential store is locked or access was denied. Unlock it to remember this sign-in."
    )]
    Locked,
    #[error("The system credential store did not respond. This sign-in cannot be remembered yet.")]
    Timeout,
    #[error("The stored Spotify grant is invalid. Sign in again.")]
    Invalid,
    #[error(
        "Unable to update credential-storage state. Check the application state directory's permissions."
    )]
    Filesystem,
    #[error(
        "The system credential store did not retain the grant. This sign-in cannot be remembered."
    )]
    Verification,
    #[error("The sign-in changed while credential storage was in progress.")]
    Stale,
}

impl Error {
    pub(crate) fn proxy_message(self) -> &'static str {
        match self {
            Self::Unavailable | Self::Locked => {
                "Unlock or enable the system credential store to remember the proxy password."
            }
            Self::Timeout => {
                "The credential store did not respond. The proxy password is available only for this session."
            }
            Self::Invalid => {
                "The stored proxy password or its endpoint is invalid. Enter the proxy settings again."
            }
            Self::Filesystem => {
                "Unable to update proxy-password storage. Check the application state directory permissions."
            }
            Self::Verification => {
                "The credential store did not retain the proxy password. It is available only for this session."
            }
            Self::Stale => "The proxy settings changed while the password was being stored.",
        }
    }
}

fn native_error(operation: &str, error: keyring_core::Error) -> Error {
    log::warn!(
        "credential store {operation} failed: {}",
        describe_native_error(&error)
    );
    match error {
        keyring_core::Error::NoStorageAccess(_) => Error::Locked,
        _ => Error::Unavailable,
    }
}

/// What a provider error may say in the log: its kind, and on Windows the
/// error code. Some provider errors contain the secret or arbitrary platform
/// data, so their own Debug/Display text is never used, except the Windows
/// store's fixed "Windows ERROR_NAME" or "Windows error code N" (#815).
fn describe_native_error(error: &keyring_core::Error) -> String {
    use keyring_core::Error as E;
    let (kind, platform) = match error {
        E::PlatformFailure(platform) => ("platform failure", Some(platform)),
        E::NoStorageAccess(platform) => ("no storage access", Some(platform)),
        E::NoEntry => ("no entry", None),
        E::BadEncoding(_) => ("bad encoding", None),
        E::BadDataFormat(..) => ("bad data format", None),
        E::BadStoreFormat(_) => ("bad store format", None),
        E::TooLong(..) => ("attribute too long", None),
        E::Invalid(..) => ("invalid parameter", None),
        E::Ambiguous(_) => ("ambiguous entry", None),
        E::NoDefaultStore => ("no default store", None),
        E::NotSupportedByStore(_) => ("not supported by store", None),
        _ => ("other", None),
    };
    let code = platform
        .map(ToString::to_string)
        .filter(|text| windows_error_code(text));
    match code {
        Some(code) => format!("{kind} ({code})"),
        None => kind.to_owned(),
    }
}

fn windows_error_code(text: &str) -> bool {
    if let Some(name) = text.strip_prefix("Windows ERROR_") {
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte == b'_')
    } else if let Some(number) = text.strip_prefix("Windows error code ") {
        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
    } else {
        false
    }
}

trait ProtectedStore: Send {
    fn read(&mut self, key: &str) -> Result<Option<Vec<u8>>, Error>;
    fn write(&mut self, key: &str, secret: &[u8]) -> Result<(), Error>;
    fn delete(&mut self, key: &str) -> Result<(), Error>;
    /// Reads without moving the grant between stores. Another folder's grant
    /// is read this way, so its entries stay where that folder looks for them.
    fn peek(&mut self, key: &str) -> Result<Option<Vec<u8>>, Error> {
        self.read(key)
    }
}

/// The platform's own credential store: Keychain on macOS, and on Windows
/// Credential Manager, which is only read from and cleared (see
/// [`SealedStore`]).
struct NativeStore {
    store: Option<Arc<keyring_core::api::CredentialStore>>,
    service: &'static str,
}

impl NativeStore {
    fn new(service: &'static str) -> Self {
        Self {
            store: None,
            service,
        }
    }

    fn entry(&mut self, key: &str) -> Result<keyring_core::Entry, Error> {
        if self.store.is_none() {
            #[cfg(target_os = "macos")]
            let store = apple_native_keyring_store::keychain::Store::new();
            #[cfg(windows)]
            let store = windows_native_keyring_store::Store::new();
            // No other platform is supported or has a store.
            #[cfg(not(any(windows, target_os = "macos")))]
            let store: Result<Arc<keyring_core::api::CredentialStore>, _> =
                Err(keyring_core::Error::NoDefaultStore);
            self.store = Some(store.map_err(|error| native_error("open", error))?);
        }
        self.store
            .as_ref()
            .ok_or(Error::Unavailable)?
            .build(self.service, key, None)
            .map_err(|error| native_error("entry", error))
    }
}

impl ProtectedStore for NativeStore {
    fn read(&mut self, key: &str) -> Result<Option<Vec<u8>>, Error> {
        match self.entry(key)?.get_secret() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(native_error("read", error)),
        }
    }
    fn write(&mut self, key: &str, secret: &[u8]) -> Result<(), Error> {
        self.entry(key)?
            .set_secret(secret)
            .map_err(|error| native_error("write", error))
    }
    fn delete(&mut self, key: &str) -> Result<(), Error> {
        match self.entry(key)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(native_error("delete", error)),
        }
    }
}

/// Move native entries only after the new service has retained the bytes.
/// Failed writes keep the old entry usable and are retried on the next read.
#[cfg(any(not(windows), test))]
struct MigratingStore<N, L> {
    current: N,
    legacy: L,
}

#[cfg(any(not(windows), test))]
impl<N: ProtectedStore, L: ProtectedStore> ProtectedStore for MigratingStore<N, L> {
    fn read(&mut self, key: &str) -> Result<Option<Vec<u8>>, Error> {
        if let Some(secret) = self.current.read(key)? {
            return Ok(Some(secret));
        }
        let Some(secret) = self.legacy.read(key)? else {
            return Ok(None);
        };
        let adopted = self.current.write(key, &secret).and_then(|()| {
            if self.current.read(key)?.as_deref() == Some(secret.as_slice()) {
                self.legacy.delete(key)
            } else {
                Err(Error::Verification)
            }
        });
        if let Err(error) = adopted {
            log::warn!("could not migrate a legacy credential entry: {error}");
        }
        Ok(Some(secret))
    }

    fn write(&mut self, key: &str, secret: &[u8]) -> Result<(), Error> {
        self.current.write(key, secret)?;
        // A later token refresh can be the first successful write after a
        // deferred migration. Retire its stale legacy copy only once verified.
        if matches!(self.current.read(key), Ok(Some(saved)) if saved == secret)
            && let Err(error) = self.legacy.delete(key)
        {
            log::warn!("could not retire a verified legacy credential entry: {error}");
        }
        Ok(())
    }

    fn delete(&mut self, key: &str) -> Result<(), Error> {
        let current = self.current.delete(key);
        let legacy = self.legacy.delete(key);
        current.and(legacy)
    }
}

/// Windows keeps grants only as files sealed for this Windows user in the
/// state directory. Credential Manager refused writes on some machines
/// (#748) and dropped entries at restart on others (#815), so it is no
/// longer written. A grant an older version left there, under the current
/// or the pre-rebrand service, is imported once: sealed, read back, and
/// only then deleted from Credential Manager. Saves and sign-out also clear
/// any entry left there, so an older grant cannot outlive its replacement.
#[cfg(any(windows, test))]
struct SealedStore<S, N> {
    sealed: S,
    /// Credential Manager under the current service, then the legacy one.
    old: [N; 2],
}

#[cfg(any(windows, test))]
impl<S: ProtectedStore, N: ProtectedStore> SealedStore<S, N> {
    /// The first grant Credential Manager holds for `key`. An unreadable
    /// entry is reported only when no other one holds the grant.
    fn find_old(&mut self, key: &str) -> Result<Option<Vec<u8>>, Error> {
        let mut failure = None;
        for old in &mut self.old {
            match old.read(key) {
                Ok(Some(secret)) => return Ok(Some(secret)),
                Ok(None) => {}
                Err(error) => failure = failure.or(Some(error)),
            }
        }
        failure.map_or(Ok(None), Err)
    }

    /// Best effort: a leftover entry is never read while a sealed grant or
    /// a revocation marker exists, so failing to delete it is only logged.
    fn clear_old(&mut self, key: &str) {
        for old in &mut self.old {
            if let Err(error) = old.delete(key) {
                log::warn!("could not delete a leftover Credential Manager entry: {error:?}");
            }
        }
    }
}

#[cfg(any(windows, test))]
impl<S: ProtectedStore, N: ProtectedStore> ProtectedStore for SealedStore<S, N> {
    fn read(&mut self, key: &str) -> Result<Option<Vec<u8>>, Error> {
        let sealed_error = match self.sealed.read(key) {
            Ok(Some(secret)) => return Ok(Some(secret)),
            Ok(None) => None,
            Err(Error::Invalid) => Some(Error::Invalid),
            Err(error) => return Err(error),
        };
        let secret = match self.find_old(key) {
            Ok(Some(secret)) => secret,
            Ok(None) => return sealed_error.map_or(Ok(None), Err),
            Err(error) => return Err(sealed_error.unwrap_or(error)),
        };
        let imported = self.sealed.write(key, &secret).and_then(|()| {
            if self.sealed.read(key)?.as_deref() == Some(secret.as_slice()) {
                Ok(())
            } else {
                Err(Error::Verification)
            }
        });
        match imported {
            Ok(()) => {
                log::info!("imported a grant from Credential Manager into the sealed store");
                self.clear_old(key);
            }
            Err(error) => {
                // Credential Manager keeps the grant, and the next read tries again.
                log::warn!("could not import a grant from Credential Manager: {error:?}");
                if sealed_error.is_none() {
                    let _ = self.sealed.delete(key);
                }
            }
        }
        Ok(Some(secret))
    }

    fn write(&mut self, key: &str, secret: &[u8]) -> Result<(), Error> {
        self.sealed.write(key, secret)?;
        if matches!(self.sealed.read(key), Ok(Some(saved)) if saved == secret) {
            self.clear_old(key);
        }
        Ok(())
    }

    fn delete(&mut self, key: &str) -> Result<(), Error> {
        let sealed = self.sealed.delete(key);
        self.clear_old(key);
        sealed
    }

    fn peek(&mut self, key: &str) -> Result<Option<Vec<u8>>, Error> {
        match self.sealed.read(key)? {
            Some(secret) => Ok(Some(secret)),
            None => self.find_old(key),
        }
    }
}

/// Encrypts a secret so only the current user can decrypt it. `context` is
/// bound to the result: a sealed grant opens only under its own key.
#[cfg(any(windows, test))]
trait Sealer: Send {
    fn seal(&self, secret: &[u8], context: &[u8]) -> Result<Vec<u8>, Error>;
    fn open(&self, sealed: &[u8], context: &[u8]) -> Result<Vec<u8>, Error>;
}

/// Sealed grants, one file per key, replaced whole on every write.
#[cfg(any(windows, test))]
struct SealedFiles<S> {
    dir: PathBuf,
    sealer: S,
}

#[cfg(any(windows, test))]
impl<S> SealedFiles<S> {
    const MAGIC: &'static [u8] = b"spotifast-sealed-grant-1\n";

    fn path(&self, key: &str) -> PathBuf {
        // Keys are "<hex profile>:<slot name>"; ':' cannot name a Windows file.
        self.dir.join(format!("{}.sealed", key.replace(':', ".")))
    }

    fn context(key: &str) -> Vec<u8> {
        // This is authenticated encryption context in existing files, not
        // the platform entry's display identity. Changing it loses grants.
        format!("{LEGACY_SERVICE}\n{key}").into_bytes()
    }
}

#[cfg(any(windows, test))]
impl<S: Sealer> ProtectedStore for SealedFiles<S> {
    fn read(&mut self, key: &str) -> Result<Option<Vec<u8>>, Error> {
        let bytes = match std::fs::read(self.path(key)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(Error::Filesystem),
        };
        let sealed = bytes.strip_prefix(Self::MAGIC).ok_or(Error::Invalid)?;
        self.sealer.open(sealed, &Self::context(key)).map(Some)
    }

    fn write(&mut self, key: &str, secret: &[u8]) -> Result<(), Error> {
        let mut bytes = Self::MAGIC.to_vec();
        bytes.extend(self.sealer.seal(secret, &Self::context(key))?);
        fastframe_file::write_private(&self.path(key), bytes).map_err(|_| Error::Filesystem)
    }

    fn delete(&mut self, key: &str) -> Result<(), Error> {
        remove_file(&self.path(key))
    }
}

/// DPAPI with the user's own key: the copy opens only for this Windows user.
#[cfg(windows)]
struct Dpapi;

#[cfg(windows)]
impl Dpapi {
    fn transform(input: &[u8], context: &[u8], seal: bool) -> Result<Vec<u8>, Error> {
        use windows_sys::Win32::Foundation::{GetLastError, LocalFree};
        use windows_sys::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        };
        let blob = |bytes: &[u8]| -> Result<CRYPT_INTEGER_BLOB, Error> {
            Ok(CRYPT_INTEGER_BLOB {
                cbData: u32::try_from(bytes.len()).map_err(|_| Error::Invalid)?,
                pbData: bytes.as_ptr().cast_mut(),
            })
        };
        let input = blob(input)?;
        let entropy = blob(context)?;
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: the input blobs borrow live slices that DPAPI only reads,
        // and on success `output` is a LocalAlloc buffer of `cbData` bytes
        // that is copied and then freed exactly once.
        unsafe {
            let ok = if seal {
                CryptProtectData(
                    &input,
                    std::ptr::null(),
                    &entropy,
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            } else {
                CryptUnprotectData(
                    &input,
                    std::ptr::null_mut(),
                    &entropy,
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            };
            if ok == 0 || output.pbData.is_null() {
                let code = GetLastError();
                log::warn!(
                    "sealed grant {} failed (Windows error code {code})",
                    if seal { "encryption" } else { "decryption" }
                );
                return Err(if seal {
                    Error::Unavailable
                } else {
                    Error::Invalid
                });
            }
            let length = output.cbData as usize;
            let bytes = std::slice::from_raw_parts(output.pbData, length).to_vec();
            // Do not leave a decrypted grant behind in freed memory.
            std::ptr::write_bytes(output.pbData, 0, length);
            LocalFree(output.pbData.cast());
            Ok(bytes)
        }
    }
}

#[cfg(windows)]
impl Sealer for Dpapi {
    fn seal(&self, secret: &[u8], context: &[u8]) -> Result<Vec<u8>, Error> {
        Self::transform(secret, context, true)
    }
    fn open(&self, sealed: &[u8], context: &[u8]) -> Result<Vec<u8>, Error> {
        Self::transform(sealed, context, false)
    }
}

/// The profile a state folder's grants are saved under, when it records one.
const PROFILE_FILE: &str = "credential-profile";
/// The profile a portable folder takes its first grants from (#703).
const ADOPT_FILE: &str = "credential-profile-source";

/// A profile a state folder recorded in `file`. Folders moved by the rename,
/// and portable folders, record one; any other folder's profile is
/// [`profile_of`] its path.
fn recorded_profile(state: &Path, file: &str) -> Option<String> {
    std::fs::read_to_string(state.join(file))
        .ok()
        .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// The profile of a state folder that recorded none: a digest of its path.
fn profile_of(state: &Path) -> String {
    format!("{:x}", Sha256::digest(state.to_string_lossy().as_bytes()))
}

/// Makes `state` record its profile, unless it records one already, so its
/// grants stay reachable when the folder moves to another path: a portable
/// folder on a drive that changes letter, say. Runs before the window opens.
pub fn keep_profile(state: &Path) -> std::io::Result<()> {
    if recorded_profile(state, PROFILE_FILE).is_some() {
        return Ok(());
    }
    fastframe_file::write(&state.join(PROFILE_FILE), profile_of(state))
}

/// Record the old folder's key identity inside a staged migration copy.
/// Never hash the temporary path or rewrite the source profile.
pub(crate) fn preserve_profile(copy: &Path, source: &Path) -> std::io::Result<()> {
    let profile = recorded_profile(source, PROFILE_FILE).unwrap_or_else(|| profile_of(source));
    fastframe_file::write(&copy.join(PROFILE_FILE), profile)
}

/// Gives `copy`, a portable folder's state copied from `source`, a profile
/// of its own, and records `source`'s, whose grants the store saves under
/// the new profile when it first opens. The copy then starts signed in, and
/// the two keep separate entries in the platform store: signing out of one
/// leaves the other signed in.
pub fn adopt_profile(copy: &Path, source: &Path) -> std::io::Result<()> {
    let from = recorded_profile(source, PROFILE_FILE).unwrap_or_else(|| profile_of(source));
    let own: String = (0..4)
        .map(|_| format!("{:016x}", rand::random::<u64>()))
        .collect();
    fastframe_file::write(&copy.join(ADOPT_FILE), from)?;
    fastframe_file::write(&copy.join(PROFILE_FILE), own)
}

type Job = Box<dyn FnOnce(&mut dyn ProtectedStore) + Send>;

struct Inner {
    dirs: AppDirs,
    profile: String,
    generations: [AtomicU64; Slot::ALL.len()],
    // Held only around the tiny local marker files, never a native store call.
    markers: Mutex<()>,
    jobs: mpsc::SyncSender<Job>,
}

#[derive(Clone)]
pub struct Store {
    inner: Arc<Inner>,
}

/// Permission to read/write one grant for one authorization generation.
#[derive(Clone)]
pub struct Lease {
    store: Store,
    slot: Slot,
    generation: u64,
}

#[derive(Serialize, Deserialize)]
struct Marker {
    version: u32,
    revoked: bool,
}

pub struct Loaded {
    pub grant: Option<Grant>,
    pub warning: Option<Error>,
}

impl Store {
    pub fn new(dirs: AppDirs) -> Self {
        #[cfg(windows)]
        let backend = Box::new(SealedStore {
            sealed: SealedFiles {
                dir: dirs.state.join("credential-storage"),
                sealer: Dpapi,
            },
            old: [NativeStore::new(SERVICE), NativeStore::new(LEGACY_SERVICE)],
        });
        #[cfg(not(windows))]
        let backend = Box::new(MigratingStore {
            current: NativeStore::new(SERVICE),
            legacy: NativeStore::new(LEGACY_SERVICE),
        });
        Self::with_backend(dirs, backend)
    }

    #[cfg(test)]
    pub(crate) fn in_memory(dirs: AppDirs) -> Self {
        tests::memory_store(dirs)
    }

    fn with_backend(dirs: AppDirs, mut backend: Box<dyn ProtectedStore>) -> Self {
        let (jobs, receiver) = mpsc::sync_channel::<Job>(16);
        let runtime = tokio::runtime::Handle::try_current().ok();
        let _ = std::thread::Builder::new()
            .name("spotify-credentials".into())
            .spawn(move || {
                let _entered = runtime.as_ref().map(tokio::runtime::Handle::enter);
                while let Ok(job) = receiver.recv() {
                    job(backend.as_mut());
                }
            });
        let profile =
            recorded_profile(&dirs.state, PROFILE_FILE).unwrap_or_else(|| profile_of(&dirs.state));
        let source = recorded_profile(&dirs.state, ADOPT_FILE).filter(|source| *source != profile);
        let store = Self {
            inner: Arc::new(Inner {
                dirs,
                profile,
                generations: std::array::from_fn(|_| AtomicU64::new(0)),
                markers: Mutex::new(()),
                jobs,
            }),
        };
        // First in the queue, so every load sees the adopted grants.
        if let Some(source) = source {
            let adopting = store.clone();
            let _ = store.inner.jobs.try_send(Box::new(move |backend| {
                adopting.adopt(&source, backend);
            }));
        }
        store
    }

    /// Saves the grants of the profile a portable folder was copied from
    /// under its own profile, once (see [`adopt_profile`]). A grant this
    /// folder already has, or revoked, stays as it is. Tried again at the
    /// next start if any grant could not be read or saved.
    fn adopt(&self, source: &str, backend: &mut dyn ProtectedStore) {
        let mut done = true;
        for slot in Slot::ALL {
            let own = format!("{}:{}", self.inner.profile, slot.name());
            let from = format!("{source}:{}", slot.name());
            let adopted = (|| {
                if self.marker(slot)?.is_some_and(|marker| marker.revoked)
                    || backend.read(&own)?.is_some()
                {
                    return Ok(());
                }
                // The source folder still uses its own entries.
                let Some(bytes) = backend.peek(&from)? else {
                    return Ok(());
                };
                backend.write(&own, &bytes)?;
                if backend.read(&own)?.as_deref() != Some(bytes.as_slice()) {
                    return Err(Error::Verification);
                }
                Ok(())
            })();
            match adopted {
                // The source's sealed grant, copied with the folder, has
                // done its job; the source's own entries stay with the source.
                Ok(()) => {
                    let _ = remove_file(
                        &self
                            .inner
                            .dirs
                            .state
                            .join("credential-storage")
                            .join(format!("{source}.{}.sealed", slot.name())),
                    );
                }
                Err(error) => {
                    log::warn!(
                        "could not take over the {} grant of the folder this one was copied from: {error:?}",
                        slot.name()
                    );
                    done = false;
                }
            }
        }
        if done {
            let _ = remove_file(&self.inner.dirs.state.join(ADOPT_FILE));
        }
    }

    pub fn lease(&self, slot: Slot) -> Lease {
        Lease {
            store: self.clone(),
            slot,
            generation: self.inner.generations[slot.index()].load(Ordering::SeqCst),
        }
    }

    /// Invalidate in-flight work before canceling workers or deleting grants.
    pub fn invalidate(&self, slot: Slot) {
        self.inner.generations[slot.index()].fetch_add(1, Ordering::SeqCst);
    }

    /// Persist revocation before contacting the native store. Even a locked
    /// keychain or an interrupted deletion must not sign the user back in.
    pub fn revoke(&self, slot: Slot) -> Result<(), Error> {
        self.invalidate(slot);
        let _guard = self.inner.markers.lock().unwrap_or_else(|p| p.into_inner());
        let marker = self.write_marker(slot, true);
        let legacy = self.remove_legacy(slot);
        marker.and(legacy)
    }

    /// Whether an old plaintext shared-app token is still on disk. A cheap
    /// existence check that never touches the native credential store, so a
    /// revoked slot can retry deleting a file an earlier removal left behind.
    pub fn has_legacy_shared_file(&self) -> bool {
        self.legacy_paths(Slot::Shared)
            .iter()
            .any(|path| path.exists())
    }

    pub fn revoke_spotify(&self) -> Result<(), Error> {
        let mut error = None;
        for slot in Slot::SPOTIFY.into_iter().chain([Slot::Soloist]) {
            if let Err(failure) = self.revoke(slot) {
                error = Some(failure);
            }
        }
        // Sign-out also removes corrupt/partial old combined records, whose
        // client identity cannot be established by a migration reader.
        let legacy = self.inner.dirs.legacy_web_token_file();
        for path in [legacy.clone(), legacy.with_extension("json.tmp")] {
            if let Err(failure) = remove_file(&path) {
                error = Some(failure);
            }
        }
        error.map_or(Ok(()), Err)
    }

    fn marker_path(&self, slot: Slot) -> PathBuf {
        self.inner
            .dirs
            .state
            .join("credential-storage")
            .join(format!("{}.json", slot.name()))
    }

    fn marker(&self, slot: Slot) -> Result<Option<Marker>, Error> {
        match std::fs::read(self.marker_path(slot)) {
            Ok(bytes) => {
                let marker: Marker = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
                if marker.version != 1 {
                    return Err(Error::Invalid);
                }
                Ok(Some(marker))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(Error::Filesystem),
        }
    }

    fn write_marker(&self, slot: Slot, revoked: bool) -> Result<(), Error> {
        let bytes = serde_json::to_vec(&Marker {
            version: 1,
            revoked,
        })
        .map_err(|_| Error::Invalid)?;
        // It holds no secret, but it lives with the credentials, which only
        // their owner reads.
        fastframe_file::write_private(&self.marker_path(slot), bytes).map_err(|_| Error::Filesystem)
    }

    fn legacy_paths(&self, slot: Slot) -> Vec<PathBuf> {
        if matches!(
            slot,
            Slot::SoundCloud | Slot::Friends | Slot::Soloist | Slot::YouTube
        ) {
            return Vec::new();
        }
        if slot == Slot::Proxy {
            let path = self.inner.dirs.proxy_secret_file();
            return vec![path.clone(), path.with_extension("tmp")];
        }
        let dirs = &self.inner.dirs;
        let path = match slot {
            Slot::Shared => dirs.shared_web_token_file(),
            Slot::Personal => dirs.personal_web_token_file(),
            Slot::Playback => dirs.credentials_dir().join("credentials.json"),
            Slot::Proxy => unreachable!("proxy legacy paths handled above"),
            Slot::SoundCloud => unreachable!("SoundCloud has no legacy plaintext grant"),
            Slot::Friends => unreachable!("Friends has no legacy plaintext grant"),
            Slot::Soloist => unreachable!("Soloist has no legacy files"),
            Slot::YouTube => unreachable!("YouTube has no legacy files"),
        };
        let mut paths = vec![path.clone(), path.with_extension("json.tmp")];
        if slot != Slot::Playback {
            // The old combined path belongs to the personal app when it holds
            // the Client ID set up in Settings, and to the retired shared slot
            // otherwise, which only deletes it.
            let legacy = dirs.legacy_web_token_file();
            if StoredToken::load(&legacy).is_some_and(|token| {
                (slot == Slot::Personal) == self.is_personal_client(&token.client_id)
            }) {
                paths.push(legacy.clone());
                paths.push(legacy.with_extension("json.tmp"));
            }
        }
        paths
    }

    /// Whether `client_id` is the personal app's, as saved in settings.
    fn is_personal_client(&self, client_id: &str) -> bool {
        std::fs::read_to_string(self.inner.dirs.settings_file())
            .ok()
            .and_then(|text| serde_json::from_str::<crate::settings::Settings>(&text).ok())
            .and_then(|settings| settings.web_client_id)
            .is_some_and(|personal| personal.trim() == client_id)
    }

    fn remove_legacy(&self, slot: Slot) -> Result<(), Error> {
        let mut result = Ok(());
        for path in self.legacy_paths(slot) {
            if let Err(error) = remove_file(&path) {
                result = Err(error);
            }
        }
        result
    }

    fn legacy_proxy(&self) -> Result<Option<Grant>, Error> {
        let text = match std::fs::read_to_string(self.inner.dirs.settings_file()) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return match self.inner.dirs.proxy_secret_file().try_exists() {
                    Ok(false) => Ok(None),
                    Ok(true) => Err(Error::Invalid),
                    Err(_) => Err(Error::Filesystem),
                };
            }
            Err(_) => return Err(Error::Filesystem),
        };
        let mut settings: crate::settings::Settings =
            serde_json::from_str(&text).map_err(|_| Error::Invalid)?;
        settings.migrate_proxy(&text);
        match std::fs::read_to_string(self.inner.dirs.proxy_secret_file()) {
            Ok(password) => settings.proxy_password = password,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(Error::Filesystem),
        }
        settings
            .proxy_password_record()
            .map(|password| password.map(Grant::Proxy))
            .map_err(|_| Error::Invalid)
    }

    fn legacy(&self, slot: Slot) -> Result<Option<Grant>, Error> {
        if slot == Slot::Proxy {
            return self.legacy_proxy();
        }
        for path in self
            .legacy_paths(slot)
            .into_iter()
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        {
            let bytes = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(Error::Filesystem),
            };
            let grant = if slot == Slot::Playback {
                Grant::Playback(serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?)
            } else {
                Grant::Web(serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?)
            };
            if !grant.valid_for(slot) {
                return Err(Error::Invalid);
            }
            return Ok(Some(grant));
        }
        Ok(None)
    }
}

fn remove_file(path: &Path) -> Result<(), Error> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(Error::Filesystem),
    }
}

impl Lease {
    pub fn current(&self) -> bool {
        self.store.inner.generations[self.slot.index()].load(Ordering::SeqCst) == self.generation
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    fn check(&self) -> Result<(), Error> {
        if self.current() {
            Ok(())
        } else {
            Err(Error::Stale)
        }
    }
    fn key(&self) -> String {
        format!("{}:{}", self.store.inner.profile, self.slot.name())
    }

    fn request<T: Send + 'static>(
        &self,
        guard_generation: bool,
        operation: impl FnOnce(Self, &mut dyn ProtectedStore) -> Result<T, Error> + Send + 'static,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<T, Error>> + Send>> {
        let pending = (|| {
            if guard_generation {
                self.check()?;
            }
            let (sender, receiver) = tokio::sync::oneshot::channel();
            let lease = self.clone();
            self.store
                .inner
                .jobs
                .try_send(Box::new(move |backend| {
                    let result = (if guard_generation {
                        lease.check()
                    } else {
                        Ok(())
                    })
                    .and_then(|()| operation(lease.clone(), backend));
                    let result = result.and_then(|value| {
                        if guard_generation {
                            lease.check()?;
                        }
                        Ok(value)
                    });
                    let _ = sender.send(result);
                }))
                .map_err(|_| Error::Unavailable)?;
            Ok::<_, Error>(receiver)
        })();
        Box::pin(async move {
            tokio::time::timeout(TIMEOUT, pending?)
                .await
                .map_err(|_| Error::Timeout)?
                .map_err(|_| Error::Unavailable)?
        })
    }

    pub async fn load(&self) -> Result<Loaded, Error> {
        self.request(true, |lease, backend| {
            let marker = lease.store.marker(lease.slot)?;
            if marker.as_ref().is_some_and(|marker| marker.revoked) {
                return Ok(Loaded {
                    grant: None,
                    warning: None,
                });
            }
            let existing = backend.read(&lease.key());
            if let Ok(Some(bytes)) = &existing {
                let record: Record = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
                if record.version != 1
                    || record.slot != lease.slot
                    || !record.grant.valid_for(lease.slot)
                {
                    return Err(Error::Invalid);
                }
                let _guard = lease
                    .store
                    .inner
                    .markers
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                lease.check()?;
                lease.store.write_marker(lease.slot, false)?;
                let warning = lease.store.remove_legacy(lease.slot).err();
                return Ok(Loaded {
                    grant: Some(record.grant),
                    warning,
                });
            }
            if marker.is_some() {
                return existing.map(|_| Loaded {
                    grant: None,
                    warning: None,
                });
            }
            let Some(grant) = lease.store.legacy(lease.slot)? else {
                return existing.map(|_| Loaded {
                    grant: None,
                    warning: None,
                });
            };
            // Keep a failed migration recoverable. No new plaintext is written,
            // and the caller must show the warning about persistence.
            let warning = match existing {
                Err(error) => Some(error),
                Ok(_) => lease.save_inner(backend, grant.clone()).err(),
            };
            Ok(Loaded {
                grant: Some(grant),
                warning,
            })
        })
        .await
    }

    fn save_inner(&self, backend: &mut dyn ProtectedStore, grant: Grant) -> Result<(), Error> {
        self.check()?;
        if !grant.valid_for(self.slot) {
            return Err(Error::Invalid);
        }
        let bytes = serde_json::to_vec(&Record {
            version: 1,
            slot: self.slot,
            grant,
        })
        .map_err(|_| Error::Invalid)?;
        self.save_bytes(backend, &bytes)
    }

    fn save_bytes(&self, backend: &mut dyn ProtectedStore, bytes: &[u8]) -> Result<(), Error> {
        self.check()?;
        backend.write(&self.key(), bytes)?;
        if !self.current() {
            // Operations on this store are serialized. No newer write can be
            // erased here; it is still queued behind this one.
            let _ = backend.delete(&self.key());
            return Err(Error::Stale);
        }
        if backend.read(&self.key())?.as_deref() != Some(bytes) {
            return Err(Error::Verification);
        }
        let _guard = self
            .store
            .inner
            .markers
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.check()?;
        self.store.write_marker(self.slot, false)?;
        self.store.remove_legacy(self.slot)
    }

    /// Opaque service secrets use the same protected store, write verification,
    /// generations and revocation markers as Spotify, without a Spotify Grant.
    /// SoundCloud and Friends use this format. Their callers validate bytes.
    pub(crate) async fn load_secret(&self) -> Result<Option<Vec<u8>>, Error> {
        self.request(true, |lease, backend| {
            if !matches!(lease.slot, Slot::SoundCloud | Slot::Friends | Slot::YouTube) {
                return Err(Error::Invalid);
            }
            if lease.store.marker(lease.slot)?.is_some_and(|m| m.revoked) {
                return Ok(None);
            }
            backend.read(&lease.key())
        })
        .await
    }

    pub(crate) async fn save_secret(&self, secret: Vec<u8>) -> Result<(), Error> {
        self.request(true, move |lease, backend| {
            if !matches!(lease.slot, Slot::SoundCloud | Slot::Friends | Slot::YouTube)
                || secret.is_empty()
            {
                return Err(Error::Invalid);
            }
            lease.save_bytes(backend, &secret)
        })
        .await
    }

    /// Call invalidate before taking this lease to reject older authorization
    /// work. The marker reaches disk before deletion, even if the store locks.
    /// Sign-out passes false: its immediately enqueued cleanup must run even
    /// if a new connection begins while it waits. A network result passes true
    /// so stale profile resolution cannot delete a newer session's secret.
    pub(crate) fn clear_secret(
        &self,
        guard_generation: bool,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Error>> + Send>> {
        self.request(guard_generation, move |lease, backend| {
            if !matches!(lease.slot, Slot::SoundCloud | Slot::Friends | Slot::YouTube) {
                return Err(Error::Invalid);
            }
            {
                let _guard = lease
                    .store
                    .inner
                    .markers
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if guard_generation {
                    lease.check()?;
                }
                lease.store.write_marker(lease.slot, true)?;
            }
            backend.delete(&lease.key())
        })
    }

    /// Enqueue immediately so refreshes preserve write order even when callers
    /// await completion outside their token mutex.
    pub fn save(
        &self,
        grant: Grant,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Error>> + Send>> {
        self.request(true, move |lease, backend| lease.save_inner(backend, grant))
    }

    /// Call `Store::revoke` before this. Deletion failure remains visible while
    /// the local revocation marker prevents restoration on the next launch.
    pub fn delete(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Error>> + Send>> {
        // Deletion is enqueued before any replacement write. Run it even if a
        // subsequent authorization increments the generation while it waits.
        self.request(false, |lease, backend| backend.delete(&lease.key()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Debug)]
    struct Platform(&'static str);
    impl std::fmt::Display for Platform {
        fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str(self.0)
        }
    }
    impl std::error::Error for Platform {}
    fn platform(text: &'static str) -> keyring_core::Error {
        keyring_core::Error::PlatformFailure(Box::new(Platform(text)))
    }

    /// Windows error codes reach the log; no other provider text does,
    /// since it may carry the secret (#815).
    #[test]
    fn native_errors_log_windows_codes_and_never_provider_text() {
        assert_eq!(
            describe_native_error(&platform("Windows error code 1312")),
            "platform failure (Windows error code 1312)"
        );
        assert_eq!(
            describe_native_error(&keyring_core::Error::NoStorageAccess(Box::new(Platform(
                "Windows ERROR_NO_SUCH_LOGON_SESSION"
            )))),
            "no storage access (Windows ERROR_NO_SUCH_LOGON_SESSION)"
        );
        for leaky in [
            platform("Windows error code 5 dummy-secret"),
            platform("dummy-secret"),
            keyring_core::Error::BadEncoding(b"dummy-secret".to_vec()),
            keyring_core::Error::Invalid("secret".into(), "dummy-secret".into()),
        ] {
            assert!(!describe_native_error(&leaky).contains("dummy-secret"));
        }
        assert_eq!(native_error("write", platform("x")), Error::Unavailable);
        assert_eq!(
            native_error(
                "write",
                keyring_core::Error::NoStorageAccess(Box::new(Platform("x")))
            ),
            Error::Locked
        );
    }

    #[derive(Default)]
    struct Fake {
        values: HashMap<String, Vec<u8>>,
        read_error: Option<Error>,
        write_error: Option<Error>,
        delete_error: Option<Error>,
        discard_write: bool,
        writes: usize,
        entered: Option<tokio::sync::oneshot::Sender<()>>,
        release: Option<mpsc::Receiver<()>>,
    }
    pub(super) fn memory_store(dirs: AppDirs) -> Store {
        Store::with_backend(
            dirs,
            Box::new(Backend(Arc::new(Mutex::new(Fake::default())))),
        )
    }
    struct Backend(Arc<Mutex<Fake>>);
    impl ProtectedStore for Backend {
        fn read(&mut self, key: &str) -> Result<Option<Vec<u8>>, Error> {
            let fake = self.0.lock().unwrap();
            if let Some(error) = fake.read_error {
                return Err(error);
            }
            Ok(fake.values.get(key).cloned())
        }
        fn write(&mut self, key: &str, value: &[u8]) -> Result<(), Error> {
            let (entered, release) = {
                let mut fake = self.0.lock().unwrap();
                fake.writes += 1;
                if let Some(error) = fake.write_error {
                    return Err(error);
                }
                (fake.entered.take(), fake.release.take())
            };
            if let Some(entered) = entered {
                let _ = entered.send(());
            }
            if let Some(release) = release {
                release.recv().unwrap();
            }
            let mut fake = self.0.lock().unwrap();
            if !fake.discard_write {
                fake.values.insert(key.to_owned(), value.to_vec());
            }
            Ok(())
        }
        fn delete(&mut self, key: &str) -> Result<(), Error> {
            let mut fake = self.0.lock().unwrap();
            if let Some(error) = fake.delete_error {
                return Err(error);
            }
            fake.values.remove(key);
            Ok(())
        }
    }

    struct Fixture {
        dirs: AppDirs,
        fake: Arc<Mutex<Fake>>,
        store: Store,
    }
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = crate::test_dirs::temp_dir().join(format!(
                "spotifast-credential-tests-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let dirs = AppDirs {
                config: root.join("config"),
                state: root.join("state"),
                cache: root.join("cache"),
            };
            dirs.ensure().unwrap();
            let fake = Arc::new(Mutex::new(Fake::default()));
            let store = Store::with_backend(dirs.clone(), Box::new(Backend(fake.clone())));
            Self { dirs, fake, store }
        }
        fn restart(&self) -> Store {
            Store::with_backend(self.dirs.clone(), Box::new(Backend(self.fake.clone())))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.dirs.state.parent().unwrap());
        }
    }

    #[test]
    fn has_legacy_shared_file_follows_the_file_on_disk() {
        let fixture = Fixture::new();
        assert!(!fixture.store.has_legacy_shared_file());
        let path = fixture.dirs.shared_web_token_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{}").unwrap();
        assert!(fixture.store.has_legacy_shared_file());
        std::fs::remove_file(&path).unwrap();
        assert!(!fixture.store.has_legacy_shared_file());
    }

    #[test]
    fn legacy_service_is_retained_until_the_new_entry_is_verified() {
        let current = Arc::new(Mutex::new(Fake::default()));
        let legacy = Arc::new(Mutex::new(Fake::default()));
        let mut backend = MigratingStore {
            current: Backend(current.clone()),
            legacy: Backend(legacy.clone()),
        };
        for slot in Slot::ALL {
            let key = format!("saved-profile:{}", slot.name());
            legacy
                .lock()
                .unwrap()
                .values
                .insert(key.clone(), b"saved grant".to_vec());
            // A refused write, then a store claiming success but losing it.
            current.lock().unwrap().write_error = Some(Error::Locked);
            assert_eq!(backend.read(&key).unwrap().unwrap(), b"saved grant");
            assert!(legacy.lock().unwrap().values.contains_key(&key));
            current.lock().unwrap().write_error = None;
            current.lock().unwrap().discard_write = true;
            assert_eq!(backend.read(&key).unwrap().unwrap(), b"saved grant");
            assert!(legacy.lock().unwrap().values.contains_key(&key));
            current.lock().unwrap().discard_write = false;
            assert_eq!(backend.read(&key).unwrap().unwrap(), b"saved grant");
            assert!(!legacy.lock().unwrap().values.contains_key(&key));
            assert_eq!(current.lock().unwrap().values[&key], b"saved grant");
        }
    }

    #[test]
    fn current_service_wins_and_sign_out_deletes_both_services() {
        let current = Arc::new(Mutex::new(Fake::default()));
        let legacy = Arc::new(Mutex::new(Fake::default()));
        current
            .lock()
            .unwrap()
            .values
            .insert("key".into(), b"new".to_vec());
        legacy
            .lock()
            .unwrap()
            .values
            .insert("key".into(), b"old".to_vec());
        let mut backend = MigratingStore {
            current: Backend(current),
            legacy: Backend(legacy),
        };
        assert_eq!(backend.read("key").unwrap().unwrap(), b"new");
        backend.delete("key").unwrap();
        assert!(backend.read("key").unwrap().is_none());
    }

    #[test]
    fn a_later_successful_save_retires_a_deferred_migration() {
        let current = Arc::new(Mutex::new(Fake::default()));
        let legacy = Arc::new(Mutex::new(Fake::default()));
        legacy
            .lock()
            .unwrap()
            .values
            .insert("key".into(), b"old".to_vec());
        let mut backend = MigratingStore {
            current: Backend(current.clone()),
            legacy: Backend(legacy.clone()),
        };
        current.lock().unwrap().discard_write = true;
        backend.write("key", b"new").unwrap();
        assert!(legacy.lock().unwrap().values.contains_key("key"));
        current.lock().unwrap().discard_write = false;
        backend.write("key", b"new").unwrap();
        assert!(!legacy.lock().unwrap().values.contains_key("key"));
        assert_eq!(backend.read("key").unwrap().unwrap(), b"new");
    }

    #[tokio::test]
    async fn friends_identity_is_protected_and_revoked_independently() {
        let f = Fixture::new();
        let lease = f.store.lease(Slot::Friends);
        lease
            .save_secret(b"dummy-friends-identity".to_vec())
            .await
            .unwrap();
        f.store
            .lease(Slot::Shared)
            .save(web(SHARED_CLIENT))
            .await
            .unwrap();
        f.store.revoke_spotify().unwrap();
        assert_eq!(
            f.restart()
                .lease(Slot::Friends)
                .load_secret()
                .await
                .unwrap(),
            Some(b"dummy-friends-identity".to_vec())
        );
        f.store.invalidate(Slot::Friends);
        assert_eq!(
            lease.save_secret(b"stale-identity".to_vec()).await,
            Err(Error::Stale)
        );
        f.fake.lock().unwrap().delete_error = Some(Error::Locked);
        assert_eq!(
            f.store.lease(Slot::Friends).clear_secret(false).await,
            Err(Error::Locked)
        );
        assert_eq!(
            f.restart()
                .lease(Slot::Friends)
                .load_secret()
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn renamed_profile_restores_every_grant_including_the_soundcloud_token() {
        let old = Fixture::new();
        let grants = [
            web(SHARED_CLIENT),
            web("personal-client"),
            playback(),
            proxy_password(),
            Grant::Soloist(crate::soloist::Key {
                account: "dummy-account".into(),
                value: "dummy-key".into(),
            }),
        ];
        for (slot, grant) in Slot::ALL
            .into_iter()
            .filter(|slot| !matches!(slot, Slot::SoundCloud | Slot::Friends | Slot::YouTube))
            .zip(&grants)
        {
            old.store.lease(slot).save(grant.clone()).await.unwrap();
        }
        old.store
            .lease(Slot::SoundCloud)
            .save_secret(b"dummy-soundcloud-token".to_vec())
            .await
            .unwrap();
        old.store
            .lease(Slot::Friends)
            .save_secret(b"dummy-friends-identity".to_vec())
            .await
            .unwrap();
        old.store
            .lease(Slot::YouTube)
            .save_secret(b"dummy-youtube-grant".to_vec())
            .await
            .unwrap();
        let new: AppDirs =
            fastframe_dirs::Dirs::inside(&old.dirs.state.parent().unwrap().join("renamed")).into();
        crate::migration::profile(&old.dirs, &new).unwrap();
        let current = Arc::new(Mutex::new(Fake::default()));
        let store = Store::with_backend(
            new,
            Box::new(MigratingStore {
                current: Backend(current.clone()),
                legacy: Backend(old.fake.clone()),
            }),
        );
        for (slot, grant) in Slot::ALL
            .into_iter()
            .filter(|slot| !matches!(slot, Slot::SoundCloud | Slot::Friends | Slot::YouTube))
            .zip(grants)
        {
            assert!(store.lease(slot).load().await.unwrap().grant == Some(grant));
        }
        assert_eq!(
            store.lease(Slot::SoundCloud).load_secret().await.unwrap(),
            Some(b"dummy-soundcloud-token".to_vec())
        );
        assert_eq!(
            store.lease(Slot::Friends).load_secret().await.unwrap(),
            Some(b"dummy-friends-identity".to_vec())
        );
        assert_eq!(
            store.lease(Slot::YouTube).load_secret().await.unwrap(),
            Some(b"dummy-youtube-grant".to_vec())
        );
        for slot in Slot::ALL {
            let key = old.store.lease(slot).key();
            assert_eq!(store.lease(slot).key(), key);
            assert!(current.lock().unwrap().values.contains_key(&key));
            assert!(!old.fake.lock().unwrap().values.contains_key(&key));
        }
    }

    /// Any client ID will do for shared access: the slot, not the ID,
    /// says which session a grant belongs to.
    const SHARED_CLIENT: &str = "dummy-shared-client";

    fn web(client: &str) -> Grant {
        Grant::Web(StoredToken {
            client_id: client.into(),
            access_token: "dummy-access".into(),
            refresh_token: "dummy-refresh".into(),
            expires_at: u64::MAX,
            scope: "dummy-scope".into(),
        })
    }
    fn playback() -> Grant {
        Grant::Playback(Credentials { username: Some("dummy-account".into()), auth_data: b"dummy-reusable-grant".to_vec(), auth_type: librespot_protocol::authentication::AuthenticationType::AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS })
    }

    fn copy_tree(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &to.join(entry.file_name()));
            } else {
                std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
            }
        }
    }

    /// #703: a portable folder made from the per-user state keeps the
    /// sign-in saved there, and the installed copy keeps it too.
    #[tokio::test]
    async fn a_portable_copy_of_the_state_keeps_its_sign_in() {
        let fixture = Fixture::new();
        let grant = web(SHARED_CLIENT);
        let lease = fixture.store.lease(Slot::Shared);
        lease.save(grant.clone()).await.unwrap();
        let root = fixture.dirs.state.parent().unwrap();
        let portable = AppDirs {
            config: root.join("portable").join("config"),
            state: root.join("portable").join("state"),
            cache: root.join("portable").join("cache"),
        };
        copy_tree(&fixture.dirs.state, &portable.state);
        adopt_profile(&portable.state, &fixture.dirs.state).unwrap();
        let store = Store::with_backend(portable.clone(), Box::new(Backend(fixture.fake.clone())));
        assert_ne!(store.inner.profile, fixture.store.inner.profile);
        assert!(store.lease(Slot::Shared).load().await.unwrap().grant == Some(grant.clone()));
        // Its own entry now, and the adoption is done.
        let own = format!("{}:shared-web", store.inner.profile);
        assert!(fixture.fake.lock().unwrap().values.contains_key(&own));
        assert!(!portable.state.join(ADOPT_FILE).exists());
        // Signing out of the portable copy leaves the installed one signed in.
        store.revoke_spotify().unwrap();
        store.lease(Slot::Shared).delete().await.unwrap();
        let reopened = Store::with_backend(portable, Box::new(Backend(fixture.fake.clone())));
        assert!(
            reopened
                .lease(Slot::Shared)
                .load()
                .await
                .unwrap()
                .grant
                .is_none()
        );
        let installed = fixture.restart().lease(Slot::Shared).load().await.unwrap();
        assert!(installed.grant == Some(grant));
        assert!(
            !fixture.dirs.state.join(PROFILE_FILE).exists(),
            "the installed state is left as it was"
        );
    }

    /// An adoption that could not save is tried again at the next start.
    #[tokio::test]
    async fn a_failed_adoption_is_tried_again() {
        let fixture = Fixture::new();
        let grant = web(SHARED_CLIENT);
        fixture
            .store
            .lease(Slot::Shared)
            .save(grant.clone())
            .await
            .unwrap();
        let root = fixture.dirs.state.parent().unwrap();
        let portable = AppDirs {
            config: root.join("portable-config"),
            state: root.join("portable-state"),
            cache: root.join("portable-cache"),
        };
        copy_tree(&fixture.dirs.state, &portable.state);
        adopt_profile(&portable.state, &fixture.dirs.state).unwrap();
        fixture.fake.lock().unwrap().write_error = Some(Error::Unavailable);
        let store = Store::with_backend(portable.clone(), Box::new(Backend(fixture.fake.clone())));
        assert!(
            store
                .lease(Slot::Shared)
                .load()
                .await
                .unwrap()
                .grant
                .is_none()
        );
        assert!(portable.state.join(ADOPT_FILE).exists());
        fixture.fake.lock().unwrap().write_error = None;
        let store = Store::with_backend(portable.clone(), Box::new(Backend(fixture.fake.clone())));
        assert!(store.lease(Slot::Shared).load().await.unwrap().grant == Some(grant));
        assert!(!portable.state.join(ADOPT_FILE).exists());
    }

    /// A portable folder records its own profile, so its sign-in survives
    /// the folder moving to another drive, and a recorded one is kept.
    #[tokio::test]
    async fn a_portable_folder_keeps_its_sign_in_when_it_moves() {
        let fixture = Fixture::new();
        keep_profile(&fixture.dirs.state).unwrap();
        let recorded = std::fs::read_to_string(fixture.dirs.state.join(PROFILE_FILE)).unwrap();
        assert_eq!(recorded, fixture.store.inner.profile);
        let grant = web(SHARED_CLIENT);
        fixture
            .store
            .lease(Slot::Shared)
            .save(grant.clone())
            .await
            .unwrap();
        let root = fixture.dirs.state.parent().unwrap();
        let moved = AppDirs {
            config: root.join("moved-config"),
            state: root.join("moved-state"),
            cache: root.join("moved-cache"),
        };
        std::fs::rename(&fixture.dirs.state, &moved.state).unwrap();
        keep_profile(&moved.state).unwrap();
        assert_eq!(
            std::fs::read_to_string(moved.state.join(PROFILE_FILE)).unwrap(),
            recorded
        );
        let store = Store::with_backend(moved, Box::new(Backend(fixture.fake.clone())));
        assert!(store.lease(Slot::Shared).load().await.unwrap().grant == Some(grant));
    }

    #[tokio::test]
    async fn a_recorded_credential_profile_keeps_grants_and_revocation_markers() {
        let fixture = Fixture::new();
        let grant = web(SHARED_CLIENT);
        fixture
            .store
            .lease(Slot::Shared)
            .save(grant.clone())
            .await
            .unwrap();
        fixture.store.revoke(Slot::Playback).unwrap();
        let parent = fixture.dirs.state.parent().unwrap();
        let renamed = AppDirs {
            config: parent.join("new-config"),
            state: parent.join("new-state"),
            cache: parent.join("new-cache"),
        };
        // Profiles moved by the rename record the account identity of their
        // original state folder; grants saved under it must stay reachable.
        std::fs::rename(&fixture.dirs.state, &renamed.state).unwrap();
        std::fs::write(
            renamed.state.join("credential-profile"),
            &fixture.store.inner.profile,
        )
        .unwrap();
        let store = Store::with_backend(renamed, Box::new(Backend(fixture.fake.clone())));
        assert_eq!(store.inner.profile, fixture.store.inner.profile);
        assert!(store.lease(Slot::Shared).load().await.unwrap().grant == Some(grant));
        assert!(
            store
                .lease(Slot::Playback)
                .load()
                .await
                .unwrap()
                .grant
                .is_none()
        );
    }
    fn proxy_password() -> Grant {
        Grant::Proxy(ProxyPassword {
            host: "127.0.0.1".into(),
            port: 8080,
            username: "dummy-user".into(),
            password: " dummy-private-password\n".into(),
        })
    }

    fn write_legacy(path: &Path, grant: &Grant) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let bytes = match grant {
            Grant::Web(token) => serde_json::to_vec(token).unwrap(),
            Grant::Playback(credentials) => serde_json::to_vec(credentials).unwrap(),
            Grant::Proxy(password) => password.password.as_bytes().to_vec(),
            Grant::Soloist(_) => panic!("Soloist has no legacy format"),
        };
        std::fs::write(path, bytes).unwrap();
    }

    fn write_proxy_legacy(f: &Fixture, combined: bool) -> Grant {
        let Grant::Proxy(password) = proxy_password() else {
            unreachable!()
        };
        let settings = crate::settings::Settings {
            proxy_mode: crate::settings::ProxyMode::Http,
            proxy_host: password.host.clone(),
            proxy_port: password.port.to_string(),
            proxy_username: password.username.clone(),
            ..Default::default()
        };
        let mut json = serde_json::to_value(settings).unwrap();
        if combined {
            json["proxy_password"] = password.password.clone().into();
        }
        std::fs::write(f.dirs.settings_file(), serde_json::to_vec(&json).unwrap()).unwrap();
        if !combined {
            std::fs::write(f.dirs.proxy_secret_file(), password.password.as_bytes()).unwrap();
        }
        Grant::Proxy(password)
    }

    #[tokio::test]
    async fn proxy_password_migration_verifies_before_removing_legacy_data() {
        for combined in [false, true] {
            let f = Fixture::new();
            let expected = write_proxy_legacy(&f, combined);
            let settings_before = std::fs::read(f.dirs.settings_file()).unwrap();
            let loaded = f.store.lease(Slot::Proxy).load().await.unwrap();
            assert!(loaded.grant == Some(expected.clone()));
            assert_eq!(loaded.warning, None);
            assert!(!f.dirs.proxy_secret_file().exists());
            // Settings belong to the UI thread. A verified event permits its
            // next atomic save to remove the legacy JSON password.
            assert_eq!(
                std::fs::read(f.dirs.settings_file()).unwrap(),
                settings_before
            );
            assert!(f.restart().lease(Slot::Proxy).load().await.unwrap().grant == Some(expected));
        }
    }

    #[tokio::test]
    async fn a_failed_proxy_migration_retains_the_exact_original_and_can_retry() {
        for combined in [false, true] {
            let f = Fixture::new();
            let expected = write_proxy_legacy(&f, combined);
            let path = if combined {
                f.dirs.settings_file()
            } else {
                f.dirs.proxy_secret_file()
            };
            let before = std::fs::read(&path).unwrap();
            f.fake.lock().unwrap().write_error = Some(Error::Locked);
            let loaded = f.store.lease(Slot::Proxy).load().await.unwrap();
            assert!(
                loaded.grant == Some(expected.clone()),
                "legacy password still serves this session"
            );
            assert_eq!(loaded.warning, Some(Error::Locked));
            assert_eq!(std::fs::read(&path).unwrap(), before);
            f.fake.lock().unwrap().write_error = None;
            let loaded = f.restart().lease(Slot::Proxy).load().await.unwrap();
            assert!(loaded.grant == Some(expected));
            assert_eq!(loaded.warning, None);
        }
    }

    #[tokio::test]
    async fn spotify_sign_out_retains_the_network_password() {
        let f = Fixture::new();
        let password = proxy_password();
        f.store
            .lease(Slot::Proxy)
            .save(password.clone())
            .await
            .unwrap();
        f.store
            .lease(Slot::Shared)
            .save(web(SHARED_CLIENT))
            .await
            .unwrap();
        f.store.revoke_spotify().unwrap();
        let restarted = f.restart();
        assert!(restarted.lease(Slot::Proxy).load().await.unwrap().grant == Some(password));
        assert!(
            restarted
                .lease(Slot::Shared)
                .load()
                .await
                .unwrap()
                .grant
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_failed_proxy_delete_cannot_restore_the_forgotten_password() {
        let f = Fixture::new();
        let password = write_proxy_legacy(&f, true);
        f.store.lease(Slot::Proxy).save(password).await.unwrap();
        f.fake.lock().unwrap().delete_error = Some(Error::Locked);
        f.store.revoke(Slot::Proxy).unwrap();
        assert_eq!(
            f.store.lease(Slot::Proxy).delete().await,
            Err(Error::Locked)
        );
        assert!(
            f.restart()
                .lease(Slot::Proxy)
                .load()
                .await
                .unwrap()
                .grant
                .is_none()
        );
    }

    #[tokio::test]
    async fn soundcloud_secret_is_separate_from_spotify_and_proxy_grants() {
        let f = Fixture::new();
        let secret = b"dummy-soundcloud-session-token".to_vec();
        let lease = f.store.lease(Slot::SoundCloud);
        lease.save_secret(secret.clone()).await.unwrap();
        f.store
            .lease(Slot::Shared)
            .save(web(SHARED_CLIENT))
            .await
            .unwrap();
        f.store.revoke_spotify().unwrap();
        assert_eq!(
            f.restart()
                .lease(Slot::SoundCloud)
                .load_secret()
                .await
                .unwrap(),
            Some(secret)
        );
        f.store.invalidate(Slot::SoundCloud);
        assert_eq!(
            lease.save_secret(b"stale-token".to_vec()).await,
            Err(Error::Stale)
        );
        f.store
            .lease(Slot::SoundCloud)
            .clear_secret(false)
            .await
            .unwrap();
        assert!(!f.fake.lock().unwrap().values.contains_key(&lease.key()));
        assert!(
            f.restart()
                .lease(Slot::SoundCloud)
                .load_secret()
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn failed_soundcloud_delete_is_blocked_by_its_revocation_marker() {
        let f = Fixture::new();
        f.store
            .lease(Slot::SoundCloud)
            .save_secret(b"dummy-soundcloud-session-token".to_vec())
            .await
            .unwrap();
        f.fake.lock().unwrap().delete_error = Some(Error::Locked);
        f.store.invalidate(Slot::SoundCloud);
        assert_eq!(
            f.store.lease(Slot::SoundCloud).clear_secret(false).await,
            Err(Error::Locked)
        );
        assert!(!f.fake.lock().unwrap().values.is_empty());
        f.fake.lock().unwrap().read_error = Some(Error::Locked);
        assert!(
            f.restart()
                .lease(Slot::SoundCloud)
                .load_secret()
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_public_soundcloud_profile_does_not_require_an_unlocked_store() {
        use crate::soundcloud::account::{
            Account, Connection, Profile, ProfileInput, ResolveError, Resolver, SessionToken,
        };

        struct PublicResolver;
        impl Resolver for PublicResolver {
            async fn resolve_profile(&self, _: &ProfileInput) -> Result<Profile, ResolveError> {
                Ok(Profile {
                    user_id: 42,
                    username: "Public Name".into(),
                    permalink: "public-name".into(),
                    avatar: None,
                })
            }
            async fn me(&self, _: &SessionToken) -> Result<Profile, ResolveError> {
                panic!("a public profile must not use a session");
            }
        }

        for previous_session in [false, true] {
            let f = Fixture::new();
            if previous_session {
                f.store
                    .lease(Slot::SoundCloud)
                    .save_secret(b"dummy-soundcloud-session-token".to_vec())
                    .await
                    .unwrap();
            }
            f.fake.lock().unwrap().delete_error = Some(Error::Locked);
            let connected = Connection::begin(&f.store)
                .connect_profile(
                    &PublicResolver,
                    &ProfileInput::parse("public-name").unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(connected.cleanup_warning, Some(Error::Locked));
            assert!(Account::Profile(connected.user).token().is_none());
            assert!(
                f.restart()
                    .lease(Slot::SoundCloud)
                    .load_secret()
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[tokio::test]
    async fn soundcloud_secret_must_verify_before_being_remembered() {
        let f = Fixture::new();
        f.fake.lock().unwrap().discard_write = true;
        assert_eq!(
            f.store
                .lease(Slot::SoundCloud)
                .save_secret(b"dummy-soundcloud-session-token".to_vec())
                .await,
            Err(Error::Verification)
        );
    }

    #[tokio::test]
    async fn a_soundcloud_write_finishing_after_disconnect_cannot_restore_the_token() {
        let f = Fixture::new();
        let (entered, writing) = tokio::sync::oneshot::channel();
        let (release, blocked) = mpsc::channel();
        {
            let mut fake = f.fake.lock().unwrap();
            fake.entered = Some(entered);
            fake.release = Some(blocked);
        }
        let lease = f.store.lease(Slot::SoundCloud);
        let saving = tokio::spawn(async move {
            lease
                .save_secret(b"dummy-soundcloud-session-token".to_vec())
                .await
        });
        writing.await.unwrap();
        f.store.invalidate(Slot::SoundCloud);
        let clearing = f.store.lease(Slot::SoundCloud).clear_secret(false);
        release.send(()).unwrap();
        assert_eq!(saving.await.unwrap(), Err(Error::Stale));
        clearing.await.unwrap();
        assert!(
            f.restart()
                .lease(Slot::SoundCloud)
                .load_secret()
                .await
                .unwrap()
                .is_none()
        );
        assert!(f.fake.lock().unwrap().values.is_empty());
    }

    #[tokio::test]
    async fn soundcloud_disconnect_cleanup_survives_a_new_connection_generation() {
        let f = Fixture::new();
        f.store
            .lease(Slot::SoundCloud)
            .save_secret(b"old-session-token".to_vec())
            .await
            .unwrap();
        f.store.invalidate(Slot::SoundCloud);
        let old = f.store.lease(Slot::SoundCloud);
        let clearing = old.clear_secret(false);
        f.store.invalidate(Slot::SoundCloud);
        clearing.await.unwrap();
        assert!(
            f.store
                .lease(Slot::SoundCloud)
                .load_secret()
                .await
                .unwrap()
                .is_none()
        );
        let replacement = b"replacement-session-token".to_vec();
        f.store
            .lease(Slot::SoundCloud)
            .save_secret(replacement.clone())
            .await
            .unwrap();
        assert_eq!(old.clear_secret(true).await, Err(Error::Stale));
        assert_eq!(
            f.store.lease(Slot::SoundCloud).load_secret().await.unwrap(),
            Some(replacement)
        );
    }

    #[tokio::test]
    #[ignore = "requires an unlocked platform credential store; uses dummy grants only"]
    async fn native_store_round_trip() {
        let f = Fixture::new();
        let key = f.store.lease(Slot::Shared).key();
        tokio::task::spawn_blocking(move || {
            let mut native = NativeStore::new(SERVICE);
            assert_eq!(native.read(&key).unwrap(), None);
            native.write(&key, b"dummy-probe").unwrap();
            assert_eq!(
                native.read(&key).unwrap().as_deref(),
                Some(b"dummy-probe".as_slice())
            );
            native.delete(&key).unwrap();
            assert_eq!(native.read(&key).unwrap(), None);
            let mut legacy = NativeStore::new(LEGACY_SERVICE);
            assert_eq!(legacy.read(&key).unwrap(), None);
            legacy.write(&key, b"dummy-legacy-probe").unwrap();
            let mut migrating = MigratingStore {
                current: native,
                legacy,
            };
            assert_eq!(
                migrating.read(&key).unwrap().as_deref(),
                Some(b"dummy-legacy-probe".as_slice())
            );
            assert_eq!(migrating.legacy.read(&key).unwrap(), None);
            migrating.delete(&key).unwrap();
        })
        .await
        .unwrap();
        let store = Store::new(f.dirs.clone());
        store
            .lease(Slot::SoundCloud)
            .save_secret(b"dummy-soundcloud-session-token".to_vec())
            .await
            .unwrap();
        let grants = [
            web(SHARED_CLIENT),
            web("dummy-personal-client"),
            playback(),
            proxy_password(),
            Grant::Soloist(crate::soloist::Key {
                account: "dummy-account".into(),
                value: "dummy-soloist-key".into(),
            }),
        ];
        for (slot, grant) in Slot::ALL
            .into_iter()
            .filter(|slot| !matches!(slot, Slot::SoundCloud | Slot::Friends | Slot::YouTube))
            .zip(grants.iter())
        {
            store.lease(slot).save(grant.clone()).await.unwrap();
        }
        let restarted = Store::new(f.dirs.clone());
        assert_eq!(
            restarted
                .lease(Slot::SoundCloud)
                .load_secret()
                .await
                .unwrap()
                .as_deref(),
            Some(b"dummy-soundcloud-session-token".as_slice())
        );
        for (slot, grant) in Slot::ALL
            .into_iter()
            .filter(|slot| !matches!(slot, Slot::SoundCloud | Slot::Friends | Slot::YouTube))
            .zip(grants)
        {
            assert!(restarted.lease(slot).load().await.unwrap().grant == Some(grant));
        }
        store.revoke_spotify().unwrap();
        store.revoke(Slot::Proxy).unwrap();
        store.revoke(Slot::SoundCloud).unwrap();
        for slot in Slot::ALL {
            let lease = store.lease(slot);
            lease.delete().await.unwrap();
            assert!(
                lease
                    .request(false, |lease, backend| backend.read(&lease.key()))
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }

    /// Stands in for DPAPI: reversible, and opens only under its own context.
    struct TestSealer;
    impl Sealer for TestSealer {
        fn seal(&self, secret: &[u8], context: &[u8]) -> Result<Vec<u8>, Error> {
            let mut sealed = Sha256::digest(context).to_vec();
            sealed.extend(secret.iter().map(|byte| byte ^ 0x5a));
            Ok(sealed)
        }
        fn open(&self, sealed: &[u8], context: &[u8]) -> Result<Vec<u8>, Error> {
            let secret = sealed
                .strip_prefix(Sha256::digest(context).as_slice())
                .ok_or(Error::Invalid)?;
            Ok(secret.iter().map(|byte| byte ^ 0x5a).collect())
        }
    }

    #[test]
    fn sealed_grants_from_before_the_rebrand_still_open() {
        let fixture = Fixture::new();
        let mut files = sealed_files(&fixture);
        let key = fixture.store.lease(Slot::Playback).key();
        // An old-format fixture, independent of the new writer's constants.
        let mut bytes = b"spotifast-sealed-grant-1\n".to_vec();
        bytes.extend(
            TestSealer
                .seal(
                    b"dummy-saved-grant",
                    format!("rocks.spotifast.Spotifast\n{key}").as_bytes(),
                )
                .unwrap(),
        );
        std::fs::create_dir_all(&files.dir).unwrap();
        std::fs::write(files.path(&key), bytes).unwrap();
        assert_eq!(files.read(&key).unwrap().unwrap(), b"dummy-saved-grant");
    }

    /// The Windows arrangement: sealed files in the fixture's state
    /// directory, and Credential Manager's current and legacy services,
    /// here the fixture's fake and a second one.
    struct Sealed {
        f: Fixture,
        legacy: Arc<Mutex<Fake>>,
    }
    impl Sealed {
        fn new() -> Self {
            Self {
                f: Fixture::new(),
                legacy: Arc::new(Mutex::new(Fake::default())),
            }
        }
        fn backend(&self) -> SealedStore<SealedFiles<TestSealer>, Backend> {
            SealedStore {
                sealed: sealed_files(&self.f),
                old: [Backend(self.f.fake.clone()), Backend(self.legacy.clone())],
            }
        }
        fn store(&self) -> Store {
            Store::with_backend(self.f.dirs.clone(), Box::new(self.backend()))
        }
        fn path(&self, slot: Slot) -> PathBuf {
            sealed_files(&self.f).path(&self.f.store.lease(slot).key())
        }
        fn native_is_empty(&self) -> bool {
            self.f.fake.lock().unwrap().values.is_empty()
                && self.legacy.lock().unwrap().values.is_empty()
        }
    }
    fn sealed_files(f: &Fixture) -> SealedFiles<TestSealer> {
        SealedFiles {
            dir: f.dirs.state.join("credential-storage"),
            sealer: TestSealer,
        }
    }

    #[test]
    fn sealed_files_round_trip_without_plaintext_on_disk() {
        let f = Fixture::new();
        let mut files = sealed_files(&f);
        let key = f.store.lease(Slot::Shared).key();
        assert_eq!(files.read(&key), Ok(None));
        files.write(&key, b"dummy-sealed-grant").unwrap();
        assert_eq!(
            files.read(&key).unwrap().as_deref(),
            Some(b"dummy-sealed-grant".as_slice())
        );
        let path = files.path(&key);
        let on_disk = std::fs::read(&path).unwrap();
        assert!(!on_disk.windows(18).any(|w| w == b"dummy-sealed-grant"));
        assert!(!path.file_name().unwrap().to_string_lossy().contains(':'));
        // A copy moved to another key does not open there.
        let other = f.store.lease(Slot::Personal).key();
        std::fs::write(files.path(&other), &on_disk).unwrap();
        assert_eq!(files.read(&other), Err(Error::Invalid));
        std::fs::write(&path, b"not a sealed grant").unwrap();
        assert_eq!(files.read(&key), Err(Error::Invalid));
        files.delete(&key).unwrap();
        files.delete(&key).unwrap();
        assert_eq!(files.read(&key), Ok(None));
    }

    fn every_grant() -> [Grant; 5] {
        [
            web(SHARED_CLIENT),
            web("dummy-personal-client"),
            playback(),
            proxy_password(),
            Grant::Soloist(crate::soloist::Key {
                account: "dummy-account".into(),
                value: "dummy-soloist-key".into(),
            }),
        ]
    }
    fn grant_slots() -> impl Iterator<Item = Slot> {
        Slot::ALL
            .into_iter()
            .filter(|slot| !matches!(slot, Slot::SoundCloud | Slot::Friends | Slot::YouTube))
    }

    /// Credential Manager refused writes on some machines (#748) and lost
    /// them at restart on others (#815): Windows saves never touch it.
    #[tokio::test]
    async fn windows_saves_go_only_to_the_sealed_store() {
        let s = Sealed::new();
        let store = s.store();
        for (slot, grant) in grant_slots().zip(every_grant()) {
            store.lease(slot).save(grant).await.unwrap();
            assert!(s.path(slot).exists());
        }
        store
            .lease(Slot::SoundCloud)
            .save_secret(b"dummy-soundcloud-token".to_vec())
            .await
            .unwrap();
        assert!(s.path(Slot::SoundCloud).exists());
        assert_eq!(s.f.fake.lock().unwrap().writes, 0);
        assert_eq!(s.legacy.lock().unwrap().writes, 0);
        assert!(s.native_is_empty());
        let restarted = s.store();
        for (slot, grant) in grant_slots().zip(every_grant()) {
            let loaded = restarted.lease(slot).load().await.unwrap();
            assert!(loaded.grant == Some(grant));
            assert_eq!(loaded.warning, None);
        }
        assert_eq!(
            restarted
                .lease(Slot::SoundCloud)
                .load_secret()
                .await
                .unwrap()
                .as_deref(),
            Some(b"dummy-soundcloud-token".as_slice())
        );
    }

    /// A sealed grant is read without asking Credential Manager, so an
    /// unavailable one does not hide it.
    #[tokio::test]
    async fn an_unavailable_credential_manager_does_not_hide_a_sealed_grant() {
        let s = Sealed::new();
        let grant = web(SHARED_CLIENT);
        s.store()
            .lease(Slot::Shared)
            .save(grant.clone())
            .await
            .unwrap();
        s.f.fake.lock().unwrap().read_error = Some(Error::Locked);
        s.legacy.lock().unwrap().read_error = Some(Error::Locked);
        assert!(s.store().lease(Slot::Shared).load().await.unwrap().grant == Some(grant));
    }

    /// A corrupt or undecryptable sealed file falls back to Credential Manager
    /// if a valid older entry is still there, and overwrites the bad file.
    #[tokio::test]
    async fn a_corrupt_sealed_file_falls_back_to_a_credential_manager_grant() {
        let s = Sealed::new();
        let grant = web("dummy-personal-client");
        let bytes = serde_json::to_vec(&Record {
            version: 1,
            slot: Slot::Personal,
            grant: grant.clone(),
        })
        .unwrap();
        let key = s.f.store.lease(Slot::Personal).key();
        let path = s.path(Slot::Personal);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"corrupt sealed file").unwrap();

        // Without a Credential Manager entry, the invalid sealed error stands.
        assert_eq!(
            s.store().lease(Slot::Personal).load().await.err(),
            Some(Error::Invalid)
        );

        // With an older Credential Manager entry, the import recovers and heals the sealed file.
        s.f.fake.lock().unwrap().values.insert(key, bytes);
        assert!(s.store().lease(Slot::Personal).load().await.unwrap().grant == Some(grant.clone()));
        assert!(s.native_is_empty());
        assert!(s.store().lease(Slot::Personal).load().await.unwrap().grant == Some(grant));
    }

    /// Grants older versions saved in Credential Manager, under either
    /// service, are sealed, read back, and only then deleted there.
    #[tokio::test]
    async fn credential_manager_grants_are_imported_once_then_deleted() {
        let s = Sealed::new();
        let grants = every_grant();
        // Every other slot under the current service, the rest under the
        // pre-rebrand one, as the old native store saved them.
        let mut old = [Backend(s.f.fake.clone()), Backend(s.legacy.clone())];
        for (index, (slot, grant)) in grant_slots().zip(&grants).enumerate() {
            let bytes = serde_json::to_vec(&Record {
                version: 1,
                slot,
                grant: grant.clone(),
            })
            .unwrap();
            let key = s.f.store.lease(slot).key();
            old[index % 2].write(&key, &bytes).unwrap();
        }
        let store = s.store();
        for (slot, grant) in grant_slots().zip(grants.iter()) {
            assert!(!s.path(slot).exists());
            let loaded = store.lease(slot).load().await.unwrap();
            assert!(loaded.grant.as_ref() == Some(grant));
            assert_eq!(loaded.warning, None);
            assert!(s.path(slot).exists());
        }
        assert!(s.native_is_empty());
        let restarted = s.store();
        for (slot, grant) in grant_slots().zip(grants) {
            assert!(restarted.lease(slot).load().await.unwrap().grant == Some(grant));
        }
    }

    /// The current service's entry is the one imported, and both go.
    #[test]
    fn the_current_service_wins_an_import_and_both_entries_go() {
        let s = Sealed::new();
        let key = s.f.store.lease(Slot::Shared).key();
        s.f.fake
            .lock()
            .unwrap()
            .values
            .insert(key.clone(), b"dummy-new".to_vec());
        s.legacy
            .lock()
            .unwrap()
            .values
            .insert(key.clone(), b"dummy-old".to_vec());
        let mut backend = s.backend();
        assert_eq!(backend.read(&key).unwrap().unwrap(), b"dummy-new");
        assert!(s.native_is_empty());
        assert_eq!(
            sealed_files(&s.f).read(&key).unwrap().unwrap(),
            b"dummy-new"
        );
    }

    /// An import that cannot be sealed, or does not read back, leaves the
    /// Credential Manager entry for the next read, which tries again.
    #[test]
    fn a_failed_import_keeps_the_credential_manager_entry() {
        let s = Sealed::new();
        let key = s.f.store.lease(Slot::Playback).key();
        s.legacy
            .lock()
            .unwrap()
            .values
            .insert(key.clone(), b"dummy-saved-grant".to_vec());
        // A file where the sealed directory should be makes its writes fail.
        let dir = s.f.dirs.state.join("credential-storage");
        std::fs::write(&dir, b"not a directory").unwrap();
        let mut backend = s.backend();
        assert_eq!(backend.read(&key).unwrap().unwrap(), b"dummy-saved-grant");
        assert!(s.legacy.lock().unwrap().values.contains_key(&key));
        std::fs::remove_file(&dir).unwrap();
        assert_eq!(backend.read(&key).unwrap().unwrap(), b"dummy-saved-grant");
        assert!(s.native_is_empty());
        assert_eq!(
            sealed_files(&s.f).read(&key).unwrap().unwrap(),
            b"dummy-saved-grant"
        );
    }

    /// With nothing sealed, an unreadable Credential Manager is reported,
    /// not taken for a signed-out user, so the grant can still be imported.
    #[tokio::test]
    async fn an_unreadable_credential_manager_is_reported_until_it_imports() {
        let s = Sealed::new();
        let grant = playback();
        let bytes = serde_json::to_vec(&Record {
            version: 1,
            slot: Slot::Playback,
            grant: grant.clone(),
        })
        .unwrap();
        let key = s.f.store.lease(Slot::Playback).key();
        s.legacy.lock().unwrap().values.insert(key, bytes);
        s.f.fake.lock().unwrap().read_error = Some(Error::Locked);
        // The other service still holds the grant.
        assert!(s.store().lease(Slot::Playback).load().await.unwrap().grant == Some(grant));
        assert!(s.native_is_empty());
        assert!(s.path(Slot::Playback).exists());
        // Nothing anywhere but an error: the error stands.
        assert_eq!(
            s.store().lease(Slot::Shared).load().await.err(),
            Some(Error::Locked)
        );
    }

    /// A save clears a grant an older version left in Credential Manager,
    /// so it can never come back in place of the newer one.
    #[tokio::test]
    async fn a_save_clears_a_leftover_credential_manager_entry() {
        let s = Sealed::new();
        let key = s.f.store.lease(Slot::Personal).key();
        for fake in [&s.f.fake, &s.legacy] {
            fake.lock()
                .unwrap()
                .values
                .insert(key.clone(), b"dummy-older-grant".to_vec());
        }
        let new = web("dummy-new-personal-client");
        s.store()
            .lease(Slot::Personal)
            .save(new.clone())
            .await
            .unwrap();
        assert!(s.native_is_empty());
        assert!(s.store().lease(Slot::Personal).load().await.unwrap().grant == Some(new));
    }

    /// Without the sealed store, a save fails; it is not kept anywhere else.
    #[tokio::test]
    async fn a_refused_sealed_write_is_reported() {
        let s = Sealed::new();
        std::fs::write(
            s.f.dirs.state.join("credential-storage"),
            b"not a directory",
        )
        .unwrap();
        assert_eq!(
            s.store().lease(Slot::Shared).save(web(SHARED_CLIENT)).await,
            Err(Error::Filesystem)
        );
        assert_eq!(s.f.fake.lock().unwrap().writes, 0);
        assert_eq!(s.legacy.lock().unwrap().writes, 0);
    }

    /// Sign-out deletes the sealed grant and any Credential Manager entry
    /// left under either service. A leftover that cannot be deleted does
    /// not fail sign-out, and the revocation marker keeps it from returning.
    #[tokio::test]
    async fn sign_out_deletes_sealed_and_leftover_credential_manager_entries() {
        let s = Sealed::new();
        let store = s.store();
        let lease = store.lease(Slot::Shared);
        lease.save(web(SHARED_CLIENT)).await.unwrap();
        for fake in [&s.f.fake, &s.legacy] {
            fake.lock()
                .unwrap()
                .values
                .insert(lease.key(), b"dummy-leftover".to_vec());
        }
        store.revoke_spotify().unwrap();
        lease.delete().await.unwrap();
        assert!(!s.path(Slot::Shared).exists());
        assert!(s.native_is_empty());

        // A grant signed in again after the revocation is restored as usual.
        let grant = web(SHARED_CLIENT);
        store.lease(Slot::Shared).save(grant.clone()).await.unwrap();
        assert!(s.store().lease(Slot::Shared).load().await.unwrap().grant == Some(grant));

        // A leftover Credential Manager cannot delete stays revoked.
        s.legacy
            .lock()
            .unwrap()
            .values
            .insert(lease.key(), b"dummy-leftover".to_vec());
        s.legacy.lock().unwrap().delete_error = Some(Error::Locked);
        store.revoke_spotify().unwrap();
        store.lease(Slot::Shared).delete().await.unwrap();
        assert!(!s.path(Slot::Shared).exists());
        assert!(
            s.store()
                .lease(Slot::Shared)
                .load()
                .await
                .unwrap()
                .grant
                .is_none()
        );
    }

    /// A portable folder takes over a grant its source kept only in
    /// Credential Manager without deleting it there: the source folder
    /// still reads it from that entry.
    #[tokio::test]
    async fn a_portable_copy_leaves_the_source_credential_manager_entry() {
        let s = Sealed::new();
        let grant = web(SHARED_CLIENT);
        let bytes = serde_json::to_vec(&Record {
            version: 1,
            slot: Slot::Shared,
            grant: grant.clone(),
        })
        .unwrap();
        let source = s.f.store.lease(Slot::Shared).key();
        s.f.fake
            .lock()
            .unwrap()
            .values
            .insert(source.clone(), bytes);
        let root = s.f.dirs.state.parent().unwrap();
        let portable = AppDirs {
            config: root.join("portable-config"),
            state: root.join("portable-state"),
            cache: root.join("portable-cache"),
        };
        copy_tree(&s.f.dirs.state, &portable.state);
        adopt_profile(&portable.state, &s.f.dirs.state).unwrap();
        let store = Store::with_backend(
            portable.clone(),
            Box::new(SealedStore {
                sealed: SealedFiles {
                    dir: portable.state.join("credential-storage"),
                    sealer: TestSealer,
                },
                old: [Backend(s.f.fake.clone()), Backend(s.legacy.clone())],
            }),
        );
        assert!(store.lease(Slot::Shared).load().await.unwrap().grant == Some(grant.clone()));
        assert!(!portable.state.join(ADOPT_FILE).exists());
        assert!(s.f.fake.lock().unwrap().values.contains_key(&source));
        assert!(s.store().lease(Slot::Shared).load().await.unwrap().grant == Some(grant));
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_seals_for_this_user_and_this_key_only() {
        let sealed = Dpapi.seal(b"dummy-dpapi-grant", b"context-a").unwrap();
        assert!(!sealed.windows(17).any(|w| w == b"dummy-dpapi-grant"));
        assert_eq!(
            Dpapi.open(&sealed, b"context-a").unwrap(),
            b"dummy-dpapi-grant"
        );
        assert_eq!(Dpapi.open(&sealed, b"context-b"), Err(Error::Invalid));
    }

    #[tokio::test]
    async fn queued_deletion_cannot_erase_a_new_authorization() {
        let f = Fixture::new();
        let old = web("dummy-old-personal-client");
        let new = web("dummy-new-personal-client");
        f.store.lease(Slot::Personal).save(old).await.unwrap();
        f.store.revoke(Slot::Personal).unwrap();
        let deletion = f.store.lease(Slot::Personal).delete();
        f.store.invalidate(Slot::Personal);
        let saving = f.store.lease(Slot::Personal).save(new.clone());
        deletion.await.unwrap();
        saving.await.unwrap();
        assert!(
            f.restart()
                .lease(Slot::Personal)
                .load()
                .await
                .unwrap()
                .grant
                == Some(new)
        );
    }

    #[test]
    fn a_failed_revocation_marker_does_not_prevent_legacy_cleanup() {
        let f = Fixture::new();
        let path = f.dirs.shared_web_token_file();
        write_legacy(&path, &web(SHARED_CLIENT));
        std::fs::write(f.dirs.state.join("credential-storage"), b"not a directory").unwrap();
        assert_eq!(f.store.revoke(Slot::Shared), Err(Error::Filesystem));
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn all_grants_migrate_and_survive_restart_without_plaintext_files() {
        let f = Fixture::new();
        let grants = [web(SHARED_CLIENT), web("dummy-personal-client"), playback()];
        let paths = [
            f.dirs.shared_web_token_file(),
            f.dirs.personal_web_token_file(),
            f.dirs.credentials_dir().join("credentials.json"),
        ];
        for ((slot, grant), path) in Slot::SPOTIFY
            .into_iter()
            .zip(grants.iter())
            .zip(paths.iter())
        {
            write_legacy(path, grant);
            let loaded = f.store.lease(slot).load().await.unwrap();
            assert!(loaded.grant.as_ref() == Some(grant));
            assert_eq!(loaded.warning, None);
            assert!(!path.exists());
            let marker = std::fs::read_to_string(f.store.marker_path(slot)).unwrap();
            assert!(!marker.contains("dummy"));
        }
        let restarted = f.restart();
        for (slot, grant) in Slot::SPOTIFY.into_iter().zip(grants) {
            assert!(restarted.lease(slot).load().await.unwrap().grant == Some(grant));
        }
        assert_eq!(f.fake.lock().unwrap().values.len(), 3);
    }

    #[tokio::test]
    async fn combined_legacy_path_migrates_to_its_client_identity() {
        for (slot, client) in [
            (Slot::Shared, SHARED_CLIENT),
            (Slot::Personal, "dummy-personal-client"),
        ] {
            let f = Fixture::new();
            std::fs::write(
                f.dirs.settings_file(),
                r#"{"web_client_id":"dummy-personal-client"}"#,
            )
            .unwrap();
            let grant = web(client);
            write_legacy(&f.dirs.legacy_web_token_file(), &grant);
            let other = if slot == Slot::Shared {
                Slot::Personal
            } else {
                Slot::Shared
            };
            assert!(f.store.lease(other).load().await.unwrap().grant.is_none());
            assert!(f.store.lease(slot).load().await.unwrap().grant == Some(grant));
            assert!(!f.dirs.legacy_web_token_file().exists());
        }
    }

    /// Siphon no longer knows the client ID shared access was issued
    /// to. A grant saved for it still loads, whatever that ID, and
    /// refreshes with the ID it carries.
    #[tokio::test]
    async fn a_shared_grant_loads_whatever_client_it_was_issued_to() {
        let f = Fixture::new();
        let grant = web("d0000000000000000000000000000001");
        f.store
            .lease(Slot::Shared)
            .save(grant.clone())
            .await
            .unwrap();
        let restarted = Store::with_backend(f.dirs.clone(), Box::new(Backend(f.fake.clone())));
        assert!(restarted.lease(Slot::Shared).load().await.unwrap().grant == Some(grant));
    }

    #[tokio::test]
    async fn failed_migration_keeps_original_and_reports_warning_then_can_retry() {
        let f = Fixture::new();
        let grant = web(SHARED_CLIENT);
        let path = f.dirs.shared_web_token_file();
        write_legacy(&path, &grant);
        f.fake.lock().unwrap().write_error = Some(Error::Locked);
        let loaded = f.store.lease(Slot::Shared).load().await.unwrap();
        assert!(loaded.grant == Some(grant.clone()));
        assert_eq!(loaded.warning, Some(Error::Locked));
        assert!(path.exists());
        assert!(!f.store.marker_path(Slot::Shared).exists());
        f.fake.lock().unwrap().write_error = None;
        let loaded = f.store.lease(Slot::Shared).load().await.unwrap();
        assert!(loaded.grant == Some(grant));
        assert_eq!(loaded.warning, None);
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn migration_requires_read_back_before_removing_original() {
        let f = Fixture::new();
        write_legacy(&f.dirs.shared_web_token_file(), &web(SHARED_CLIENT));
        f.fake.lock().unwrap().discard_write = true;
        let loaded = f.store.lease(Slot::Shared).load().await.unwrap();
        assert_eq!(loaded.warning, Some(Error::Verification));
        assert!(f.dirs.shared_web_token_file().exists());
        assert!(!f.store.marker_path(Slot::Shared).exists());
    }

    #[tokio::test]
    async fn late_write_after_signout_cannot_recreate_grant() {
        let f = Fixture::new();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = mpsc::channel();
        {
            let mut fake = f.fake.lock().unwrap();
            fake.entered = Some(entered_tx);
            fake.release = Some(release_rx);
        }
        let lease = f.store.lease(Slot::Shared);
        let pending_lease = lease.clone();
        let pending = tokio::spawn(async move { pending_lease.save(web(SHARED_CLIENT)).await });
        entered_rx.await.unwrap();
        f.store.revoke_spotify().unwrap();
        assert!(!lease.current());
        release_tx.send(()).unwrap();
        assert_eq!(pending.await.unwrap(), Err(Error::Stale));
        assert!(f.fake.lock().unwrap().values.is_empty());
        assert!(
            f.restart()
                .lease(Slot::Shared)
                .load()
                .await
                .unwrap()
                .grant
                .is_none()
        );
    }

    #[tokio::test]
    async fn failed_native_deletion_remains_revoked_across_restart() {
        let f = Fixture::new();
        f.store
            .lease(Slot::Shared)
            .save(web(SHARED_CLIENT))
            .await
            .unwrap();
        f.fake.lock().unwrap().delete_error = Some(Error::Locked);
        f.store.revoke_spotify().unwrap();
        assert_eq!(
            f.store.lease(Slot::Shared).delete().await,
            Err(Error::Locked)
        );
        assert_eq!(f.fake.lock().unwrap().values.len(), 1);
        // A revoked load must not even require access to the locked service.
        f.fake.lock().unwrap().read_error = Some(Error::Locked);
        assert!(
            f.restart()
                .lease(Slot::Shared)
                .load()
                .await
                .unwrap()
                .grant
                .is_none()
        );
    }

    #[tokio::test]
    async fn revoked_or_protected_slots_never_revive_stale_legacy_files() {
        let f = Fixture::new();
        let grant = web(SHARED_CLIENT);
        f.store
            .lease(Slot::Shared)
            .save(grant.clone())
            .await
            .unwrap();
        f.fake.lock().unwrap().values.clear();
        write_legacy(&f.dirs.shared_web_token_file(), &grant);
        assert!(
            f.restart()
                .lease(Slot::Shared)
                .load()
                .await
                .unwrap()
                .grant
                .is_none()
        );
        f.store.revoke_spotify().unwrap();
        write_legacy(&f.dirs.shared_web_token_file(), &grant);
        assert!(
            f.restart()
                .lease(Slot::Shared)
                .load()
                .await
                .unwrap()
                .grant
                .is_none()
        );
    }

    #[tokio::test]
    async fn signout_removes_partial_and_corrupt_legacy_files_and_can_repeat() {
        let f = Fixture::new();
        let paths = [
            f.dirs.shared_web_token_file(),
            f.dirs.personal_web_token_file(),
            f.dirs.legacy_web_token_file(),
            f.dirs.credentials_dir().join("credentials.json"),
        ];
        for path in &paths {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"corrupt-dummy-grant").unwrap();
            std::fs::write(path.with_extension("json.tmp"), b"partial-dummy-grant").unwrap();
        }
        f.store.revoke_spotify().unwrap();
        f.store.revoke_spotify().unwrap();
        for path in paths {
            assert!(!path.exists());
            assert!(!path.with_extension("json.tmp").exists());
        }
    }

    #[tokio::test]
    async fn profiles_are_isolated_and_invalid_records_are_rejected() {
        let f = Fixture::new();
        let other = Fixture::new();
        let isolated = Store::with_backend(other.dirs.clone(), Box::new(Backend(f.fake.clone())));
        f.store
            .lease(Slot::Shared)
            .save(web(SHARED_CLIENT))
            .await
            .unwrap();
        assert!(
            isolated
                .lease(Slot::Shared)
                .load()
                .await
                .unwrap()
                .grant
                .is_none()
        );
        for bytes in [
            b"not-json".to_vec(),
            serde_json::to_vec(&Record {
                version: 2,
                slot: Slot::Shared,
                grant: web(SHARED_CLIENT),
            })
            .unwrap(),
            serde_json::to_vec(&Record {
                version: 1,
                slot: Slot::Playback,
                grant: playback(),
            })
            .unwrap(),
        ] {
            f.fake
                .lock()
                .unwrap()
                .values
                .insert(f.store.lease(Slot::Shared).key(), bytes);
            assert!(matches!(
                f.store.lease(Slot::Shared).load().await,
                Err(Error::Invalid)
            ));
        }
    }
}
