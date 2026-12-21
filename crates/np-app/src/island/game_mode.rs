//! Foreground game detection for the dynamic island's game mode.
//!
//! Pure heuristics (unit-tested below) classify the foreground executable,
//! window class and geometry. Detection never injects into or hooks another
//! process: it only inspects the foreground window and its executable path.

use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
    IsZoomed,
};

/// Result of one foreground game-mode probe.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameDetection {
    pub active: bool,
    /// Foreground executable basename (for diagnostics; empty when unknown).
    pub process: String,
}

fn window_class(hwnd: HWND) -> String {
    let mut buffer = [0u16; 128];
    // SAFETY: buffer is writable and sized for the class name.
    let length = unsafe { GetClassNameW(hwnd, &mut buffer) };
    if length <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

fn process_image_path(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    // SAFETY: opens a query-limited handle to the foreground process only.
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return String::new();
    };
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: `buffer` is writable and `length` advertises its capacity.
    let result = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    };
    // SAFETY: closes the handle opened above.
    let _ = unsafe { CloseHandle(handle) };
    if result.is_err() || length == 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

fn executable_name(path: &str) -> String {
    path.rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .trim()
        .to_ascii_lowercase()
}

fn is_shell_or_remote_class(class_lower: &str) -> bool {
    matches!(
        class_lower,
        "progman"
            | "workerw"
            | "shell_traywnd"
            | "shell_secondarytraywnd"
            | "tscshellcontainerclass"
            | "neatpaneisland"
    )
}

/// Desktop/browser/media/document/IDE foreground executables that are never
/// treated as a game even when they cover the whole monitor.
pub fn is_non_game_executable(exe_lower: &str, path_lower: &str, class_lower: &str) -> bool {
    if matches!(
        class_lower,
        "chrome_widgetwin_1"
            | "mozillawindowclass"
            | "iemodalwindow"
            | "applicationframewindow"
            | "cabinetwclass"
            | "explorerwclass"
            | "notepad"
            | "code"
            | "cursor"
            | "windowsterminal"
            | "consolewindowclass"
            | "vlcvideooutput"
            | "potplayermainwndclass"
            | "mpc-hc"
            | "mpc-be"
            | "wmp9"
    ) {
        return true;
    }
    if matches!(
        exe_lower,
        "chrome.exe"
            | "msedge.exe"
            | "firefox.exe"
            | "brave.exe"
            | "opera.exe"
            | "opera_gx.exe"
            | "vivaldi.exe"
            | "chromium.exe"
            | "iexplore.exe"
            | "360se.exe"
            | "360chrome.exe"
            | "qqbrowser.exe"
            | "sogouexplorer.exe"
            | "quark.exe"
            | "arc.exe"
            | "vlc.exe"
            | "potplayer.exe"
            | "potplayermini.exe"
            | "potplayermini64.exe"
            | "mpv.exe"
            | "mpc-hc.exe"
            | "mpc-hc64.exe"
            | "mpc-be.exe"
            | "mpc-be64.exe"
            | "wmplayer.exe"
            | "musicbee.exe"
            | "foobar2000.exe"
            | "cloudmusic.exe"
            | "qqmusic.exe"
            | "kugou.exe"
            | "spotify.exe"
            | "powerpnt.exe"
            | "wpp.exe"
            | "winword.exe"
            | "wps.exe"
            | "excel.exe"
            | "et.exe"
            | "acrord32.exe"
            | "acrobat.exe"
            | "sumatrapdf.exe"
            | "notepad.exe"
            | "notepad++.exe"
            | "code.exe"
            | "cursor.exe"
            | "devenv.exe"
            | "idea64.exe"
            | "pycharm64.exe"
            | "clion64.exe"
            | "rider64.exe"
            | "windowsterminal.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "cmd.exe"
            | "explorer.exe"
            | "discord.exe"
            | "wechat.exe"
            | "weixin.exe"
            | "qq.exe"
            | "telegram.exe"
            | "slack.exe"
            | "zoom.exe"
            | "ms-teams.exe"
            | "dingtalk.exe"
            | "feishu.exe"
            | "lark.exe"
            | "obs64.exe"
            | "obs32.exe"
            | "taskmgr.exe"
            | "mstsc.exe"
            // Screenshot / snipping overlays are fullscreen but never games.
            | "snipaste.exe"
            | "pixpin.exe"
            | "sharex.exe"
            | "snippingtool.exe"
            | "screenclippinghost.exe"
            | "screenshot.exe"
            | "greenshot.exe"
            | "flameshot.exe"
            | "faststone capture.exe"
            | "bandicam.exe"
            | "bandicamportable.exe"
    ) {
        return true;
    }
    // Path fallbacks for renamed browser/media builds.
    const NON_GAME_PATH_HINTS: &[&str] = &[
        "\\google\\chrome\\application\\",
        "\\microsoft\\edge\\application\\",
        "\\mozilla firefox\\",
        "\\windows\\explorer.exe",
        "\\windows\\system32\\notepad.exe",
        "\\videolan\\vlc\\",
        "\\dameware\\",
    ];
    NON_GAME_PATH_HINTS
        .iter()
        .any(|hint| path_lower.contains(hint))
}

