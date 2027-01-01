//! Twitch HLS playlist and private-tag parsing.
//!
//! Reference (behavior only, not ported code):
//! - Streamlink `src/streamlink/plugins/twitch.py`
//!   (commit `993f9f1b63bd7a87292e05eda98d461ddc1f62c9`, checked 2026-11-14)
//!   for `CLASS="twitch-stitched-ad"` and `ID` prefix `"stitched-ad-"` in
//!   `#EXT-X-DATERANGE` tags. Unlike Streamlink, Rillcast retains and plays
//!   all ad segments without skipping, filtering, or blocking.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

pub mod account;
pub mod api;
pub mod http;
pub mod irc;

/// Errors returned when parsing an HLS playlist.
///
/// Error messages never include playlist URLs, segment URLs, or tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    MissingHeader,
    InvalidAttributeList,
    MissingVariantUri,
    MissingSegmentUri,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MissingHeader => "playlist does not start with #EXTM3U",
            Self::InvalidAttributeList => "invalid HLS attribute list",
            Self::MissingVariantUri => "stream variant tag without following URI",
            Self::MissingSegmentUri => "segment duration tag without following URI",
        })
    }
}

impl Error for ParseError {}

/// Parsed `#EXT-X-TWITCH-INFO` metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TwitchInfo {
    pub node: Option<String>,
    pub cluster: Option<String>,
    pub server_time: Option<String>,
    pub stream_time: Option<String>,
    pub broadcast_id: Option<String>,
}

/// A variant stream from a Twitch HLS master playlist.
#[derive(Clone, PartialEq, Eq)]
pub struct MasterVariant {
    pub uri: String,
    pub bandwidth: Option<u64>,
    pub resolution: Option<String>,
    pub frame_rate: Option<String>,
    pub codecs: Option<String>,
    pub video_group: Option<String>,
    pub name: Option<String>,
}

impl fmt::Debug for MasterVariant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MasterVariant")
            .field("bandwidth", &self.bandwidth)
            .field("resolution", &self.resolution)
            .field("frame_rate", &self.frame_rate)
            .field("codecs", &self.codecs)
            .field("video_group", &self.video_group)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Parsed Twitch HLS master playlist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MasterPlaylist {
    pub twitch_info: Option<TwitchInfo>,
    pub variants: Vec<MasterVariant>,
    pub unknown_tags: Vec<String>,
}

/// A `#EXT-X-DATERANGE` entry observed in a media playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateRangeMarker {
    pub id: String,
    pub class: Option<String>,
    pub start_date: Option<String>,
    pub duration: Option<String>,
    pub is_twitch_ad: bool,
}

/// A media segment entry; ad segments are always preserved.
#[derive(Clone, PartialEq)]
pub struct MediaSegment {
    pub uri: String,
    pub duration_seconds: f64,
    pub program_date_time: Option<String>,
    pub discontinuity_before: bool,
}

impl fmt::Debug for MediaSegment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaSegment")
            .field("duration_seconds", &self.duration_seconds)
            .field("program_date_time", &self.program_date_time)
            .field("discontinuity_before", &self.discontinuity_before)
            .finish_non_exhaustive()
    }
}

/// Parsed Twitch HLS media playlist.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MediaPlaylist {
    pub media_sequence: Option<u64>,
    pub discontinuity_count: usize,
    pub date_ranges: Vec<DateRangeMarker>,
    pub segments: Vec<MediaSegment>,
    pub unknown_tags: Vec<String>,
}

