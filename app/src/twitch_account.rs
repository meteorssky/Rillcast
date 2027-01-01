//! Official Twitch account: token storage, one-time refresh and the device login attempt.
//! These tokens are only ever handed to `TwitchAccount`, never to GQL or usher.

use rillcast_core::credentials::{CredentialError, CredentialStore, SecretToken};
use rillcast_core::platform::{ChannelState, PlatformError};
use rillcast_twitch::account::{
    AccountIdentity, AccountTokens, DeviceLogin, DevicePoll, TwitchAccount,
};
use rillcast_twitch::http::HttpTransport;
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

/// Both tokens share one credential, so a failed write cannot leave a mismatched pair. Twitch
/// tokens are alphanumeric and far below Credential Manager's 2560-byte blob limit.
pub const KEY_TWITCH_ACCOUNT: &str = "twitch_account";

/// Twitch requires hourly validation; the margin covers the longest poll interval (10 min).
const VALIDATE_EVERY: Duration = Duration::from_secs(50 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountError {
    /// No account, or it was signed out or replaced while the request ran.
    SignedOut,
    /// Twitch rejected the refresh token; the stored tokens have been removed.
    Expired,
    Store(CredentialError),
    Request(PlatformError),
}

impl std::fmt::Display for AccountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SignedOut => f.write_str("not signed in"),
            Self::Expired => f.write_str("the sign-in has expired"),
            Self::Store(err) => err.fmt(f),
            Self::Request(err) => err.fmt(f),
        }
    }
}

#[derive(Default)]
struct Shared {
    /// Bumped by sign-in and sign-out; work started in an older epoch may not write or report.
    epoch: u64,
    identity: Option<(AccountIdentity, Instant)>,
}

/// The signed-in account, shared between threads.
pub struct AccountSession<S, T> {
    api: TwitchAccount<T>,
    store: S,
    /// Held only around store access, never across network I/O: the UI thread takes it.
    shared: Mutex<Shared>,
    /// Refresh tokens work once, so refreshes run one at a time. Only worker threads take it.
    refreshing: Mutex<()>,
}

