//! Host environment detection used to choose playback defaults (P3).
//!
//! Only facts the OS reports reliably are collected here. Properties that only the web
//! player can measure (real refresh rate, the GPU WebView2 renders with, codec support) are
//! detected in the UI and combined with this data there.

use serde::Serialize;

/// A display adapter reported by Windows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdapterInfo {
    pub name: String,
    /// The adapter has an output attached to the desktop.
    pub attached: bool,
    pub primary: bool,
}

/// Facts about the machine and session Rillcast is running in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EnvironmentInfo {
    /// Running inside a Remote Desktop (RDP) session, where frames are presented at the
    /// remote protocol's rate instead of the monitor's refresh rate.
    pub remote_session: bool,
    pub adapters: Vec<AdapterInfo>,
}

impl EnvironmentInfo {
    /// One-line summary for the log file.
    pub fn summary(&self) -> String {
        let adapters = self
            .adapters
            .iter()
            .map(|a| {
                format!(
                    "{}{}{}",
                    a.name,
                    if a.attached { " [attached]" } else { "" },
                    if a.primary { " [primary]" } else { "" }
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        format!(
            "environment: remote_session={}, adapters=[{adapters}]",
            self.remote_session
        )
    }
}

#[cfg(any(windows, test))]
fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end]).trim().to_string()
}

/// Merges raw adapter rows (one per output) into unique adapters, OR-ing the flags.
#[cfg(any(windows, test))]
fn merge_adapters(rows: impl IntoIterator<Item = (String, bool, bool)>) -> Vec<AdapterInfo> {
    let mut out: Vec<AdapterInfo> = Vec::new();
    for (name, attached, primary) in rows {
        if name.is_empty() {
            continue;
        }
        if let Some(existing) = out.iter_mut().find(|a| a.name == name) {
            existing.attached |= attached;
            existing.primary |= primary;
        } else {
            out.push(AdapterInfo {
                name,
                attached,
                primary,
            });
        }
    }
    out
}

#[cfg(windows)]
pub fn detect() -> EnvironmentInfo {
    use windows_sys::Win32::Graphics::Gdi::{
        DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICE_PRIMARY_DEVICE, DISPLAY_DEVICEW,
        EnumDisplayDevicesW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};

    let remote_session = unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0;
    let mut rows = Vec::new();
    for index in 0..32_u32 {
        // SAFETY: DISPLAY_DEVICEW is plain data; `cb` is set as the API requires.
        let mut device: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
        device.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
        let ok = unsafe { EnumDisplayDevicesW(std::ptr::null(), index, &raw mut device, 0) };
        if ok == 0 {
            break;
        }
        rows.push((
            wide_to_string(&device.DeviceString),
            device.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP != 0,
            device.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE != 0,
        ));
    }
    EnvironmentInfo {
        remote_session,
        adapters: merge_adapters(rows),
    }
}

#[cfg(not(windows))]
pub fn detect() -> EnvironmentInfo {
    EnvironmentInfo::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_strings_stop_at_nul_and_trim() {
        let mut buf = [0_u16; 8];
        for (i, c) in " Intel ".encode_utf16().enumerate() {
            buf[i] = c;
        }
        assert_eq!(wide_to_string(&buf), "Intel");
        assert_eq!(wide_to_string(&[]), "");
    }

    #[test]
    fn merges_duplicate_adapter_rows_and_ors_flags() {
        let merged = merge_adapters([
            ("GPU A".to_string(), false, false),
            ("GPU B".to_string(), true, true),
            ("GPU A".to_string(), true, false),
            (String::new(), true, true),
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].name, "GPU A");
        assert!(merged[0].attached && !merged[0].primary);
        assert!(merged[1].attached && merged[1].primary);
    }

    #[test]
    fn summary_lists_remote_flag_and_adapter_flags() {
        let info = EnvironmentInfo {
            remote_session: true,
            adapters: vec![AdapterInfo {
                name: "GPU A".into(),
                attached: true,
                primary: true,
            }],
        };
        assert_eq!(
            info.summary(),
            "environment: remote_session=true, adapters=[GPU A [attached] [primary]]"
        );
    }
}