/// Parses an HLS attribute list (`KEY=VALUE,KEY="QUOTED"`).
pub fn parse_attributes(input: &str) -> Result<BTreeMap<String, String>, ParseError> {
    let mut result = BTreeMap::new();
    let bytes = input.as_bytes();
    let mut pos = 0;

    while pos < bytes.len() {
        let key_start = pos;
        while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'-') {
            pos += 1;
        }
        if pos == key_start || pos >= bytes.len() || bytes[pos] != b'=' {
            return Err(ParseError::InvalidAttributeList);
        }
        let key = input[key_start..pos].to_string();
        pos += 1;

        let value = if pos < bytes.len() && bytes[pos] == b'"' {
            pos += 1;
            let val_start = pos;
            while pos < bytes.len() && bytes[pos] != b'"' {
                pos += 1;
            }
            if pos >= bytes.len() {
                return Err(ParseError::InvalidAttributeList);
            }
            let v = input[val_start..pos].to_string();
            pos += 1;
            v
        } else {
            let val_start = pos;
            while pos < bytes.len() && bytes[pos] != b',' {
                if bytes[pos] == b'"' || bytes[pos].is_ascii_whitespace() {
                    return Err(ParseError::InvalidAttributeList);
                }
                pos += 1;
            }
            if pos == val_start {
                return Err(ParseError::InvalidAttributeList);
            }
            input[val_start..pos].to_string()
        };

        if result.insert(key, value).is_some() {
            return Err(ParseError::InvalidAttributeList);
        }

        if pos < bytes.len() {
            if bytes[pos] != b',' || pos + 1 == bytes.len() {
                return Err(ParseError::InvalidAttributeList);
            }
            pos += 1;
        }
    }

    if result.is_empty() {
        return Err(ParseError::InvalidAttributeList);
    }
    Ok(result)
}

fn playlist_lines(input: &str) -> Result<Vec<&str>, ParseError> {
    let mut lines = input.lines().map(str::trim);
    let first = lines.next().map(|l| l.trim_start_matches('\u{feff}'));
    if first != Some("#EXTM3U") {
        return Err(ParseError::MissingHeader);
    }
    Ok(lines.filter(|l| !l.is_empty()).collect())
}

fn tag_name(line: &str) -> &str {
    let after_hash = line.trim_start_matches('#');
    after_hash.split(':').next().unwrap_or(after_hash)
}

fn record_unknown_tag(seen: &mut BTreeSet<String>, out: &mut Vec<String>, line: &str) {
    let name = tag_name(line);
    if seen.insert(name.to_string()) {
        out.push(name.to_string());
    }
}

/// Parses a Twitch HLS master playlist, tolerating unknown tags.
pub fn parse_master_playlist(input: &str) -> Result<MasterPlaylist, ParseError> {
    let lines = playlist_lines(input)?;
    let mut playlist = MasterPlaylist::default();
    let mut media_names: BTreeMap<String, String> = BTreeMap::new();
    let mut seen_unknown = BTreeSet::new();
    let mut pending_stream_inf: Option<BTreeMap<String, String>> = None;

    for line in lines {
        if let Some(attrs) = pending_stream_inf.take() {
            if line.starts_with('#') {
                return Err(ParseError::MissingVariantUri);
            }
            let video_group = attrs.get("VIDEO").cloned();
            let name = video_group
                .as_ref()
                .and_then(|group| media_names.get(group).cloned());
            playlist.variants.push(MasterVariant {
                uri: line.to_string(),
                bandwidth: attrs.get("BANDWIDTH").and_then(|v| v.parse().ok()),
                resolution: attrs.get("RESOLUTION").cloned(),
                frame_rate: attrs.get("FRAME-RATE").cloned(),
                codecs: attrs.get("CODECS").cloned(),
                video_group,
                name,
            });
            continue;
        }

        if let Some(rest) = line.strip_prefix("#EXT-X-TWITCH-INFO:") {
            let attrs = parse_attributes(rest)?;
            playlist.twitch_info = Some(TwitchInfo {
                node: attrs.get("NODE").cloned(),
                cluster: attrs.get("CLUSTER").cloned(),
                server_time: attrs.get("SERVER-TIME").cloned(),
                stream_time: attrs.get("STREAM-TIME").cloned(),
                broadcast_id: attrs.get("BROADCAST-ID").cloned(),
            });
        } else if let Some(rest) = line.strip_prefix("#EXT-X-MEDIA:") {
            let attrs = parse_attributes(rest)?;
            if let (Some(group), Some(name)) = (attrs.get("GROUP-ID"), attrs.get("NAME")) {
                media_names.insert(group.clone(), name.clone());
            }
        } else if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            pending_stream_inf = Some(parse_attributes(rest)?);
        } else if line.starts_with('#')
            && !line.starts_with("#EXT-X-INDEPENDENT-SEGMENTS")
            && !line.starts_with("#EXT-X-SESSION-DATA:")
        {
            record_unknown_tag(&mut seen_unknown, &mut playlist.unknown_tags, line);
        }
    }

    if pending_stream_inf.is_some() {
        return Err(ParseError::MissingVariantUri);
    }
    Ok(playlist)
}

