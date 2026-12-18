//! Native Wi-Fi flyout backend for the top bar, backed by the Windows WLAN
//! API (`wlanapi.dll`) — no shell flyout / settings redirect.
//!
//! Provides snapshot enumeration (adapter state, current connection, visible
//! networks), scan requests, profile creation for open/WPA2/WPA3-PSK networks,
//! connect/disconnect, plus the pure layout used by the D2D popup renderer.

use std::ffi::c_void;
use std::ptr::null_mut;

use windows::core::{GUID, PCWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::WiFi::{
    dot11_BSS_type_infrastructure, WlanCloseHandle, WlanConnect, WlanDisconnect,
    WlanEnumInterfaces, WlanFreeMemory, WlanGetAvailableNetworkList, WlanOpenHandle,
    WlanQueryInterface, WlanScan, WlanSetProfile, DOT11_AUTH_ALGO_80211_OPEN, DOT11_AUTH_ALGO_OWE,
    DOT11_AUTH_ALGO_RSNA, DOT11_AUTH_ALGO_RSNA_PSK, DOT11_AUTH_ALGO_WPA, DOT11_AUTH_ALGO_WPA3,
    DOT11_AUTH_ALGO_WPA3_ENT, DOT11_AUTH_ALGO_WPA_PSK, DOT11_AUTH_ALGO_WPA3_SAE,
    DOT11_CIPHER_ALGO_TKIP, DOT11_SSID, WLAN_AVAILABLE_NETWORK, WLAN_AVAILABLE_NETWORK_CONNECTED,
    WLAN_AVAILABLE_NETWORK_HAS_PROFILE, WLAN_AVAILABLE_NETWORK_LIST,
    WLAN_CONNECTION_ATTRIBUTES, WLAN_CONNECTION_PARAMETERS, WLAN_INTERFACE_INFO_LIST,
    wlan_connection_mode_profile, wlan_intf_opcode_current_connection, wlan_interface_state_connected,
};
use windows::Win32::System::WindowsProgramming::MulDiv;
use windows::Win32::Foundation::RECT;

pub const NETWORK_WIDTH_DIP: i32 = 328;
pub const NETWORK_MAX_ROWS: usize = 8;

const NETWORK_PAD_DIP: i32 = 12;
const NETWORK_ROW_STEP_DIP: i32 = 46;
const NETWORK_ROW_H_DIP: i32 = 44;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetworkInfo {
    pub ssid: String,
    pub signal: u32,
    pub secured: bool,
    pub auth_alg: i32,
    pub cipher_alg: i32,
    pub has_profile: bool,
    pub profile_name: String,
    pub connected: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetworkSnapshot {
    pub available: bool,
    pub adapter_name: String,
    pub connected: bool,
    pub connected_ssid: String,
    pub connected_signal: u32,
    pub networks: Vec<NetworkInfo>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkHover {
    Row(usize),
    Refresh,
    Disconnect,
    Back,
    Input,
    Connect,
    Cancel,
}

pub struct NetworkLayout {
    pub title_rect: RECT,
    pub refresh_rect: RECT,
    pub status_rect: RECT,
    pub disconnect_rect: RECT,
    pub divider_rect: RECT,
    pub rows: Vec<RECT>,
    pub footer_rect: RECT,
    pub back_rect: RECT,
    pub prompt_rect: RECT,
    pub input_rect: RECT,
    pub connect_rect: RECT,
    pub cancel_rect: RECT,
    pub error_rect: RECT,
}

fn px(value: i32, dpi: u32) -> i32 {
    // SAFETY: pure arithmetic, no pointers.
    unsafe { MulDiv(value, dpi.max(96) as i32, 96) }.max(1)
}

fn px0(value: i32, dpi: u32) -> i32 {
    // SAFETY: pure arithmetic, no pointers.
    (unsafe { MulDiv(value, dpi.max(96) as i32, 96) }).max(0)
}

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right: right.max(left),
        bottom: bottom.max(top),
    }
}

/// Outer dropdown panel size in physical pixels.
pub fn network_panel_size_px(
    dpi: u32,
    row_count: usize,
    password_mode: bool,
    footer: bool,
) -> (i32, i32) {
    let width = px(NETWORK_WIDTH_DIP, dpi);
    if password_mode {
        return (width, px(184, dpi));
    }
    let rows = row_count.clamp(1, NETWORK_MAX_ROWS) as i32;
    let mut height = px(68, dpi) + rows * px(NETWORK_ROW_STEP_DIP, dpi);
    if footer {
        height += px(4, dpi) + px(22, dpi);
    }
    height += px(10, dpi);
    (width, height)
}

/// Pure layout of the Wi-Fi flyout in physical pixels.
pub fn layout_network(
    width: i32,
    height: i32,
    dpi: u32,
    row_count: usize,
    password_mode: bool,
    footer: bool,
) -> NetworkLayout {
    let pad = px(NETWORK_PAD_DIP, dpi);
    let mut layout = NetworkLayout {
        title_rect: RECT::default(),
        refresh_rect: RECT::default(),
        status_rect: RECT::default(),
        disconnect_rect: RECT::default(),
        divider_rect: RECT::default(),
        rows: Vec::new(),
        footer_rect: RECT::default(),
        back_rect: RECT::default(),
        prompt_rect: RECT::default(),
        input_rect: RECT::default(),
        connect_rect: RECT::default(),
        cancel_rect: RECT::default(),
        error_rect: RECT::default(),
    };
    if password_mode {
        let back_size = px(24, dpi);
        layout.back_rect = rect(pad, px(12, dpi), pad + back_size, px(12, dpi) + back_size);
        layout.title_rect = rect(
            layout.back_rect.right + px(8, dpi),
            px(12, dpi),
            width - pad,
            px(36, dpi),
        );
        layout.prompt_rect = rect(pad + px(2, dpi), px(46, dpi), width - pad, px(64, dpi));
        layout.input_rect = rect(pad, px(70, dpi), width - pad, px(104, dpi));
        let button_h = px(28, dpi);
        let button_top = px(114, dpi);
        let connect_w = px(84, dpi);
        let cancel_w = px(64, dpi);
        layout.connect_rect = rect(
            width - pad - connect_w,
            button_top,
            width - pad,
            button_top + button_h,
        );
        layout.cancel_rect = rect(
            layout.connect_rect.left - px(8, dpi) - cancel_w,
            button_top,
            layout.connect_rect.left - px(8, dpi),
            button_top + button_h,
        );
        layout.error_rect = rect(
            pad + px(2, dpi),
            px(150, dpi),
            width - pad,
            px(172, dpi).min(height),
        );
        return layout;
    }
    let title_top = px(10, dpi);
    let title_h = px(24, dpi);
    let refresh_size = px(24, dpi);
    layout.refresh_rect = rect(
        width - pad - refresh_size,
        title_top + (title_h - refresh_size) / 2,
        width - pad,
        title_top + (title_h - refresh_size) / 2 + refresh_size,
    );
    layout.title_rect = rect(
        pad,
        title_top,
        layout.refresh_rect.left - px(8, dpi),
        title_top + title_h,
    );
    let status_top = px(36, dpi);
    let status_h = px(22, dpi);
    let disconnect_w = px(60, dpi);
    layout.disconnect_rect = rect(
        width - pad - disconnect_w,
        status_top,
        width - pad,
        status_top + status_h,
    );
    layout.status_rect = rect(
        pad,
        status_top,
        layout.disconnect_rect.left - px(8, dpi),
        status_top + status_h,
    );
    layout.divider_rect = rect(pad, px(60, dpi), width - pad, px(60, dpi) + 1);
    let rows = row_count.clamp(1, NETWORK_MAX_ROWS);
    let rows_top = px(68, dpi);
    let step = px(NETWORK_ROW_STEP_DIP, dpi);
    let row_h = px(NETWORK_ROW_H_DIP, dpi);
    for index in 0..rows {
        let top = rows_top + index as i32 * step;
        layout.rows.push(rect(
            px(6, dpi),
            top,
            width - px(6, dpi),
            top + row_h,
        ));
    }
    if footer {
        let top = rows_top + rows as i32 * step + px(2, dpi);
        layout.footer_rect = rect(pad + px(4, dpi), top, width - pad, top + px(22, dpi));
    }
    layout
}

/// 1..=4 signal bars for a WLAN quality value (0..=100).
pub fn signal_bars(quality: u32) -> u8 {
    match quality {
        75..=u32::MAX => 4,
        50..=74 => 3,
        25..=49 => 2,
        _ => 1,
    }
}

/// Enterprise (802.1X) networks cannot be joined with a plain PSK password.
pub fn is_enterprise_auth(auth_alg: i32) -> bool {
    matches!(
        auth_alg,
        x if x == DOT11_AUTH_ALGO_RSNA.0
            || x == DOT11_AUTH_ALGO_WPA.0
            || x == DOT11_AUTH_ALGO_WPA3.0
            || x == DOT11_AUTH_ALGO_WPA3_ENT.0
    )
}

/// Enhanced Open (OWE) networks need a dedicated profile.
pub fn is_owe_auth(auth_alg: i32) -> bool {
    auth_alg == DOT11_AUTH_ALGO_OWE.0
}

/// Whether the network can be joined by asking the user for a passphrase.
pub fn needs_password(network: &NetworkInfo) -> bool {
    network.secured
        && !network.has_profile
        && !is_enterprise_auth(network.auth_alg)
        && !matches!(network.auth_alg, x if x == DOT11_AUTH_ALGO_OWE.0)
}

/// Maps the Windows auth/cipher algorithms to WLAN profile XML values.
pub fn profile_auth_encryption(auth_alg: i32, cipher_alg: i32) -> Option<(&'static str, &'static str)> {
    if auth_alg == DOT11_AUTH_ALGO_80211_OPEN.0 || auth_alg == 0 {
        return Some(("open", "none"));
    }
    if auth_alg == DOT11_AUTH_ALGO_WPA3_SAE.0 {
        return Some(("WPA3SAE", "AES"));
    }
    if auth_alg == DOT11_AUTH_ALGO_RSNA_PSK.0 {
        let enc = if cipher_alg == DOT11_CIPHER_ALGO_TKIP.0 {
            "TKIP"
        } else {
            "AES"
        };
        return Some(("WPA2PSK", enc));
    }
    if auth_alg == DOT11_AUTH_ALGO_WPA_PSK.0 {
        let enc = if cipher_alg == DOT11_CIPHER_ALGO_TKIP.0 {
            "TKIP"
        } else {
            "AES"
        };
        return Some(("WPAPSK", enc));
    }
    None
}

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Builds a WLAN profile XML for an open network.
pub fn open_profile_xml(ssid: &str) -> String {
    let name = xml_escape(ssid);
    format!(
        r#"<?xml version="1.0"?>
<WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1">
<name>{name}</name>
<SSIDConfig><SSID><name>{name}</name></SSID></SSIDConfig>
<connectionType>ESS</connectionType>
<connectionMode>auto</connectionMode>
<MSM><security><authEncryption><authentication>open</authentication><encryption>none</encryption><useOneX>false</useOneX></authEncryption></security></MSM>
</WLANProfile>"#
    )
}

/// Builds a WLAN profile XML for a WPA/WPA2/WPA3 pre-shared key network.
pub fn psk_profile_xml(ssid: &str, authentication: &str, encryption: &str, password: &str) -> String {
    let name = xml_escape(ssid);
    let key = xml_escape(password);
    format!(
        r#"<?xml version="1.0"?>
<WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1">
<name>{name}</name>
<SSIDConfig><SSID><name>{name}</name></SSID></SSIDConfig>
<connectionType>ESS</connectionType>
<connectionMode>auto</connectionMode>
<MSM><security><authEncryption><authentication>{authentication}</authentication><encryption>{encryption}</encryption><useOneX>false</useOneX></authEncryption><sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>{key}</keyMaterial></sharedKey></security></MSM>
</WLANProfile>"#
    )
}

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn utf16_fixed(bytes: &[u16]) -> String {
    let len = bytes.iter().position(|&c| c == 0).unwrap_or(bytes.len());
    String::from_utf16_lossy(&bytes[..len])
}

fn ssid_string(ssid: &DOT11_SSID) -> String {
    let len = (ssid.uSSIDLength as usize).min(ssid.ucSSID.len());
    String::from_utf8_lossy(&ssid.ucSSID[..len]).into_owned()
}

struct WlanSession {
    handle: HANDLE,
    guid: GUID,
    state: i32,
}

impl WlanSession {
    fn open() -> Result<Self, String> {
        let mut negotiated = 0u32;
        let mut handle = HANDLE::default();
        // SAFETY: standard WLAN client handle creation.
        let rc = unsafe { WlanOpenHandle(2, None, &mut negotiated, &mut handle) };
        if rc != 0 || handle.0.is_null() {
            return Err(format!("WlanOpenHandle failed ({rc})"));
        }
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = null_mut();
        // SAFETY: list is freed with WlanFreeMemory below.
        let rc = unsafe { WlanEnumInterfaces(handle, None, &mut list) };
        if rc != 0 || list.is_null() {
            // SAFETY: closes the just-opened handle.
            unsafe {
                let _ = WlanCloseHandle(handle, None);
            }
            return Err(format!("WlanEnumInterfaces failed ({rc})"));
        }
        let result = (|| {
            // SAFETY: list is a valid WLAN_INTERFACE_INFO_LIST with dwNumberOfItems entries.
            let count = unsafe { (*list).dwNumberOfItems as usize };
            if count == 0 {
                return None;
            }
            // SAFETY: InterfaceInfo is a variable-length array of at least `count` entries.
            let first = unsafe { (*list).InterfaceInfo.as_ptr().read() };
            Some(first)
        })();
        // SAFETY: frees the interface list allocated by WlanEnumInterfaces.
        unsafe {
            WlanFreeMemory(list as *const c_void);
        }
        let Some(info) = result else {
            // SAFETY: closes the WLAN handle.
            unsafe {
                let _ = WlanCloseHandle(handle, None);
            }
            return Err("no WLAN interface".to_owned());
        };
        Ok(Self {
            handle,
            guid: info.InterfaceGuid,
            state: info.isState.0,
        })
    }

    fn current_connection(&self) -> Option<(String, u32, i32)> {
        let mut size = 0u32;
        let mut data: *mut c_void = null_mut();
        // SAFETY: queries connection attributes; data is freed with WlanFreeMemory.
        let rc = unsafe {
            WlanQueryInterface(
                self.handle,
                &self.guid,
                wlan_intf_opcode_current_connection,
                None,
                &mut size,
                &mut data,
                None,
            )
        };
        if rc != 0 || data.is_null() {
            return None;
        }
        // SAFETY: data points to a WLAN_CONNECTION_ATTRIBUTES for current_connection.
        let attrs = unsafe { *(data as *const WLAN_CONNECTION_ATTRIBUTES) };
        // SAFETY: frees the query buffer.
        unsafe {
            WlanFreeMemory(data as *const c_void);
        }
        let ssid = ssid_string(&attrs.wlanAssociationAttributes.dot11Ssid);
        Some((
            ssid,
            attrs.wlanAssociationAttributes.wlanSignalQuality,
            attrs.isState.0,
        ))
    }

    fn available_networks(&self) -> Result<Vec<NetworkInfo>, u32> {
        let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = null_mut();
        // SAFETY: list is freed with WlanFreeMemory below.
        let rc = unsafe {
            WlanGetAvailableNetworkList(self.handle, &self.guid, 0, None, &mut list)
        };
        if rc != 0 || list.is_null() {
            return Err(rc);
        }
        let mut collected: Vec<WLAN_AVAILABLE_NETWORK> = Vec::new();
        // SAFETY: list is a valid WLAN_AVAILABLE_NETWORK_LIST.
        unsafe {
            let count = (*list).dwNumberOfItems as usize;
            let base = (*list).Network.as_ptr();
            for index in 0..count {
                collected.push(base.add(index).read());
            }
            WlanFreeMemory(list as *const c_void);
        }
        let mut merged: Vec<NetworkInfo> = Vec::new();
        for entry in collected {
            if !entry.bNetworkConnectable.as_bool() {
                continue;
            }
            let ssid = ssid_string(&entry.dot11Ssid);
            if ssid.is_empty() {
                continue;
            }
            let info = NetworkInfo {
                ssid,
                signal: entry.wlanSignalQuality.min(100),
                secured: entry.bSecurityEnabled.as_bool(),
                auth_alg: entry.dot11DefaultAuthAlgorithm.0,
                cipher_alg: entry.dot11DefaultCipherAlgorithm.0,
                has_profile: entry.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0,
                profile_name: utf16_fixed(&entry.strProfileName),
                connected: entry.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
            };
            if let Some(existing) = merged
                .iter_mut()
                .find(|item| item.ssid.eq_ignore_ascii_case(&info.ssid))
            {
                // Prefer the entry carrying a profile / live connection.
                if (!existing.has_profile && info.has_profile)
                    || (!existing.connected && info.connected)
                    || info.signal > existing.signal
                {
                    let keep_connected = existing.connected || info.connected;
                    *existing = info;
                    existing.connected = keep_connected;
                }
            } else {
                merged.push(info);
            }
        }
        Ok(merged)
    }

    fn set_profile(&self, xml: &str) -> Result<(), String> {
        let xml_w = wide_z(xml);
        let mut reason = 0u32;
        // SAFETY: XML string is NUL-terminated; reason code out pointer is valid.
        let rc = unsafe {
            WlanSetProfile(
                self.handle,
                &self.guid,
                0,
                PCWSTR(xml_w.as_ptr()),
                PCWSTR::null(),
                true,
                None,
                &mut reason,
            )
        };
        if rc != 0 {
            return Err(format!("WlanSetProfile failed ({rc}, reason {reason})"));
        }
        Ok(())
    }

    fn connect_profile(&self, profile: &str, ssid: &str) -> Result<(), String> {
        let profile_w = wide_z(profile);
        let bytes = ssid.as_bytes();
        let len = bytes.len().min(32);
        let mut dot11 = DOT11_SSID {
            uSSIDLength: len as u32,
            ..Default::default()
        };
        dot11.ucSSID[..len].copy_from_slice(&bytes[..len]);
        let params = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: PCWSTR(profile_w.as_ptr()),
            pDot11Ssid: &mut dot11,
            pDesiredBssidList: null_mut(),
            dot11BssType: dot11_BSS_type_infrastructure,
            dwFlags: 0,
        };
        // SAFETY: connection parameters reference NUL-terminated profile and live SSID.
        let rc = unsafe { WlanConnect(self.handle, &self.guid, &params, None) };
        if rc != 0 {
            return Err(format!("WlanConnect failed ({rc})"));
        }
        Ok(())
    }
}