fn has_known_game_path(path_lower: &str) -> bool {
    const GAME_PATH_HINTS: &[&str] = &[
        "\\steamapps\\common\\",
        "\\steamapps\\workshop\\",
        "\\epic games\\",
        "\\wegameapps\\",
        "\\wegame\\rail_apps\\",
        "\\riot games\\",
        "\\battle.net\\",
        "\\battlenet\\",
        "\\ubisoft game launcher\\games\\",
        "\\gog games\\",
        "\\gog galaxy\\games\\",
        "\\xboxgames\\",
        "\\ea games\\",
        "\\origin games\\",
        "\\minecraft\\",
        "\\.minecraft\\",
        "\\roblox\\",
    ];
    GAME_PATH_HINTS.iter().any(|hint| path_lower.contains(hint))
}

fn is_game_window_class(class_lower: &str) -> bool {
    matches!(
        class_lower,
        "unitywndclass"
            | "kunitywndclass"
            | "unrealwindow"
            | "sdl_app"
            | "glfw30"
            | "grcwindow"
            | "riotwindowclass"
    ) || class_lower.starts_with("unity")
        || class_lower.starts_with("unreal")
        || class_lower.starts_with("riot")
        || class_lower.starts_with("valorant")
}

fn is_known_game_executable(exe_lower: &str) -> bool {
    const GAME_EXES: &[&str] = &[
        "cs2.exe",
        "csgo.exe",
        "dota2.exe",
        "valorant-win64-shipping.exe",
        "league of legends.exe",
        "tslgame.exe",
        "r5apex.exe",
        "gta5.exe",
        "gta5_enhanced.exe",
        "rdr2.exe",
        "eldenring.exe",
        "witcher3.exe",
        "cyberpunk2077.exe",
        "genshinimpact.exe",
        "yuanshen.exe",
        "starrail.exe",
        "zenlesszonezero.exe",
        "client-win64-shipping.exe",
        "overwatch.exe",
        "fortniteclient-win64-shipping.exe",
        "minecraft.windows.exe",
        "robloxplayerbeta.exe",
        "destiny2.exe",
        "warframe.x64.exe",
        "monsterhunterworld.exe",
        "monsterhunterwilds.exe",
        "bg3.exe",
        "bg3_dx11.exe",
        "helldivers2.exe",
        "narakabladepoint.exe",
        "lol.exe",
        "crossfire.exe",
        "dnf.exe",
        "sekiro.exe",
        "darksoulsiii.exe",
        "armoredcore6.exe",
        "resident evil 4.exe",
        "re4.exe",
        "portal2.exe",
        "hl2.exe",
        "rocketleague.exe",
        "tm2020.exe",
        "fifa23.exe",
        "fc24.exe",
        "fc25.exe",
        "nba2k24.exe",
        "nba2k25.exe",
        "civilizationvi.exe",
        "civilizationvii.exe",
        "ageofempiresiv.exe",
        "starcraft ii.exe",
        "wow.exe",
        "wowclassic.exe",
        "hearthstone.exe",
        "diablo iv.exe",
        "diabloiv.exe",
        "pathofexile.exe",
        "pathofexile2.exe",
        "factorio.exe",
        "terraria.exe",
        "stardew valley.exe",
        "hollow_knight.exe",
        "hades.exe",
        "hades2.exe",
        "baldursgate3.exe",
    ];
    GAME_EXES.contains(&exe_lower)
}

/// Pure classification: whether a foreground window with these properties
/// looks like a game. `covers_monitor` is true only when the window rectangle
/// covers the whole monitor; `large_window` allows known game executables to
/// stay in game mode while borderless/windowed on most of the screen.
pub fn is_game_foreground(
    exe_lower: &str,
    path_lower: &str,
    class_lower: &str,
    covers_monitor: bool,
    large_window: bool,
    zoomed: bool,
) -> bool {
    if is_shell_or_remote_class(class_lower) {
        return false;
    }
    if is_non_game_executable(exe_lower, path_lower, class_lower) {
        return false;
    }
    let game_like = is_known_game_executable(exe_lower)
        || has_known_game_path(path_lower)
        || is_game_window_class(class_lower);
    if game_like {
        return large_window;
    }
    // Unknown executables only count when they are genuine fullscreen
    // (exclusive/borderless, not a maximized desktop window).
    covers_monitor && !zoomed
}