/// Returns true if a `#EXT-X-DATERANGE` entry matches Twitch stitched-ad markers.
pub fn is_twitch_stitched_ad(id: &str, class: Option<&str>) -> bool {
    class == Some("twitch-stitched-ad") || id.starts_with("stitched-ad-")
}

/// Parses a Twitch HLS media playlist, preserving all segments (including ads)
/// and tolerating unknown tags.
pub fn parse_media_playlist(input: &str) -> Result<MediaPlaylist, ParseError> {
    let lines = playlist_lines(input)?;
    let mut playlist = MediaPlaylist::default();
    let mut seen_unknown = BTreeSet::new();
    let mut pending_duration: Option<f64> = None;
    let mut pending_pdt: Option<String> = None;
    let mut pending_discontinuity = false;

    for line in lines {
        if let Some(duration) = pending_duration.take() {
            if line.starts_with('#') {
                return Err(ParseError::MissingSegmentUri);
            }
            playlist.segments.push(MediaSegment {
                uri: line.to_string(),
                duration_seconds: duration,
                program_date_time: pending_pdt.take(),
                discontinuity_before: pending_discontinuity,
            });
            pending_discontinuity = false;
            continue;
        }

        if let Some(rest) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            playlist.media_sequence = rest.trim().parse().ok();
        } else if line == "#EXT-X-DISCONTINUITY" {
            playlist.discontinuity_count += 1;
            pending_discontinuity = true;
        } else if let Some(rest) = line.strip_prefix("#EXT-X-PROGRAM-DATE-TIME:") {
            pending_pdt = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("#EXT-X-DATERANGE:") {
            let attrs = parse_attributes(rest)?;
            if let Some(id) = attrs.get("ID").filter(|v| !v.is_empty()) {
                let class = attrs.get("CLASS").cloned();
                let is_twitch_ad = is_twitch_stitched_ad(id, class.as_deref());
                playlist.date_ranges.push(DateRangeMarker {
                    id: id.clone(),
                    class,
                    start_date: attrs.get("START-DATE").cloned(),
                    duration: attrs.get("DURATION").cloned(),
                    is_twitch_ad,
                });
            }
        } else if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let raw_dur = rest.split(',').next().unwrap_or(rest).trim();
            pending_duration = Some(raw_dur.parse::<f64>().unwrap_or(0.0));
        } else if line.starts_with('#')
            && !matches!(
                tag_name(line),
                "EXT-X-VERSION"
                    | "EXT-X-TARGETDURATION"
                    | "EXT-X-ENDLIST"
                    | "EXT-X-DISCONTINUITY-SEQUENCE"
                    | "EXT-X-MAP"
            )
        {
            record_unknown_tag(&mut seen_unknown, &mut playlist.unknown_tags, line);
        }
    }

    if pending_duration.is_some() {
        return Err(ParseError::MissingSegmentUri);
    }
    Ok(playlist)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_master_playlist_with_twitch_info_and_unknown_tags() {
        let m3u8 = "\u{feff}#EXTM3U
#EXT-X-TWITCH-INFO:NODE=\"video-edge\",CLUSTER=\"iad05\",SERVER-TIME=\"1700000000.00\",BROADCAST-ID=\"12345\"
#EXT-X-FUTURE-TAG:FOO=\"bar,baz\"
#EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID=\"chunked\",NAME=\"1080p60 (source)\",AUTOSELECT=YES,DEFAULT=YES
#EXT-X-STREAM-INF:BANDWIDTH=6500000,RESOLUTION=1920x1080,CODECS=\"avc1.64002A,mp4a.40.2\",VIDEO=\"chunked\",FRAME-RATE=60.000
https://example.invalid/live/secret-token/index.m3u8
";
        let master = parse_master_playlist(m3u8).expect("master playlist should parse");
        assert_eq!(
            master.twitch_info.as_ref().unwrap().cluster.as_deref(),
            Some("iad05")
        );
        assert_eq!(master.variants.len(), 1);
        assert_eq!(master.variants[0].name.as_deref(), Some("1080p60 (source)"));
        assert_eq!(master.variants[0].bandwidth, Some(6_500_000));
        assert_eq!(master.unknown_tags, vec!["EXT-X-FUTURE-TAG"]);
        let debug_text = format!("{:?}", master.variants[0]);
        assert!(!debug_text.contains("secret-token"));
    }

    #[test]
    fn parses_media_playlist_detects_twitch_ads_and_retains_all_segments() {
        let m3u8 = "#EXTM3U
#EXT-X-VERSION:3
#EXT-X-TARGETDURATION:2
#EXT-X-MEDIA-SEQUENCE:42
#EXT-X-TWITCH-PREFETCH:https://example.invalid/prefetch.ts
#EXT-X-PROGRAM-DATE-TIME:2026-11-14T00:00:00.000Z
#EXTINF:2.000,live
https://example.invalid/seg42.ts
#EXT-X-DISCONTINUITY
#EXT-X-DATERANGE:ID=\"stitched-ad-1\",CLASS=\"twitch-stitched-ad\",START-DATE=\"2026-11-14T00:00:02.000Z\",DURATION=15.0
#EXTINF:2.000,Amazon|123
https://example.invalid/ad1.ts
#EXT-X-DISCONTINUITY
#EXTINF:2.000,live
https://example.invalid/seg43.ts
";
        let media = parse_media_playlist(m3u8).expect("media playlist should parse");
        assert_eq!(media.media_sequence, Some(42));
        assert_eq!(media.discontinuity_count, 2);
        assert_eq!(media.date_ranges.len(), 1);
        assert!(media.date_ranges[0].is_twitch_ad);
        // All three segments—including the stitched ad segment—must be retained.
        assert_eq!(media.segments.len(), 3);
        assert!(media.segments[1].discontinuity_before);
        assert_eq!(media.unknown_tags, vec!["EXT-X-TWITCH-PREFETCH"]);
        assert!(!format!("{:?}", media.segments[0]).contains("seg42.ts"));
    }

    #[test]
    fn detects_stitched_ad_by_id_prefix_even_without_class() {
        assert!(is_twitch_stitched_ad("stitched-ad-999", None));
        assert!(is_twitch_stitched_ad(
            "custom-id",
            Some("twitch-stitched-ad")
        ));
        assert!(!is_twitch_stitched_ad(
            "g0-synthetic-1",
            Some("g0-synthetic")
        ));
    }

    #[test]
    fn rejects_missing_header_and_dangling_tags_without_panicking() {
        assert_eq!(
            parse_master_playlist("not m3u8"),
            Err(ParseError::MissingHeader)
        );
        assert_eq!(
            parse_master_playlist("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1000\n"),
            Err(ParseError::MissingVariantUri)
        );
        assert_eq!(
            parse_media_playlist("#EXTM3U\n#EXTINF:2.0,\n"),
            Err(ParseError::MissingSegmentUri)
        );
    }
}