fn lock<V>(mutex: &Mutex<V>) -> MutexGuard<'_, V> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl<S: CredentialStore, T: HttpTransport> AccountSession<S, T> {
    pub fn new(api: TwitchAccount<T>, store: S) -> Self {
        Self {
            api,
            store,
            shared: Mutex::default(),
            refreshing: Mutex::default(),
        }
    }

    pub fn api(&self) -> &TwitchAccount<T> {
        &self.api
    }

    pub fn epoch(&self) -> u64 {
        lock(&self.shared).epoch
    }

    pub fn signed_in(&self) -> bool {
        let _shared = lock(&self.shared);
        matches!(self.read(), Ok(Some(_)))
    }

    pub fn sign_in(&self, tokens: &AccountTokens) -> Result<(), CredentialError> {
        let mut shared = lock(&self.shared);
        shared.epoch += 1;
        shared.identity = None;
        self.write(tokens)
    }

    /// Removes the tokens and returns the access token so that it can be revoked.
    pub fn sign_out(&self) -> Result<Option<SecretToken>, CredentialError> {
        let mut shared = lock(&self.shared);
        shared.epoch += 1;
        shared.identity = None;
        let access = self.read().ok().flatten().map(|t| t.access);
        self.store.delete(KEY_TWITCH_ACCOUNT)?;
        Ok(access)
    }

    /// Who is signed in, validated with Twitch at least hourly. The returned epoch tells whether
    /// the answer still applies.
    pub fn identity(&self) -> Result<(u64, AccountIdentity), AccountError> {
        {
            let shared = lock(&self.shared);
            if let Some((identity, checked)) = &shared.identity
                && checked.elapsed() < VALIDATE_EVERY
            {
                return Ok((shared.epoch, identity.clone()));
            }
        }
        let (epoch, identity) = self.call(|api, access| api.validate(access))?;
        let mut shared = lock(&self.shared);
        if shared.epoch != epoch {
            return Err(AccountError::SignedOut);
        }
        shared.identity = Some((identity.clone(), Instant::now()));
        Ok((epoch, identity))
    }

    pub fn followed_live(&self) -> Result<Vec<ChannelState>, AccountError> {
        let (_, identity) = self.identity()?;
        self.call(|api, access| api.followed_live(access, &identity.user_id))
            .map(|(_, channels)| channels)
    }

    /// Runs `request`, refreshing and retrying once if the access token is rejected.
    fn call<R>(
        &self,
        request: impl Fn(&TwitchAccount<T>, &SecretToken) -> Result<R, PlatformError>,
    ) -> Result<(u64, R), AccountError> {
        let (epoch, access) = {
            let shared = lock(&self.shared);
            let tokens = self.read()?.ok_or(AccountError::SignedOut)?;
            (shared.epoch, tokens.access)
        };
        let result = match request(&self.api, &access) {
            Err(PlatformError::AuthRequired) => {
                let access = self.refreshed(epoch, &access)?;
                request(&self.api, &access)
            }
            other => other,
        };
        result
            .map(|value| (epoch, value))
            .map_err(AccountError::Request)
    }

    /// A usable access token to replace the rejected `stale` one.
    fn refreshed(&self, epoch: u64, stale: &SecretToken) -> Result<SecretToken, AccountError> {
        let _refreshing = lock(&self.refreshing);
        let tokens = {
            let shared = lock(&self.shared);
            if shared.epoch != epoch {
                return Err(AccountError::SignedOut);
            }
            self.read()?.ok_or(AccountError::SignedOut)?
        };
        // Someone else refreshed while this thread waited.
        if tokens.access != *stale {
            return Ok(tokens.access);
        }
        let result = self.api.refresh(&tokens.refresh);
        let mut shared = lock(&self.shared);
        if shared.epoch != epoch {
            drop(shared);
            if let Ok(orphan) = result {
                let _ = self.api.revoke(&orphan.access);
            }
            return Err(AccountError::SignedOut);
        }
        match result {
            Ok(new) => {
                self.write(&new).map_err(AccountError::Store)?;
                Ok(new.access)
            }
            Err(PlatformError::AuthRequired) => {
                // The installed and portable apps share the store, so another process may have
                // used this refresh token first and saved the new pair.
                if let Some(current) = self.read()?
                    && current.access != *stale
                {
                    return Ok(current.access);
                }
                shared.epoch += 1;
                shared.identity = None;
                self.store
                    .delete(KEY_TWITCH_ACCOUNT)
                    .map_err(AccountError::Store)?;
                Err(AccountError::Expired)
            }
            Err(err) => Err(AccountError::Request(err)),
        }
    }

    fn read(&self) -> Result<Option<AccountTokens>, AccountError> {
        let stored = self
            .store
            .get(KEY_TWITCH_ACCOUNT)
            .map_err(AccountError::Store)?;
        Ok(stored.and_then(|value| {
            let (access, refresh) = value.expose().split_once('\n')?;
            Some(AccountTokens {
                access: SecretToken::new(access),
                refresh: SecretToken::new(refresh),
            })
        }))
    }

    fn write(&self, tokens: &AccountTokens) -> Result<(), CredentialError> {
        let value = format!("{}\n{}", tokens.access.expose(), tokens.refresh.expose());
        self.store.set(KEY_TWITCH_ACCOUNT, &SecretToken::new(value))
    }
}

/// The device login in progress. Starting, cancelling or dropping ends the previous attempt.
#[derive(Default)]
pub struct LoginFlow {
    attempt: u64,
    pending: Option<Pending>,
}

struct Pending {
    cancelled: Arc<AtomicBool>,
    login: Option<DeviceLogin>,
}

impl LoginFlow {
    /// Returns the new attempt's number and the flag its thread has to watch.
    pub fn begin(&mut self) -> (u64, Arc<AtomicBool>) {
        self.cancel();
        self.attempt += 1;
        let cancelled = Arc::new(AtomicBool::new(false));
        self.pending = Some(Pending {
            cancelled: Arc::clone(&cancelled),
            login: None,
        });
        (self.attempt, cancelled)
    }

