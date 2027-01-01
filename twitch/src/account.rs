//! Official Twitch sign-in (OAuth device code flow for public clients) and the Helix calls made
//! with it. These tokens work only on `id.twitch.tv` and `api.twitch.tv`, never on GQL.

use crate::api::{is_valid_channel_login, percent_encode};
use crate::http::{HttpResponse, HttpTransport, WinHttpTransport};
use rillcast_core::credentials::SecretToken;
use rillcast_core::platform::{ChannelId, ChannelState, Platform, PlatformError, StreamStatus};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// Public client ID of the registered Rillcast application (not a secret).
pub const CLIENT_ID: &str = "5pjgb41em1v15c7ajb55l9hdes1zss";

const SCOPES: &str = "user:read:follows";
const DEVICE_URL: &str = "https://id.twitch.tv/oauth2/device";
const TOKEN_URL: &str = "https://id.twitch.tv/oauth2/token";
const VALIDATE_URL: &str = "https://id.twitch.tv/oauth2/validate";
const REVOKE_URL: &str = "https://id.twitch.tv/oauth2/revoke";
const FOLLOWED_URL: &str = "https://api.twitch.tv/helix/streams/followed";
const USERS_URL: &str = "https://api.twitch.tv/helix/users";
const MAX_FOLLOWED_PAGES: usize = 20;

/// A started device login, waiting for the user to approve it in the browser.
#[derive(Debug, Clone)]
pub struct DeviceLogin {
    pub device_code: SecretToken,
    pub user_code: String,
    /// Always an `https://www.twitch.tv/` URL.
    pub verification_uri: String,
    pub interval: Duration,
    pub expires_in: Duration,
}

