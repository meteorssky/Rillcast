//! Volatile platform constants with signed remote JSON update and built-in fallback (C7).

use serde::{Deserialize, Serialize};

/// Volatile Twitch endpoints and query constants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TwitchRemoteConfig {
    pub gql_endpoint: String,
    pub gql_client_id: String,
    pub playback_access_token_hash: String,
    pub usher_base_url: String,
    pub irc_wss_url: String,
}

impl Default for TwitchRemoteConfig {
    fn default() -> Self {
        Self {
            gql_endpoint: "https://gql.twitch.tv/gql".to_string(),
            gql_client_id: "kimne78kx3ncx6brgo4mv6wki5h1ko".to_string(),
            playback_access_token_hash:
                "0828119ded1c13477966434e15800ff57ddacf13ba1911c129dc2200705b0712".to_string(),
            usher_base_url: "https://usher.ttvnw.net".to_string(),
            irc_wss_url: "wss://irc-ws.chat.twitch.tv:443".to_string(),
        }
    }
}

/// Volatile YouTube Innertube constants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YouTubeRemoteConfig {
    pub innertube_endpoint: String,
    pub android_client_version: String,
    pub web_client_version: String,
    pub live_chat_endpoint: String,
}

impl Default for YouTubeRemoteConfig {
    fn default() -> Self {
        Self {
            innertube_endpoint: "https://www.youtube.com/youtubei/v1/player".to_string(),
            android_client_version: "19.09.37".to_string(),
            web_client_version: "2.20240416.01.00".to_string(),
            live_chat_endpoint: "https://www.youtube.com/youtubei/v1/live_chat/get_live_chat"
                .to_string(),
        }
    }
}

/// Complete remote configuration payload with schema version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteConfig {
    pub schema_version: u32,
    pub twitch: TwitchRemoteConfig,
    pub youtube: YouTubeRemoteConfig,
}

impl Default for RemoteConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            twitch: TwitchRemoteConfig::default(),
            youtube: YouTubeRemoteConfig::default(),
        }
    }
}

/// Signed envelope for remote configuration updates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedConfigEnvelope {
    pub version: u64,
    pub payload_json: String,
    pub hmac_sha256_hex: String,
}

/// Result of verifying and loading a remote config envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigLoadOutcome {
    Updated(Box<RemoteConfig>),
    FallbackDefault { reason: &'static str },
}

/// Verifies `envelope` with `signing_key` and parses `RemoteConfig`.
///
/// Any signature mismatch, malformed JSON, or unsupported schema version
/// falls back safely to `RemoteConfig::default()`.
pub fn verify_or_fallback(envelope_json: &str, signing_key: &[u8]) -> ConfigLoadOutcome {
    let Ok(envelope) = serde_json::from_str::<SignedConfigEnvelope>(envelope_json) else {
        return ConfigLoadOutcome::FallbackDefault {
            reason: "invalid envelope json",
        };
    };
    let Some(expected_sig) = decode_hex_32(&envelope.hmac_sha256_hex) else {
        return ConfigLoadOutcome::FallbackDefault {
            reason: "invalid signature encoding",
        };
    };
    let actual_sig = hmac_sha256(signing_key, envelope.payload_json.as_bytes());
    if !constant_time_eq(&actual_sig, &expected_sig) {
        return ConfigLoadOutcome::FallbackDefault {
            reason: "signature mismatch",
        };
    }
    let Ok(config) = serde_json::from_str::<RemoteConfig>(&envelope.payload_json) else {
        return ConfigLoadOutcome::FallbackDefault {
            reason: "invalid payload json",
        };
    };
    if config.schema_version != 1 {
        return ConfigLoadOutcome::FallbackDefault {
            reason: "unsupported schema version",
        };
    }
    ConfigLoadOutcome::Updated(Box::new(config))
}

/// Signs a serialized `RemoteConfig` payload for testing or release tooling.
pub fn sign_payload(version: u64, config: &RemoteConfig, signing_key: &[u8]) -> Option<String> {
    let payload_json = serde_json::to_string(config).ok()?;
    let mac = hmac_sha256(signing_key, payload_json.as_bytes());
    let hmac_sha256_hex = encode_hex(&mac);
    serde_json::to_string(&SignedConfigEnvelope {
        version,
        payload_json,
        hmac_sha256_hex,
    })
    .ok()
}

fn constant_time_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0_u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn decode_hex_32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0_u8; 32];
    for (i, chunk) in hex.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let s = std::str::from_utf8(chunk).ok()?;
        out[i] = u8::from_str_radix(s, 16).ok()?;
    }
    Some(out)
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut key_block = [0_u8; 64];
    if key.len() > 64 {
        let hashed = sha256(key);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36_u8; 64];
    let mut opad = [0x5c_u8; 64];
    for i in 0..64 {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Vec::with_capacity(64 + data.len());
    inner.extend_from_slice(&ipad);
    inner.extend_from_slice(data);
    let inner_hash = sha256(&inner);

    let mut outer = Vec::with_capacity(64 + 32);
    outer.extend_from_slice(&opad);
    outer.extend_from_slice(&inner_hash);
    sha256(&outer)
}

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64) * 8;
    let mut padded = data.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0_u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        let vals = [a, b, c, d, e, f, g, hh];
        for (acc, val) in h.iter_mut().zip(vals) {
            *acc = acc.wrapping_add(val);
        }
    }

    let mut out = [0_u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_config_verifies_and_invalid_signature_falls_back_to_default() {
        let key = b"test-signing-key";
        let mut custom = RemoteConfig::default();
        custom.youtube.android_client_version = "20.01.00".to_string();
        let envelope = sign_payload(2, &custom, key).expect("signing should succeed");

        assert_eq!(
            verify_or_fallback(&envelope, key),
            ConfigLoadOutcome::Updated(Box::new(custom))
        );
        assert_eq!(
            verify_or_fallback(&envelope, b"wrong-key"),
            ConfigLoadOutcome::FallbackDefault {
                reason: "signature mismatch"
            }
        );
        assert_eq!(
            verify_or_fallback("not json", key),
            ConfigLoadOutcome::FallbackDefault {
                reason: "invalid envelope json"
            }
        );
    }
}