impl Drop for WlanSession {
    fn drop(&mut self) {
        // SAFETY: closes the handle opened in WlanSession::open.
        unsafe {
            let _ = WlanCloseHandle(self.handle, None);
        }
    }
}

/// Reads adapter state, current connection and (optionally) available networks.
pub fn snapshot(include_networks: bool) -> NetworkSnapshot {
    let mut result = NetworkSnapshot::default();
    let session = match WlanSession::open() {
        Ok(session) => session,
        Err(error) => {
            result.error = Some(error);
            return result;
        }
    };
    result.available = true;
    if session.state == wlan_interface_state_connected.0 {
        if let Some((ssid, signal, state)) = session.current_connection() {
            if state == wlan_interface_state_connected.0 && !ssid.is_empty() {
                result.connected = true;
                result.connected_ssid = ssid;
                result.connected_signal = signal;
            }
        }
    }
    if include_networks {
        match session.available_networks() {
            Ok(mut networks) => {
                if result.connected {
                    for network in &mut networks {
                        if network.ssid.eq_ignore_ascii_case(&result.connected_ssid) {
                            network.connected = true;
                        }
                    }
                }
                networks.sort_by(|a, b| {
                    b.connected
                        .cmp(&a.connected)
                        .then_with(|| b.signal.cmp(&a.signal))
                        .then_with(|| a.ssid.to_lowercase().cmp(&b.ssid.to_lowercase()))
                });
                result.networks = networks;
            }
            Err(rc) => {
                result.error = Some(format!("WlanGetAvailableNetworkList failed ({rc})"));
            }
        }
    }
    result
}

