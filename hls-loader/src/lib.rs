//! HLS loading policies, HEVC->AVC fallback, and ad-boundary reconnect ladder (P1/P2/P3).
//!
//! Ad segments are never skipped, filtered, or blocked.

use rillcast_core::platform::StreamVariant;

/// Codec preference derived from E5 startup capability probing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecPreference {
    AllowHevc,
    ForceAvcFallback,
}

/// Strategy for handling HLS `DISCONTINUITY` / stitched-ad boundaries (E6 / C5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdBoundaryStrategy {
    /// Continue playing through the boundary without tearing down MSE.
    KeepPlaying,
    /// Rebuild the MSE pipeline at the same playlist after an ad boundary stall.
    RebuildPipeline,
    /// Switch to a prewarmed secondary pipeline when available.
    SwitchPrewarmed,
}

/// Selects the best variant matching `preferred_height` and `codec_pref`.
///
/// When `CodecPreference::ForceAvcFallback` is active, variants whose codec
/// string indicates HEVC (`hvc1` / `hev1`) are deprioritized in favor of AVC.
pub fn select_variant(
    variants: &[StreamVariant],
    preferred_height: Option<u32>,
    codec_pref: CodecPreference,
) -> Option<&StreamVariant> {
    if variants.is_empty() {
        return None;
    }
    let is_hevc = |v: &StreamVariant| {
        v.codec
            .as_deref()
            .is_some_and(|c| c.contains("hvc1") || c.contains("hev1"))
    };

    let candidates: Vec<&StreamVariant> = match codec_pref {
        CodecPreference::AllowHevc => variants.iter().collect(),
        CodecPreference::ForceAvcFallback => {
            let avc: Vec<&StreamVariant> = variants.iter().filter(|v| !is_hevc(v)).collect();
            if avc.is_empty() {
                variants.iter().collect()
            } else {
                avc
            }
        }
    };

    if let Some(target_h) = preferred_height {
        candidates
            .into_iter()
            .min_by_key(|v| v.height.unwrap_or(0).abs_diff(target_h))
    } else {
        candidates
            .into_iter()
            .max_by_key(|v| (v.height.unwrap_or(0), v.bandwidth.unwrap_or(0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn force_avc_fallback_skips_hevc_when_avc_is_available() {
        let variants = vec![
            StreamVariant {
                id: "hevc".into(),
                label: "1080p60".into(),
                codec: Some("hvc1.1.6.L120.B0".into()),
                width: Some(1920),
                height: Some(1080),
                fps: Some(60),
                bandwidth: Some(6_000_000),
            },
            StreamVariant {
                id: "avc".into(),
                label: "720p60".into(),
                codec: Some("avc1.640028".into()),
                width: Some(1280),
                height: Some(720),
                fps: Some(60),
                bandwidth: Some(4_500_000),
            },
        ];
        assert_eq!(
            select_variant(&variants, None, CodecPreference::AllowHevc)
                .expect("variant")
                .id,
            "hevc"
        );
        assert_eq!(
            select_variant(&variants, None, CodecPreference::ForceAvcFallback)
                .expect("variant")
                .id,
            "avc"
        );
    }
}
