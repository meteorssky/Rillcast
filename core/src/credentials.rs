//! Secure token storage backed by Windows Credential Manager (never logged).

use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::sync::Mutex;

/// A secret token wrapper whose `Debug` and `Display` implementations redact the value.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretToken(String);

impl SecretToken {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretToken([REDACTED])")
    }
}

impl fmt::Display for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialError {
    InvalidKey,
    BackendFailure,
}

impl fmt::Display for CredentialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidKey => "invalid credential target key",
            Self::BackendFailure => "credential store operation failed",
        })
    }
}

impl Error for CredentialError {}

/// Abstraction over secret token persistence.
pub trait CredentialStore {
    fn get(&self, key: &str) -> Result<Option<SecretToken>, CredentialError>;
    fn set(&self, key: &str, token: &SecretToken) -> Result<(), CredentialError>;
    fn delete(&self, key: &str) -> Result<(), CredentialError>;
}

/// In-memory store for tests and non-persistent sessions.
#[derive(Default)]
pub struct MemoryCredentialStore {
    entries: Mutex<HashMap<String, String>>,
}

impl CredentialStore for MemoryCredentialStore {
    fn get(&self, key: &str) -> Result<Option<SecretToken>, CredentialError> {
        let guard = self
            .entries
            .lock()
            .map_err(|_| CredentialError::BackendFailure)?;
        Ok(guard.get(key).cloned().map(SecretToken::new))
    }

    fn set(&self, key: &str, token: &SecretToken) -> Result<(), CredentialError> {
        if key.is_empty() {
            return Err(CredentialError::InvalidKey);
        }
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| CredentialError::BackendFailure)?;
        guard.insert(key.to_string(), token.expose().to_string());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), CredentialError> {
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| CredentialError::BackendFailure)?;
        guard.remove(key);
        Ok(())
    }
}

#[cfg(windows)]
pub struct WindowsCredentialStore {
    prefix: String,
}

#[cfg(windows)]
impl WindowsCredentialStore {
    pub fn new(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
        }
    }

    fn target_wide(&self, key: &str) -> Result<Vec<u16>, CredentialError> {
        if key.is_empty() || key.contains('\0') {
            return Err(CredentialError::InvalidKey);
        }
        let full = format!("{}:{key}", self.prefix);
        Ok(full.encode_utf16().chain(std::iter::once(0)).collect())
    }
}

#[cfg(windows)]
impl Default for WindowsCredentialStore {
    fn default() -> Self {
        Self::new("Rillcast")
    }
}

#[cfg(windows)]
impl CredentialStore for WindowsCredentialStore {
    fn get(&self, key: &str) -> Result<Option<SecretToken>, CredentialError> {
        use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
        use windows_sys::Win32::Security::Credentials::{
            CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
        };

        let target = self.target_wide(key)?;
        let mut raw_cred: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `target` is NUL-terminated UTF-16 and `raw_cred` is freed via `CredFree`.
        let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw_cred) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_NOT_FOUND {
                return Ok(None);
            }
            return Err(CredentialError::BackendFailure);
        }
        let result = unsafe {
            let cred = &*raw_cred;
            if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
                Ok(Some(SecretToken::new("")))
            } else {
                let bytes = std::slice::from_raw_parts(
                    cred.CredentialBlob,
                    cred.CredentialBlobSize as usize,
                );
                String::from_utf8(bytes.to_vec())
                    .map(|s| Some(SecretToken::new(s)))
                    .map_err(|_| CredentialError::BackendFailure)
            }
        };
        unsafe { CredFree(raw_cred as *const _) };
        result
    }

    fn set(&self, key: &str, token: &SecretToken) -> Result<(), CredentialError> {
        use windows_sys::Win32::Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW,
        };

        let mut target = self.target_wide(key)?;
        let mut blob = token.expose().as_bytes().to_vec();
        let Ok(blob_len) = u32::try_from(blob.len()) else {
            return Err(CredentialError::BackendFailure);
        };
        let cred = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            Comment: std::ptr::null_mut(),
            LastWritten: Default::default(),
            CredentialBlobSize: blob_len,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: std::ptr::null_mut(),
            TargetAlias: std::ptr::null_mut(),
            UserName: std::ptr::null_mut(),
        };
        // SAFETY: `target` and `blob` remain valid for the duration of `CredWriteW`.
        let ok = unsafe { CredWriteW(&cred, 0) };
        if ok == 0 {
            Err(CredentialError::BackendFailure)
        } else {
            Ok(())
        }
    }

    fn delete(&self, key: &str) -> Result<(), CredentialError> {
        use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
        use windows_sys::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};

        let target = self.target_wide(key)?;
        // SAFETY: `target` is NUL-terminated UTF-16.
        let ok = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_NOT_FOUND {
                return Ok(());
            }
            return Err(CredentialError::BackendFailure);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_token_redacts_and_memory_store_roundtrips() {
        let token = SecretToken::new("super-secret-oauth");
        assert!(!format!("{token:?}").contains("super-secret-oauth"));
        assert!(!format!("{token}").contains("super-secret-oauth"));

        let store = MemoryCredentialStore::default();
        assert!(store.set("", &token).is_err());
        store.set("twitch_oauth", &token).expect("set succeeds");
        assert_eq!(
            store.get("twitch_oauth").expect("get succeeds"),
            Some(token)
        );
        store.delete("twitch_oauth").expect("delete succeeds");
        assert_eq!(store.get("twitch_oauth").expect("get succeeds"), None);
    }
}