/// Tokens of the signed-in account. The refresh token can be used only once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountTokens {
    pub access: SecretToken,
    pub refresh: SecretToken,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevicePoll {
    Pending,
    Authorized(AccountTokens),
    /// Denied, expired or already used; the login has to be started again.
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountIdentity {
    pub user_id: String,
    pub login: String,
}

pub struct TwitchAccount<T = WinHttpTransport> {
    client_id: String,
    transport: T,
}

impl TwitchAccount<WinHttpTransport> {
    pub fn new(client_id: impl Into<String>) -> Self {
        Self::with_transport(client_id, WinHttpTransport)
    }
}

impl<T: HttpTransport> TwitchAccount<T> {
    pub fn with_transport(client_id: impl Into<String>, transport: T) -> Self {
        Self {
            client_id: client_id.into(),
            transport,
        }
    }

    pub fn start_device_login(&self) -> Result<DeviceLogin, PlatformError> {
        #[derive(Deserialize)]
        struct Resp {
            device_code: String,
            user_code: String,
            verification_uri: String,
            expires_in: u64,
            interval: Option<u64>,
        }
        if self.client_id.is_empty() {
            return Err(PlatformError::Network(
                "Twitch client ID is not configured".into(),
            ));
        }
        let resp = self.post_form(
            DEVICE_URL,
            &[("client_id", &self.client_id), ("scopes", SCOPES)],
        )?;
        if resp.status != 200 {
            return Err(status_error("device login", resp.status));
        }
        let body: Resp = parse_json(&resp.body, "device login")?;
        if body.device_code.is_empty()
            || body.user_code.is_empty()
            || !body.verification_uri.starts_with("https://www.twitch.tv/")
        {
            return Err(PlatformError::Parse(
                "invalid Twitch device login response".into(),
            ));
        }
        Ok(DeviceLogin {
            device_code: SecretToken::new(body.device_code),
            user_code: body.user_code,
            verification_uri: body.verification_uri,
            interval: Duration::from_secs(body.interval.unwrap_or(5).max(1)),
            expires_in: Duration::from_secs(body.expires_in),
        })
    }

    pub fn poll_device_login(&self, login: &DeviceLogin) -> Result<DevicePoll, PlatformError> {
        // Every transport failure is reported as `Network` so that the caller keeps polling.
        let resp = self
            .post_form(
                TOKEN_URL,
                &[
                    ("client_id", &self.client_id),
                    ("scopes", SCOPES),
                    ("device_code", login.device_code.expose()),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ],
            )
            .map_err(|_| PlatformError::Network("device login poll failed".into()))?;
        match resp.status {
            200 => parse_tokens(&resp.body).map(DevicePoll::Authorized),
            400 if has_message(&resp.body, "authorization_pending")
                || has_message(&resp.body, "slow_down") =>
            {
                Ok(DevicePoll::Pending)
            }
            400 | 401 | 403 => Ok(DevicePoll::Ended),
            status => Err(status_error("device login poll", status)),
        }
    }

    /// `AuthRequired` means Twitch rejected the refresh token and the user has to sign in again.
    pub fn refresh(&self, refresh: &SecretToken) -> Result<AccountTokens, PlatformError> {
        let resp = self.post_form(
            TOKEN_URL,
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh.expose()),
                ("client_id", &self.client_id),
            ],
        )?;
        match resp.status {
            200 => parse_tokens(&resp.body),
            // The status alone is not enough: a bad client ID must not sign the user out.
            400 | 401 if has_message(&resp.body, "Invalid refresh token") => {
                Err(PlatformError::AuthRequired)
            }
            status => Err(status_error("token refresh", status)),
        }
    }

    /// `AuthRequired` means the access token is no longer valid.
    pub fn validate(&self, access: &SecretToken) -> Result<AccountIdentity, PlatformError> {
        #[derive(Deserialize)]
        struct Resp {
            user_id: Option<String>,
            login: Option<String>,
        }
        let auth = format!("OAuth {}", access.expose());
        let resp = self.send("GET", VALIDATE_URL, &[("Authorization", &auth)], None)?;
        match resp.status {
            200 => {
                let body: Resp = parse_json(&resp.body, "token validation")?;
                match (body.user_id, body.login) {
                    (Some(user_id), Some(login)) if !user_id.is_empty() && !login.is_empty() => {
                        Ok(AccountIdentity { user_id, login })
                    }
                    _ => Err(PlatformError::Parse(
                        "Twitch token has no user identity".into(),
                    )),
                }
            }
            401 => Err(PlatformError::AuthRequired),
            status => Err(status_error("token validation", status)),
        }
    }

    pub fn revoke(&self, access: &SecretToken) -> Result<(), PlatformError> {
        let resp = self.post_form(
            REVOKE_URL,
            &[("client_id", &self.client_id), ("token", access.expose())],
        )?;
        match resp.status {
            200 => Ok(()),
            400 if has_message(&resp.body, "Invalid token") => Ok(()),
            status => Err(status_error("token revocation", status)),
        }
    }

    /// Live channels followed by `user_id`. `AuthRequired` means the access token is invalid.
    pub fn followed_live(
        &self,
        access: &SecretToken,
        user_id: &str,
    ) -> Result<Vec<ChannelState>, PlatformError> {
        #[derive(Deserialize)]
        struct Page {
            data: Vec<Stream>,
            pagination: Option<Pagination>,
        }
        #[derive(Deserialize)]
        struct Pagination {
            cursor: Option<String>,
        }
        #[derive(Deserialize)]
        struct Stream {
            user_id: String,
            user_login: String,
            user_name: Option<String>,
            title: Option<String>,
            viewer_count: Option<u64>,
        }

        let auth = format!("Bearer {}", access.expose());
        let headers = [
            ("Authorization", auth.as_str()),
            ("Client-Id", self.client_id.as_str()),
        ];
        let first_url = format!(
            "{FOLLOWED_URL}?user_id={}&first=100",
            percent_encode(user_id)
        );
        let mut url = first_url.clone();
        let mut live: Vec<(String, ChannelState)> = Vec::new();
        // The list is ordered by viewers, so a channel can move onto a second page mid-way.
        let mut seen_users = HashSet::new();
        let mut seen_cursors = HashSet::new();
        for _ in 0..MAX_FOLLOWED_PAGES {
            let resp = self.send("GET", &url, &headers, None)?;
            match resp.status {
                200 => {}
                401 => return Err(PlatformError::AuthRequired),
                status => return Err(status_error("followed streams", status)),
            }
            let page: Page = parse_json(&resp.body, "followed streams")?;
            for stream in page.data {
                if !is_valid_channel_login(&stream.user_login)
                    || !seen_users.insert(stream.user_id.clone())
                {
                    continue;
                }
                let state = ChannelState {
                    channel: ChannelId::new(Platform::Twitch, stream.user_login.as_str()),
                    display_name: stream.user_name.unwrap_or(stream.user_login),
                    title: stream.title.unwrap_or_default(),
                    status: StreamStatus::Live,
                    viewer_count: stream.viewer_count,
                    avatar_url: None,
                    raid_target: None,
                };
                live.push((stream.user_id, state));
            }
            match page.pagination.and_then(|p| p.cursor) {
                Some(cursor) if !cursor.is_empty() && seen_cursors.insert(cursor.clone()) => {
                    url = format!("{first_url}&after={}", percent_encode(&cursor));
                }
                _ => break,
            }
        }

        let mut avatars = HashMap::new();
        for batch in live.chunks(100) {
            // Avatars are decoration: a failed batch leaves them empty.
            if let Ok(found) = self.avatars(&headers, batch.iter().map(|(id, _)| id.as_str())) {
                avatars.extend(found);
            }
        }
        Ok(live
            .into_iter()
            .map(|(id, mut state)| {
                state.avatar_url = avatars.remove(&id);
                state
            })
            .collect())
    }

    /// `user ID -> avatar URL` for at most 100 users.
    fn avatars<'a>(
        &self,
        headers: &[(&str, &str)],
        ids: impl Iterator<Item = &'a str>,
    ) -> Result<HashMap<String, String>, PlatformError> {
        #[derive(Deserialize)]
        struct Resp {
            data: Vec<User>,
        }
        #[derive(Deserialize)]
        struct User {
            id: String,
            profile_image_url: Option<String>,
        }
        let query: Vec<String> = ids.map(|id| format!("id={}", percent_encode(id))).collect();
        let url = format!("{USERS_URL}?{}", query.join("&"));
        let resp = self.send("GET", &url, headers, None)?;
        if resp.status != 200 {
            return Err(status_error("users", resp.status));
        }
        let body: Resp = parse_json(&resp.body, "users")?;
        Ok(body
            .data
            .into_iter()
            .filter_map(|user| {
                let url = user.profile_image_url?;
                url.starts_with("https://").then_some((user.id, url))
            })
            .collect())
    }

    fn post_form(&self, url: &str, fields: &[(&str, &str)]) -> Result<HttpResponse, PlatformError> {
        let body: Vec<String> = fields
            .iter()
            .map(|(key, value)| format!("{key}={}", percent_encode(value)))
            .collect();
        self.send(
            "POST",
            url,
            &[("Content-Type", "application/x-www-form-urlencoded")],
            Some(&body.join("&")),
        )
    }

    /// Transport error text is replaced because it could quote the request.
    fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<HttpResponse, PlatformError> {
        self.transport
            .request(method, url, headers, body)
            .map_err(|error| match error {
                PlatformError::Timeout => PlatformError::Timeout,
                PlatformError::Parse(_) => {
                    PlatformError::Parse("unreadable Twitch response".into())
                }
                _ => PlatformError::Network("Twitch request failed".into()),
            })
    }
}

