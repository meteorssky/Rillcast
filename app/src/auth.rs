use rillcast_core::credentials::{CredentialStore, SecretToken};
use rillcast_core::platform::Platform;
use std::error::Error;
use std::fmt;

pub const YOUTUBE_LOGIN_URL: &str = "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fwww.youtube.com%2F";
pub const YOUTUBE_COOKIE_URL: &str = "https://www.youtube.com/";

pub const KEY_TWITCH_OAUTH: &str = "twitch_oauth";
pub const KEY_TWITCH_COOKIE: &str = "twitch_cookie";
pub const KEY_TWITCH_INTEGRITY: &str = "twitch_integrity";
pub const KEY_YOUTUBE_COOKIE: &str = "youtube_cookie";

const ESSENTIAL_YOUTUBE_COOKIES: &[&str] = &[
    "SAPISID",
    "__Secure-3PAPISID",
    "HSID",
    "SSID",
    "APISID",
    "SID",
    "LOGIN_INFO",
    "__Secure-1PSID",
    "__Secure-3PSID",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    Store {
        action: &'static str,
        target: &'static str,
        detail: String,
    },
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store {
                action,
                target,
                detail,
            } => write!(f, "failed to {action} {target}: {detail}"),
        }
    }
}

impl Error for AuthError {}

/// Cleans a pasted Twitch `auth-token` value, accepting a leading `OAuth ` or `auth-token=`.
/// Returns `None` when the text cannot be a token, so it is never sent anywhere.
pub fn normalize_twitch_token(input: &str) -> Option<SecretToken> {
    let token = input.trim().trim_matches('"');
    let token = ["OAuth ", "auth-token="]
        .iter()
        .find_map(|prefix| token.strip_prefix(prefix))
        .unwrap_or(token)
        .trim();
    ((10..=256).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| SecretToken::new(token))
}

/// Opens a Twitch page in the default browser (Twitch rejects sign-in from the embedded
/// WebView2). Anything but `https://www.twitch.tv/` is refused.
#[cfg(windows)]
pub fn open_twitch_page(url: &str) -> Result<(), String> {
    if !url.starts_with("https://www.twitch.tv/") || url.contains(char::is_control) {
        return Err("refused to open a non-Twitch URL".into());
    }
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, url) = (wide("open"), wide(url));
    // SAFETY: both strings are NUL-terminated and outlive the call; null is allowed elsewhere.
    let code = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    // Values of 32 or less are error codes.
    if code > 32 {
        Ok(())
    } else {
        Err(format!("failed to open the default browser (code {code})"))
    }
}

/// Extracts a YouTube `Cookie` header only when authenticated session cookies are present.
pub fn extract_youtube_cookie(cookies: &[(String, String)]) -> Option<SecretToken> {
    let has_auth_cookie = cookies.iter().any(|(k, v)| {
        !v.trim().is_empty() && matches!(k.as_str(), "SAPISID" | "__Secure-3PAPISID" | "LOGIN_INFO")
    });
    if !has_auth_cookie {
        return None;
    }
    format_cookie_header(cookies, ESSENTIAL_YOUTUBE_COOKIES)
}

fn format_cookie_header(cookies: &[(String, String)], allowlist: &[&str]) -> Option<SecretToken> {
    let pairs: Vec<String> = cookies
        .iter()
        .filter(|(k, v)| !k.trim().is_empty() && !v.is_empty() && allowlist.contains(&k.as_str()))
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    if pairs.is_empty() {
        None
    } else {
        Some(SecretToken::new(pairs.join("; ")))
    }
}

pub fn save_twitch_auth(
    credentials: &dyn CredentialStore,
    token: &SecretToken,
) -> Result<(), AuthError> {
    credentials
        .set(KEY_TWITCH_OAUTH, token)
        .map_err(|e| AuthError::Store {
            action: "store",
            target: KEY_TWITCH_OAUTH,
            detail: e.to_string(),
        })?;
    // Earlier versions also stored a cookie header that nothing reads.
    delete_credential(credentials, KEY_TWITCH_COOKIE)
}

/// Removes every stored Twitch credential, attempting all of them even if one fails.
pub fn clear_twitch_auth(credentials: &dyn CredentialStore) -> Result<(), AuthError> {
    [KEY_TWITCH_OAUTH, KEY_TWITCH_INTEGRITY, KEY_TWITCH_COOKIE]
        .map(|key| delete_credential(credentials, key))
        .into_iter()
        .collect()
}

pub fn delete_credential(
    credentials: &dyn CredentialStore,
    key: &'static str,
) -> Result<(), AuthError> {
    credentials.delete(key).map_err(|e| AuthError::Store {
        action: "clear",
        target: key,
        detail: e.to_string(),
    })
}

/// Whether a WebView2 cookie domain belongs to `platform`'s login session. YouTube signs in
/// through Google, whose cookies would otherwise restore the session without a password.
pub fn is_login_cookie_domain(platform: Platform, domain: &str) -> bool {
    let domain = domain.trim_start_matches('.').to_ascii_lowercase();
    let within = |site: &str| {
        domain
            .strip_suffix(site)
            .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'))
    };
    match platform {
        Platform::Twitch => within("twitch.tv"),
        // Google also sets session cookies on country domains such as google.com.tw.
        Platform::YouTube => {
            within("youtube.com") || domain.split('.').any(|label| label == "google")
        }
    }
}