/// Asks the WLAN service to start a background scan.
pub fn request_scan() -> Result<(), String> {
    let session = WlanSession::open()?;
    // SAFETY: wildcard scan on the active interface.
    let rc = unsafe { WlanScan(session.handle, &session.guid, None, None, None) };
    if rc != 0 {
        return Err(format!("WlanScan failed ({rc})"));
    }
    Ok(())
}

/// Connects using an existing profile or creates an open profile.
pub fn connect_network(network: &NetworkInfo) -> Result<(), String> {
    let session = WlanSession::open()?;
    if network.has_profile && !network.profile_name.is_empty() {
        return session.connect_profile(&network.profile_name, &network.ssid);
    }
    if network.secured {
        return Err("password required".to_owned());
    }
    session.set_profile(&open_profile_xml(&network.ssid))?;
    session.connect_profile(&network.ssid, &network.ssid)
}

/// Creates/updates a PSK profile with `password` and connects to `ssid`.
pub fn connect_with_password(
    ssid: &str,
    auth_alg: i32,
    cipher_alg: i32,
    password: &str,
) -> Result<(), String> {
    let (authentication, encryption) =
        profile_auth_encryption(auth_alg, cipher_alg).ok_or_else(|| "unsupported security".to_owned())?;
    if authentication == "open" {
        return Err("open network does not take a password".to_owned());
    }
    let session = WlanSession::open()?;
    let xml = psk_profile_xml(ssid, authentication, encryption, password);
    session.set_profile(&xml)?;
    session.connect_profile(ssid, ssid)
}