    pub fn cancel(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.cancelled.store(true, Ordering::SeqCst);
        }
    }

    pub fn is_current(&self, attempt: u64) -> bool {
        self.pending.is_some() && self.attempt == attempt
    }

    /// Records the code to show; `false` if this attempt is no longer wanted.
    pub fn started(&mut self, attempt: u64, login: DeviceLogin) -> bool {
        let current = self.is_current(attempt);
        if current && let Some(pending) = &mut self.pending {
            pending.login = Some(login);
        }
        current
    }

    /// Ends the attempt; `false` if it was already cancelled or superseded.
    pub fn finish(&mut self, attempt: u64) -> bool {
        let current = self.is_current(attempt);
        if current {
            self.pending = None;
        }
        current
    }

    pub fn login(&self) -> Option<&DeviceLogin> {
        self.pending.as_ref()?.login.as_ref()
    }

    pub fn waiting(&self) -> bool {
        self.pending.is_some()
    }
}

/// Polls until the user approves. `None` once Twitch ends the login, it expires or `cancelled`
/// is set; failed requests are retried.
pub fn wait_for_approval<T: HttpTransport>(
    api: &TwitchAccount<T>,
    login: &DeviceLogin,
    cancelled: &AtomicBool,
) -> Option<AccountTokens> {
    let deadline = Instant::now() + login.expires_in;
    let interval = login.interval.max(Duration::from_millis(100));
    loop {
        let next = Instant::now() + interval;
        // Short slices so that a cancelled attempt ends promptly.
        while let Some(left) = next.checked_duration_since(Instant::now())
            && !cancelled.load(Ordering::SeqCst)
        {
            std::thread::sleep(left.min(Duration::from_millis(100)));
        }
        if cancelled.load(Ordering::SeqCst) || Instant::now() >= deadline {
            return None;
        }
        match api.poll_device_login(login) {
            Ok(DevicePoll::Authorized(tokens)) => return Some(tokens),
            Ok(DevicePoll::Ended) => return None,
            Ok(DevicePoll::Pending) | Err(_) => {}
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rillcast_core::credentials::MemoryCredentialStore;
    use rillcast_twitch::http::HttpResponse;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;

    /// A made-up Twitch: accepts the access token `valid` and issues `new-access` on refresh.
    #[derive(Default)]
    pub(crate) struct FakeTwitch {
        pub refreshes: Arc<AtomicUsize>,
        pub reject_refresh: bool,
        pub offline: bool,
        /// A refresh signals the first channel and then waits for the second.
        hold: Option<(mpsc::Sender<()>, Mutex<mpsc::Receiver<()>>)>,
        polls: Mutex<Vec<Result<(u16, &'static str), PlatformError>>>,
    }

    const TOKENS: &str = r#"{"access_token":"new-access","refresh_token":"new-refresh",
        "expires_in":14400,"scope":["user:read:follows"],"token_type":"bearer"}"#;

    impl HttpTransport for FakeTwitch {
        fn request(
            &self,
            _method: &str,
            url: &str,
            headers: &[(&str, &str)],
            body: Option<&str>,
        ) -> Result<HttpResponse, PlatformError> {
            if self.offline {
                return Err(PlatformError::Network("offline".into()));
            }
            let reply = |status, body: &str| {
                Ok(HttpResponse {
                    status,
                    body: body.into(),
                })
            };
            if url.ends_with("/oauth2/validate") {
                let valid = headers.iter().any(|(_, v)| v.ends_with("new-access"));
                return if valid {
                    reply(
                        200,
                        r#"{"client_id":"id","login":"me","user_id":"7","scopes":[],"expires_in":100}"#,
                    )
                } else {
                    reply(401, r#"{"status":401,"message":"invalid access token"}"#)
                };
            }
            if body.is_some_and(|b| b.contains("grant_type=refresh_token")) {
                self.refreshes.fetch_add(1, Ordering::SeqCst);
                if let Some((entered, release)) = &self.hold {
                    entered.send(()).unwrap();
                    lock(release).recv().unwrap();
                }
                return if self.reject_refresh {
                    reply(400, r#"{"status":400,"message":"Invalid refresh token"}"#)
                } else {
                    reply(200, TOKENS)
                };
            }
            if url.ends_with("/oauth2/token") {
                let (status, body) = lock(&self.polls).remove(0)?;
                return reply(status, body);
            }
            reply(200, "{}")
        }
    }

    /// Lets a test look at the same store as the session.
    #[derive(Clone, Default)]
    pub(crate) struct SharedStore(pub Arc<MemoryCredentialStore>);

    impl CredentialStore for SharedStore {
        fn get(&self, key: &str) -> Result<Option<SecretToken>, CredentialError> {
            self.0.get(key)
        }
        fn set(&self, key: &str, token: &SecretToken) -> Result<(), CredentialError> {
            self.0.set(key, token)
        }
        fn delete(&self, key: &str) -> Result<(), CredentialError> {
            self.0.delete(key)
        }
    }

    pub(crate) type TestSession = AccountSession<SharedStore, FakeTwitch>;

    pub(crate) fn tokens(access: &str) -> AccountTokens {
        AccountTokens {
            access: SecretToken::new(access),
            refresh: SecretToken::new("old-refresh"),
        }
    }

    /// A session signed in with an access token Twitch no longer accepts.
    pub(crate) fn session(fake: FakeTwitch) -> (TestSession, SharedStore, Arc<AtomicUsize>) {
        let store = SharedStore::default();
        let refreshes = Arc::clone(&fake.refreshes);
        let api = TwitchAccount::with_transport("id", fake);
        let session = AccountSession::new(api, store.clone());
        session.sign_in(&tokens("old-access")).unwrap();
        (session, store, refreshes)
    }

    fn held() -> (FakeTwitch, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered_tx, entered) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let fake = FakeTwitch {
            hold: Some((entered_tx, Mutex::new(release_rx))),
            ..Default::default()
        };
        (fake, entered, release)
    }

    fn stored(session: &TestSession) -> Option<AccountTokens> {
        session.read().unwrap()
    }

    #[test]
    fn a_rejected_access_token_is_refreshed_and_the_call_retried() {
        let (session, _, refreshes) = session(FakeTwitch::default());
        let (_, identity) = session.identity().unwrap();
        assert_eq!(
            (identity.login.as_str(), identity.user_id.as_str()),
            ("me", "7")
        );
        let tokens = stored(&session).unwrap();
        assert_eq!(tokens.access.expose(), "new-access");
        assert_eq!(tokens.refresh.expose(), "new-refresh");
        // Cached: no second validation or refresh.
        session.identity().unwrap();
        assert_eq!(refreshes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn concurrent_callers_refresh_once() {
        let (fake, entered, release) = held();
        let (session, _, refreshes) = session(fake);
        std::thread::scope(|scope| {
            let first = scope.spawn(|| session.identity());
            entered.recv().unwrap();
            let second = scope.spawn(|| session.identity());
            std::thread::sleep(Duration::from_millis(100));
            release.send(()).unwrap();
            assert!(first.join().unwrap().is_ok());
            assert!(second.join().unwrap().is_ok());
        });
        assert_eq!(refreshes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_rejected_refresh_removes_the_tokens() {
        let (session, _, _) = session(FakeTwitch {
            reject_refresh: true,
            ..Default::default()
        });
        assert_eq!(session.identity().unwrap_err(), AccountError::Expired);
        assert!(!session.signed_in());
        assert_eq!(session.identity().unwrap_err(), AccountError::SignedOut);
    }

    #[test]
    fn a_rejected_refresh_keeps_tokens_saved_by_another_process() {
        let (mut fake, entered, release) = held();
        fake.reject_refresh = true;
        let (session, store, _) = session(fake);
        std::thread::scope(|scope| {
            let call = scope.spawn(|| session.identity());
            entered.recv().unwrap();
            let pair = SecretToken::new("new-access\nnew-refresh");
            store.set(KEY_TWITCH_ACCOUNT, &pair).unwrap();
            release.send(()).unwrap();
            assert!(call.join().unwrap().is_ok());
        });
        assert!(session.signed_in());
    }

    #[test]
    fn a_network_failure_keeps_the_tokens() {
        let (session, _, _) = session(FakeTwitch {
            offline: true,
            ..Default::default()
        });
        assert!(matches!(
            session.identity(),
            Err(AccountError::Request(PlatformError::Network(_)))
        ));
        assert_eq!(stored(&session), Some(tokens("old-access")));
    }

    #[test]
    fn signing_out_during_a_refresh_does_not_bring_tokens_back() {
        let (fake, entered, release) = held();
        let (session, _, _) = session(fake);
        std::thread::scope(|scope| {
            let call = scope.spawn(|| session.identity());
            entered.recv().unwrap();
            // Must not wait for the request in flight.
            let revoke = session.sign_out().unwrap();
            assert_eq!(revoke, Some(SecretToken::new("old-access")));
            release.send(()).unwrap();
            assert_eq!(call.join().unwrap().unwrap_err(), AccountError::SignedOut);
        });
        assert!(!session.signed_in());
    }

    #[test]
    fn a_new_login_during_a_refresh_is_not_overwritten() {
        let (fake, entered, release) = held();
        let (session, _, _) = session(fake);
        std::thread::scope(|scope| {
            let call = scope.spawn(|| session.identity());
            entered.recv().unwrap();
            session.sign_in(&tokens("other-access")).unwrap();
            release.send(()).unwrap();
            assert_eq!(call.join().unwrap().unwrap_err(), AccountError::SignedOut);
        });
        assert_eq!(stored(&session), Some(tokens("other-access")));
    }

    fn device_login(expires_in: Duration) -> DeviceLogin {
        DeviceLogin {
            device_code: SecretToken::new("device"),
            user_code: "ABCDEFGH".into(),
            verification_uri: "https://www.twitch.tv/activate".into(),
            interval: Duration::from_millis(100),
            expires_in,
        }
    }

    fn polling(replies: Vec<Result<(u16, &'static str), PlatformError>>) -> Option<AccountTokens> {
        let fake = FakeTwitch {
            polls: Mutex::new(replies),
            ..Default::default()
        };
        let api = TwitchAccount::with_transport("id", fake);
        let login = device_login(Duration::from_secs(60));
        wait_for_approval(&api, &login, &AtomicBool::new(false))
    }

    #[test]
    fn polling_survives_transient_errors_until_approved_or_ended() {
        let pending = Ok((400, r#"{"status":400,"message":"authorization_pending"}"#));
        let approved = polling(vec![
            Err(PlatformError::Network("x".into())),
            pending,
            Ok((200, TOKENS)),
        ]);
        assert_eq!(approved.unwrap().access.expose(), "new-access");
        let invalid = Ok((400, r#"{"status":400,"message":"invalid device code"}"#));
        assert_eq!(polling(vec![invalid]), None);
    }

    #[test]
    fn a_cancelled_or_expired_login_stops_without_asking() {
        let api = TwitchAccount::with_transport("id", FakeTwitch::default());
        let login = device_login(Duration::from_secs(60));
        assert_eq!(
            wait_for_approval(&api, &login, &AtomicBool::new(true)),
            None
        );
        let login = device_login(Duration::ZERO);
        assert_eq!(
            wait_for_approval(&api, &login, &AtomicBool::new(false)),
            None
        );
    }

    #[test]
    fn a_new_or_cancelled_attempt_ends_the_previous_one() {
        let mut flow = LoginFlow::default();
        let (first, first_cancelled) = flow.begin();
        let (second, second_cancelled) = flow.begin();
        assert!(first_cancelled.load(Ordering::SeqCst));
        assert!(!flow.started(first, device_login(Duration::ZERO)));
        assert!(!flow.finish(first));
        assert!(flow.started(second, device_login(Duration::ZERO)));
        assert!(flow.login().is_some());
        flow.cancel();
        assert!(second_cancelled.load(Ordering::SeqCst));
        assert!(!flow.waiting() && !flow.finish(second));
    }
}