fn status_error(what: &str, status: u16) -> PlatformError {
    PlatformError::Network(format!("Twitch {what} status {status}"))
}

/// The serde error is dropped because it can quote the response body.
fn parse_json<R: DeserializeOwned>(body: &str, what: &str) -> Result<R, PlatformError> {
    serde_json::from_str(body)
        .map_err(|_| PlatformError::Parse(format!("invalid Twitch {what} JSON")))
}

/// Twitch puts the reason of a rejected OAuth request in `message` (RFC 8628 uses `error`).
fn has_message(body: &str, expected: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return false;
    };
    ["message", "error"].iter().any(|key| {
        value[key]
            .as_str()
            .is_some_and(|text| text.eq_ignore_ascii_case(expected))
    })
}

fn parse_tokens(body: &str) -> Result<AccountTokens, PlatformError> {
    #[derive(Deserialize)]
    struct Resp {
        access_token: String,
        refresh_token: String,
    }
    let tokens: Resp = parse_json(body, "token")?;
    if tokens.access_token.is_empty() || tokens.refresh_token.is_empty() {
        return Err(PlatformError::Parse("empty Twitch token".into()));
    }
    Ok(AccountTokens {
        access: SecretToken::new(tokens.access_token),
        refresh: SecretToken::new(tokens.refresh_token),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    struct Request {
        method: String,
        url: String,
        headers: Vec<(String, String)>,
        body: Option<String>,
    }

    impl Request {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        }
    }

    #[derive(Default)]
    struct Mock {
        responses: RefCell<VecDeque<Result<HttpResponse, PlatformError>>>,
        requests: RefCell<Vec<Request>>,
    }

    impl HttpTransport for Mock {
        fn request(
            &self,
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            body: Option<&str>,
        ) -> Result<HttpResponse, PlatformError> {
            assert!(
                url.starts_with("https://id.twitch.tv/")
                    || url.starts_with("https://api.twitch.tv/"),
                "request left the official hosts"
            );
            self.requests.borrow_mut().push(Request {
                method: method.into(),
                url: url.into(),
                headers: headers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                body: body.map(str::to_string),
            });
            self.responses
                .borrow_mut()
                .pop_front()
                .expect("unexpected request")
        }
    }

    fn ok(status: u16, body: impl Into<String>) -> Result<HttpResponse, PlatformError> {
        Ok(HttpResponse {
            status,
            body: body.into(),
        })
    }

    fn client(
        responses: impl IntoIterator<Item = Result<HttpResponse, PlatformError>>,
    ) -> TwitchAccount<Mock> {
        TwitchAccount::with_transport(
            "client id",
            Mock {
                responses: RefCell::new(responses.into_iter().collect()),
                requests: RefCell::default(),
            },
        )
    }

    fn requests(account: &TwitchAccount<Mock>) -> std::cell::Ref<'_, Vec<Request>> {
        account.transport.requests.borrow()
    }

    fn secret(value: &str) -> SecretToken {
        SecretToken::new(value)
    }

    fn login() -> DeviceLogin {
        DeviceLogin {
            device_code: secret("dev/code+1"),
            user_code: "ABCDEFGH".into(),
            verification_uri: "https://www.twitch.tv/activate".into(),
            interval: Duration::from_secs(5),
            expires_in: Duration::from_secs(1800),
        }
    }

    fn message(status: u16, text: &str) -> Result<HttpResponse, PlatformError> {
        ok(
            status,
            format!(r#"{{"status":{status},"message":"{text}"}}"#),
        )
    }

    const TOKENS: &str = r#"{"access_token":"new-access","refresh_token":"new-refresh","expires_in":14400,"scope":["user:read:follows"],"token_type":"bearer"}"#;

    fn device_body(uri: &str, interval: &str) -> String {
        format!(
            r#"{{"device_code":"made-up-device","user_code":"ABCDEFGH","verification_uri":"{uri}","expires_in":1800{interval}}}"#
        )
    }

    fn assert_form(request: &Request, url: &str, body: &str) {
        assert_eq!(request.method, "POST");
        assert_eq!(request.url, url);
        assert_eq!(
            request.header("Content-Type"),
            Some("application/x-www-form-urlencoded")
        );
        assert_eq!(request.body.as_deref(), Some(body));
    }

    #[test]
    fn start_sends_encoded_form_and_reads_login() {
        let uri = "https://www.twitch.tv/activate?public=true&device-code=ABCDEFGH";
        let account = client([ok(200, device_body(uri, r#","interval":7"#))]);
        let got = account.start_device_login().unwrap();
        assert_eq!(got.device_code, secret("made-up-device"));
        assert_eq!(got.user_code, "ABCDEFGH");
        assert_eq!(got.verification_uri, uri);
        assert_eq!(got.interval, Duration::from_secs(7));
        assert_eq!(got.expires_in, Duration::from_secs(1800));
        assert!(!format!("{got:?}").contains("made-up-device"));
        assert_form(
            &requests(&account)[0],
            DEVICE_URL,
            "client_id=client%20id&scopes=user%3Aread%3Afollows",
        );
    }

    #[test]
    fn start_defaults_and_clamps_interval() {
        for (interval, secs) in [("", 5), (r#","interval":0"#, 1)] {
            let body = device_body("https://www.twitch.tv/activate", interval);
            let got = client([ok(200, body)]).start_device_login().unwrap();
            assert_eq!(got.interval, Duration::from_secs(secs));
        }
    }

    #[test]
    fn start_rejects_missing_client_id_and_bad_responses() {
        let account = TwitchAccount::with_transport("", Mock::default());
        assert!(account.start_device_login().is_err());
        assert!(requests(&account).is_empty());

        for uri in [
            "http://www.twitch.tv/activate",
            "https://www.twitch.tv.evil.example/activate",
            "https://evil.example/https://www.twitch.tv/",
        ] {
            let account = client([ok(200, device_body(uri, ""))]);
            assert!(matches!(
                account.start_device_login(),
                Err(PlatformError::Parse(_))
            ));
        }
        assert!(matches!(
            client([ok(400, "{}")]).start_device_login(),
            Err(PlatformError::Network(_))
        ));
        assert!(matches!(
            client([ok(200, "nope")]).start_device_login(),
            Err(PlatformError::Parse(_))
        ));
    }

    #[test]
    fn poll_authorized_sends_device_grant() {
        let account = client([ok(200, TOKENS)]);
        let got = account.poll_device_login(&login()).unwrap();
        let DevicePoll::Authorized(tokens) = &got else {
            panic!("not authorized");
        };
        assert_eq!(tokens.access, secret("new-access"));
        assert_eq!(tokens.refresh, secret("new-refresh"));
        let debug = format!("{got:?}{:?}", login());
        for hidden in ["new-access", "new-refresh", "dev/code+1"] {
            assert!(!debug.contains(hidden));
        }
        assert_form(
            &requests(&account)[0],
            TOKEN_URL,
            "client_id=client%20id&scopes=user%3Aread%3Afollows&device_code=dev%2Fcode%2B1\
             &grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code",
        );
    }

    #[test]
    fn poll_maps_statuses() {
        let poll = |response| client([response]).poll_device_login(&login());
        for text in ["authorization_pending", "slow_down"] {
            assert_eq!(poll(message(400, text)), Ok(DevicePoll::Pending));
        }
        assert_eq!(
            poll(ok(400, r#"{"error":"slow_down"}"#)),
            Ok(DevicePoll::Pending)
        );
        for status in [400, 401, 403] {
            assert_eq!(
                poll(message(status, "invalid device code")),
                Ok(DevicePoll::Ended)
            );
        }
        for status in [429, 500, 503] {
            assert!(matches!(
                poll(ok(status, "")),
                Err(PlatformError::Network(_))
            ));
        }
        for error in [
            PlatformError::Network("x".into()),
            PlatformError::Timeout,
            PlatformError::Parse("x".into()),
        ] {
            assert!(matches!(poll(Err(error)), Err(PlatformError::Network(_))));
        }
    }

    #[test]
    fn refresh_rotates_tokens() {
        let account = client([ok(200, TOKENS)]);
        let got = account.refresh(&secret("old&refresh=1")).unwrap();
        assert_eq!(got.refresh, secret("new-refresh"));
        assert_form(
            &requests(&account)[0],
            TOKEN_URL,
            "grant_type=refresh_token&refresh_token=old%26refresh%3D1&client_id=client%20id",
        );
    }

    #[test]
    fn refresh_requires_sign_in_only_for_a_rejected_token() {
        let refresh = |response| client([response]).refresh(&secret("old"));
        for status in [400, 401] {
            assert_eq!(
                refresh(message(status, "Invalid refresh token")),
                Err(PlatformError::AuthRequired)
            );
        }
        for response in [
            message(400, "invalid client"),
            message(401, "invalid client secret"),
            ok(400, "not json"),
            ok(429, ""),
            ok(500, ""),
            ok(200, "not json"),
            ok(200, r#"{"access_token":"a"}"#),
            ok(200, r#"{"access_token":"a","refresh_token":""}"#),
            Err(PlatformError::Network("x".into())),
        ] {
            let error = refresh(response).unwrap_err();
            assert_ne!(error, PlatformError::AuthRequired);
        }
    }

    #[test]
    fn validate_reads_identity() {
        let account = client([ok(200, r#"{"user_id":"42","login":"viewer"}"#)]);
        let got = account.validate(&secret("tok")).unwrap();
        assert_eq!((got.user_id.as_str(), got.login.as_str()), ("42", "viewer"));
        let sent = requests(&account);
        assert_eq!(sent[0].method, "GET");
        assert_eq!(sent[0].url, VALIDATE_URL);
        assert_eq!(sent[0].header("Authorization"), Some("OAuth tok"));
        assert_eq!(sent[0].body, None);
    }

    #[test]
    fn validate_maps_failures() {
        let validate = |response| client([response]).validate(&secret("tok"));
        assert_eq!(validate(ok(401, "")), Err(PlatformError::AuthRequired));
        for body in [
            r#"{"login":"viewer"}"#,
            r#"{"user_id":null,"login":"viewer"}"#,
            r#"{"user_id":"42","login":null}"#,
            r#"{"user_id":"42"}"#,
        ] {
            assert!(matches!(
                validate(ok(200, body)),
                Err(PlatformError::Parse(_))
            ));
        }
        assert!(matches!(
            validate(ok(500, "")),
            Err(PlatformError::Network(_))
        ));
    }

    #[test]
    fn revoke_accepts_already_invalid_token() {
        let account = client([ok(200, "")]);
        account.revoke(&secret("a+b")).unwrap();
        assert_form(
            &requests(&account)[0],
            REVOKE_URL,
            "client_id=client%20id&token=a%2Bb",
        );
        let revoke = |response| client([response]).revoke(&secret("tok"));
        assert_eq!(revoke(message(400, "Invalid token")), Ok(()));
        assert!(revoke(message(400, "missing client id")).is_err());
        assert!(revoke(ok(500, "")).is_err());
    }

    fn page(ids: std::ops::Range<u32>, cursor: &str) -> Result<HttpResponse, PlatformError> {
        let data: Vec<String> = ids
            .map(|i| {
                format!(
                    r#"{{"user_id":"{i}","user_login":"User{i}","user_name":"Name{i}","title":"t{i}","viewer_count":{i},"type":"live"}}"#
                )
            })
            .collect();
        ok(
            200,
            format!(
                r#"{{"data":[{}],"pagination":{{"cursor":"{cursor}"}}}}"#,
                data.join(",")
            ),
        )
    }

    fn followed(account: &TwitchAccount<Mock>) -> Result<Vec<ChannelState>, PlatformError> {
        account.followed_live(&secret("tok"), "7&x")
    }

    #[test]
    fn followed_pages_and_maps_channels_with_avatars() {
        let account = client([
            page(1..2, "c/1="),
            page(1..3, ""),
            ok(
                200,
                r#"{"data":[{"id":"1","profile_image_url":"https://cdn.example/1.png"},{"id":"2","profile_image_url":"http://cdn.example/2.png"}]}"#,
            ),
        ]);
        let got = followed(&account).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(
            got[0],
            ChannelState {
                channel: ChannelId::new(Platform::Twitch, "user1"),
                display_name: "Name1".into(),
                title: "t1".into(),
                status: StreamStatus::Live,
                viewer_count: Some(1),
                avatar_url: Some("https://cdn.example/1.png".into()),
                raid_target: None,
            }
        );
        assert_eq!(got[1].avatar_url, None);

        let sent = requests(&account);
        let base = "https://api.twitch.tv/helix/streams/followed?user_id=7%26x&first=100";
        assert_eq!(sent[0].url, base);
        assert_eq!(sent[1].url, format!("{base}&after=c%2F1%3D"));
        assert_eq!(sent[2].url, "https://api.twitch.tv/helix/users?id=1&id=2");
        for request in sent.iter() {
            assert_eq!(request.method, "GET");
            assert_eq!(request.header("Authorization"), Some("Bearer tok"));
            assert_eq!(request.header("Client-Id"), Some("client id"));
        }
    }

    #[test]
    fn followed_stops_on_repeated_cursor_or_page_limit() {
        let account = client([page(0..0, "a"), page(0..0, "b"), page(0..0, "a")]);
        assert!(followed(&account).unwrap().is_empty());
        assert_eq!(requests(&account).len(), 3);

        let account = client((0..20).map(|i| page(0..0, &format!("c{i}"))));
        assert!(followed(&account).unwrap().is_empty());
        assert_eq!(requests(&account).len(), 20);

        let account = client([ok(200, r#"{"data":[],"pagination":{}}"#)]);
        assert!(followed(&account).unwrap().is_empty());
    }

    #[test]
    fn followed_batches_avatars_and_survives_their_failure() {
        let account = client([
            page(0..250, ""),
            Err(PlatformError::Network("x".into())),
            ok(401, ""),
            ok(200, "not json"),
        ]);
        let got = followed(&account).unwrap();
        assert_eq!(got.len(), 250);
        assert!(got.iter().all(|c| c.avatar_url.is_none()));
        let sizes: Vec<usize> = requests(&account)[1..]
            .iter()
            .map(|r| r.url.matches("id=").count())
            .collect();
        assert_eq!(sizes, [100, 100, 50]);
    }

    #[test]
    fn followed_maps_failures() {
        assert_eq!(
            followed(&client([ok(401, "")])),
            Err(PlatformError::AuthRequired)
        );
        assert!(matches!(
            followed(&client([page(1..2, "a"), ok(503, "")])),
            Err(PlatformError::Network(_))
        ));
        assert!(matches!(
            followed(&client([ok(200, "{}")])),
            Err(PlatformError::Parse(_))
        ));
    }

    #[test]
    fn errors_never_quote_secrets_or_bodies() {
        let leak = "LEAKED-VALUE";
        let errors = [
            client([ok(500, leak)]).refresh(&secret(leak)).unwrap_err(),
            client([ok(200, format!(r#"{{"access_token":"{leak}"}}"#))])
                .refresh(&secret(leak))
                .unwrap_err(),
            client([ok(200, format!(r#""{leak}""#))])
                .validate(&secret(leak))
                .unwrap_err(),
            client([Err(PlatformError::Network(leak.into()))])
                .revoke(&secret(leak))
                .unwrap_err(),
            client([Err(PlatformError::Parse(leak.into()))])
                .validate(&secret(leak))
                .unwrap_err(),
        ];
        for error in errors {
            assert!(!format!("{error} {error:?}").contains(leak));
        }
    }
}