/// Disconnects the active WLAN interface from its current network.
pub fn disconnect() -> Result<(), String> {
    let session = WlanSession::open()?;
    // SAFETY: disconnect on the active interface.
    let rc = unsafe { WlanDisconnect(session.handle, &session.guid, None) };
    if rc != 0 {
        return Err(format!("WlanDisconnect failed ({rc})"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_bars_scale_from_quality() {
        assert_eq!(signal_bars(0), 1);
        assert_eq!(signal_bars(24), 1);
        assert_eq!(signal_bars(25), 2);
        assert_eq!(signal_bars(49), 2);
        assert_eq!(signal_bars(50), 3);
        assert_eq!(signal_bars(74), 3);
        assert_eq!(signal_bars(75), 4);
        assert_eq!(signal_bars(100), 4);
    }

    #[test]
    fn auth_encryption_mapping_covers_common_networks() {
        assert_eq!(profile_auth_encryption(1, 0), Some(("open", "none")));
        assert_eq!(profile_auth_encryption(7, 4), Some(("WPA2PSK", "AES")));
        assert_eq!(profile_auth_encryption(7, 2), Some(("WPA2PSK", "TKIP")));
        assert_eq!(profile_auth_encryption(4, 2), Some(("WPAPSK", "TKIP")));
        assert_eq!(profile_auth_encryption(9, 4), Some(("WPA3SAE", "AES")));
        assert_eq!(profile_auth_encryption(6, 4), None);
        assert!(is_enterprise_auth(6));
        assert!(!is_enterprise_auth(7));
    }

    #[test]
    fn profile_xml_escapes_ssid_and_password() {
        let xml = psk_profile_xml("a&b<c", "WPA2PSK", "AES", "p\"w'd>e");
        assert!(xml.contains("<name>a&amp;b&lt;c</name>"));
        assert!(xml.contains("<keyMaterial>p&quot;w&apos;d&gt;e</keyMaterial>"));
        let open = open_profile_xml("Cafe");
        assert!(open.contains("<authentication>open</authentication>"));
        assert!(!open.contains("sharedKey"));
    }

    #[test]
    fn password_only_for_new_secured_personal_networks() {
        let mut net = NetworkInfo {
            ssid: "x".into(),
            secured: true,
            auth_alg: 7,
            ..Default::default()
        };
        assert!(needs_password(&net));
        net.has_profile = true;
        assert!(!needs_password(&net));
        net.has_profile = false;
        net.auth_alg = 6;
        assert!(!needs_password(&net));
        net.auth_alg = 1;
        net.secured = false;
        assert!(!needs_password(&net));
    }

    #[test]
    fn panel_layout_tiles_stay_inside_bounds() {
        let (w, h) = network_panel_size_px(120, 5, false, true);
        let layout = layout_network(w, h, 120, 5, false, true);
        assert_eq!(layout.rows.len(), 5);
        for pair in layout.rows.windows(2) {
            assert!(pair[0].bottom < pair[1].top);
        }
        for row in &layout.rows {
            assert!(row.left >= 0 && row.right <= w && row.top >= 0 && row.bottom <= h);
        }
        assert!(layout.footer_rect.bottom <= h);
        assert!(layout.refresh_rect.right <= w);
        assert!(layout.disconnect_rect.left >= layout.status_rect.right);
        let (pw, ph) = network_panel_size_px(120, 5, true, false);
        let pwd = layout_network(pw, ph, 120, 5, true, false);
        assert!(pwd.input_rect.bottom < pwd.connect_rect.top);
        assert!(pwd.cancel_rect.right < pwd.connect_rect.left);
        assert!(pwd.error_rect.bottom <= ph);
        assert!(pwd.back_rect.right <= pwd.title_rect.left);
    }
}