/// Probes the current foreground window against `monitor` (screen physical
/// pixels). Returns the process basename for diagnostics.
pub fn detect_foreground_game(monitor: &RECT) -> GameDetection {
    // SAFETY: plain foreground window query.
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0.is_null() || !unsafe { IsWindowVisible(foreground) }.as_bool() {
        return GameDetection::default();
    }
    let mut pid = 0u32;
    // SAFETY: pid output is writable.
    unsafe { GetWindowThreadProcessId(foreground, Some(&mut pid)) };
    // SAFETY: plain pid query.
    if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
        return GameDetection::default();
    }
    let class = window_class(foreground);
    let class_lower = class.to_ascii_lowercase();
    if is_shell_or_remote_class(&class_lower) {
        return GameDetection::default();
    }
    let mut rect = RECT::default();
    // SAFETY: rect output is writable.
    if unsafe { GetWindowRect(foreground, &mut rect) }.is_err() {
        return GameDetection::default();
    }
    let width = (rect.right - rect.left).max(0);
    let height = (rect.bottom - rect.top).max(0);
    if width <= 0 || height <= 0 {
        return GameDetection::default();
    }
    let mon_w = (monitor.right - monitor.left).max(1);
    let mon_h = (monitor.bottom - monitor.top).max(1);
    let covers = rect.left <= monitor.left
        && rect.top <= monitor.top
        && rect.right >= monitor.right
        && rect.bottom >= monitor.bottom;
    let large = covers || (width >= mon_w * 3 / 5 && height >= mon_h * 3 / 5);
    // SAFETY: plain window state query.
    let zoomed = unsafe { IsZoomed(foreground) }.as_bool();
    // Only spend a process handle query when the window is at least large.
    if !large && !zoomed {
        return GameDetection::default();
    }
    let path = process_image_path(pid);
    let path_lower = path.to_ascii_lowercase();
    let exe = executable_name(&path);
    let active = is_game_foreground(&exe, &path_lower, &class_lower, covers, large, zoomed);
    GameDetection {
        active,
        process: exe,
    }
}

/// True when the foreground window appears to be a game and at least covers
/// most of the target monitor (used by game mode to keep the HUD visible
/// instead of yielding to the fullscreen window).
pub fn foreground_game_active(monitor: &RECT) -> bool {
    detect_foreground_game(monitor).active
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browsers_and_media_are_never_game_mode() {
        assert!(is_non_game_executable(
            "chrome.exe",
            "c:\\chrome\\chrome.exe",
            "chrome_widgetwin_1"
        ));
        assert!(!is_game_foreground(
            "snipaste.exe",
            "d:\\tools\\snipaste\\snipaste.exe",
            "qt5qwindowicon",
            true,
            true,
            false
        ));
        assert!(!is_game_foreground(
            "snippingtool.exe",
            "c:\\windows\\system32\\snippingtool.exe",
            "applicationframewindow",
            true,
            true,
            false
        ));
        assert!(!is_game_foreground(
            "chrome.exe",
            "c:\\chrome\\chrome.exe",
            "chrome_widgetwin_1",
            true,
            true,
            false
        ));
        assert!(!is_game_foreground(
            "vlc.exe",
            "c:\\vlc\\vlc.exe",
            "vlcvideooutput",
            true,
            true,
            false
        ));
        assert!(!is_game_foreground(
            "potplayer.exe",
            "c:\\potplayer\\potplayer.exe",
            "potplayermainwndclass",
            true,
            true,
            false
        ));
    }

    #[test]
    fn known_games_and_engines_match() {
        assert!(is_game_foreground(
            "cs2.exe",
            "d:\\steam\\steamapps\\common\\counter-strike global offensive\\game\\bin\\win64\\cs2.exe",
            "sdl_app",
            true,
            true,
            false
        ));
        assert!(is_game_foreground(
            "mygame.exe",
            "e:\\games\\mygame\\mygame.exe",
            "unitywndclass",
            false,
            true,
            false
        ));
        assert!(!is_game_foreground(
            "mygame.exe",
            "e:\\games\\mygame\\mygame.exe",
            "unitywndclass",
            false,
            false,
            false
        ));
    }

    #[test]
    fn unknown_fullscreen_is_game_but_maximized_desktop_is_not() {
        assert!(is_game_foreground(
            "unknown.exe",
            "c:\\temp\\unknown.exe",
            "custom",
            true,
            true,
            false
        ));
        assert!(!is_game_foreground(
            "unknown.exe",
            "c:\\temp\\unknown.exe",
            "custom",
            true,
            true,
            true
        ));
        assert!(!is_game_foreground(
            "unknown.exe",
            "c:\\temp\\unknown.exe",
            "custom",
            false,
            true,
            false
        ));
        assert!(!is_game_foreground(
            "explorer.exe",
            "c:\\windows\\explorer.exe",
            "cabinetwclass",
            true,
            true,
            false
        ));
    }
}