pub fn save_youtube_cookie(
    credentials: &dyn CredentialStore,
    cookie: &SecretToken,
) -> Result<(), AuthError> {
    credentials
        .set(KEY_YOUTUBE_COOKIE, cookie)
        .map_err(|e| AuthError::Store {
            action: "store",
            target: KEY_YOUTUBE_COOKIE,
            detail: e.to_string(),
        })
}

pub fn clear_youtube_cookie(credentials: &dyn CredentialStore) -> Result<(), AuthError> {
    delete_credential(credentials, KEY_YOUTUBE_COOKIE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rillcast_core::credentials::{CredentialError, MemoryCredentialStore};

    #[test]
    fn pasted_twitch_tokens_are_cleaned_and_checked() {
        let token = "abcdefghij0123456789abcdefghij";
        for input in [
            token.to_string(),
            format!("  {token}\n"),
            format!("\"{token}\""),
            format!("OAuth {token}"),
            format!("auth-token={token}"),
        ] {
            let cleaned = normalize_twitch_token(&input).expect("accepts token");
            assert_eq!(cleaned.expose(), token);
        }
        for input in [
            "",
            "   ",
            "short",
            "abcdefghij\r\nX-Header: 1",
            "my password 123",
        ] {
            assert!(normalize_twitch_token(input).is_none(), "{input:?}");
        }
    }

    #[test]
    fn youtube_extraction_requires_authenticated_session_cookies() {
        let visitor_only = vec![("VISITOR_INFO1_LIVE".into(), "xyz".into())];
        assert!(extract_youtube_cookie(&visitor_only).is_none());

        let logged_in = vec![
            ("VISITOR_INFO1_LIVE".into(), "xyz".into()),
            ("SAPISID".into(), "sapi123".into()),
            ("SID".into(), "sid456".into()),
        ];
        let cookie = extract_youtube_cookie(&logged_in).expect("extracts youtube cookie");
        assert!(cookie.expose().contains("SAPISID=sapi123"));
        assert!(cookie.expose().contains("SID=sid456"));
    }

    #[test]
    fn save_and_clear_credentials_roundtrip() {
        let store = MemoryCredentialStore::default();
        store
            .set(KEY_TWITCH_COOKIE, &SecretToken::new("legacy"))
            .unwrap();
        save_twitch_auth(&store, &SecretToken::new("tok")).unwrap();
        assert!(store.get(KEY_TWITCH_OAUTH).unwrap().is_some());
        assert!(store.get(KEY_TWITCH_COOKIE).unwrap().is_none());

        for key in [KEY_TWITCH_INTEGRITY, KEY_TWITCH_COOKIE] {
            store.set(key, &SecretToken::new("secret")).unwrap();
        }
        clear_twitch_auth(&store).unwrap();
        for key in [KEY_TWITCH_OAUTH, KEY_TWITCH_INTEGRITY, KEY_TWITCH_COOKIE] {
            assert!(store.get(key).unwrap().is_none(), "{key} is cleared");
        }

        let yt = extract_youtube_cookie(&[("LOGIN_INFO".into(), "li".into())]).unwrap();
        save_youtube_cookie(&store, &yt).unwrap();
        assert!(store.get(KEY_YOUTUBE_COOKIE).unwrap().is_some());
        clear_youtube_cookie(&store).unwrap();
        assert!(store.get(KEY_YOUTUBE_COOKIE).unwrap().is_none());
    }

    #[test]
    fn clearing_twitch_attempts_every_key_when_one_fails() {
        struct FailingOauth(MemoryCredentialStore);
        impl CredentialStore for FailingOauth {
            fn get(&self, key: &str) -> Result<Option<SecretToken>, CredentialError> {
                self.0.get(key)
            }
            fn set(&self, key: &str, token: &SecretToken) -> Result<(), CredentialError> {
                self.0.set(key, token)
            }
            fn delete(&self, key: &str) -> Result<(), CredentialError> {
                if key == KEY_TWITCH_OAUTH {
                    return Err(CredentialError::BackendFailure);
                }
                self.0.delete(key)
            }
        }
        let store = FailingOauth(MemoryCredentialStore::default());
        store
            .set(KEY_TWITCH_INTEGRITY, &SecretToken::new("secret"))
            .unwrap();
        assert!(clear_twitch_auth(&store).is_err());
        assert!(store.get(KEY_TWITCH_INTEGRITY).unwrap().is_none());
    }

    #[test]
    fn login_cookie_domains_are_matched_per_platform() {
        for domain in [
            ".twitch.tv",
            "twitch.tv",
            "www.twitch.tv",
            "Passport.Twitch.tv",
        ] {
            assert!(is_login_cookie_domain(Platform::Twitch, domain), "{domain}");
            assert!(!is_login_cookie_domain(Platform::YouTube, domain));
        }
        for domain in [
            ".youtube.com",
            "accounts.google.com",
            ".google.com",
            ".google.com.tw",
        ] {
            assert!(
                is_login_cookie_domain(Platform::YouTube, domain),
                "{domain}"
            );
            assert!(!is_login_cookie_domain(Platform::Twitch, domain));
        }
        for domain in ["", "nottwitch.tv", "notyoutube.com", "127.0.0.1"] {
            assert!(!is_login_cookie_domain(Platform::Twitch, domain));
            assert!(!is_login_cookie_domain(Platform::YouTube, domain));
        }
    }
}
