//! Port of the legacy `src/modern_menu_appearance_rules.h`.

use crate::modern_menu::Appearance;

pub const WINDOWS_11_MINIMUM_BUILD: u32 = 22000;

pub const fn is_windows_11_or_greater(major_version: u32, build_number: u32) -> bool {
    major_version > 10 || (major_version == 10 && build_number >= WINDOWS_11_MINIMUM_BUILD)
}

pub const fn resolve_for_windows(
    requested: Appearance,
    light_theme: bool,
    major_version: u32,
    build_number: u32,
) -> Appearance {
    if !matches!(requested, Appearance::FollowSystem) {
        return requested;
    }
    if is_windows_11_or_greater(major_version, build_number) {
        return Appearance::FollowSystem;
    }
    if light_theme {
        Appearance::OpaqueLight
    } else {
        Appearance::OpaqueDark
    }
}

pub fn resolve_for_current_windows(requested: Appearance, light_theme: bool) -> Appearance {
    let (major, build) = current_windows_version();
    resolve_for_windows(requested, light_theme, major, build)
}

fn current_windows_version() -> (u32, u32) {
    use std::sync::OnceLock;

    use windows::core::PCSTR;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;

    static CURRENT: OnceLock<(u32, u32)> = OnceLock::new();
    *CURRENT.get_or_init(|| {
        type RtlGetVersionProc = unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32;

        let module_name: Vec<u16> = "ntdll.dll"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: the module name is NUL-terminated.
        let Ok(module) = (unsafe { GetModuleHandleW(windows::core::PCWSTR(module_name.as_ptr())) })
        else {
            return (0, 0);
        };
        // SAFETY: the module handle is valid and the name is NUL-terminated.
        let Some(procedure) =
            (unsafe { GetProcAddress(module, PCSTR(c"RtlGetVersion".as_ptr().cast())) })
        else {
            return (0, 0);
        };
        // SAFETY: `RtlGetVersion` has this documented signature.
        let rtl_get_version: RtlGetVersionProc = unsafe { std::mem::transmute(procedure) };

        let mut version = OSVERSIONINFOW {
            dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
            ..OSVERSIONINFOW::default()
        };
        // SAFETY: the version structure is writable and correctly sized.
        if (unsafe { rtl_get_version(&mut version) }) != 0 {
            return (0, 0);
        }
        (version.dwMajorVersion, version.dwBuildNumber)
    })
}

pub const fn is_light_theme(appearance: Appearance, follow_system_light_theme: bool) -> bool {
    match appearance {
        Appearance::SystemLightBlur | Appearance::OpaqueLight => true,
        Appearance::SystemDarkBlur | Appearance::OpaqueDark => false,
        Appearance::FollowSystem => follow_system_light_theme,
    }
}

pub const fn uses_system_blur(appearance: Appearance) -> bool {
    matches!(
        appearance,
        Appearance::FollowSystem | Appearance::SystemLightBlur | Appearance::SystemDarkBlur
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_11_detection() {
        assert!(!is_windows_11_or_greater(10, 21999));
        assert!(is_windows_11_or_greater(10, 22000));
        assert!(is_windows_11_or_greater(11, 0));
    }

    #[test]
    fn resolves_follow_system_per_version() {
        assert_eq!(
            resolve_for_windows(Appearance::FollowSystem, true, 10, 22631),
            Appearance::FollowSystem
        );
        assert_eq!(
            resolve_for_windows(Appearance::FollowSystem, true, 10, 19045),
            Appearance::OpaqueLight
        );
        assert_eq!(
            resolve_for_windows(Appearance::FollowSystem, false, 10, 19045),
            Appearance::OpaqueDark
        );
        assert_eq!(
            resolve_for_windows(Appearance::SystemDarkBlur, true, 10, 19045),
            Appearance::SystemDarkBlur
        );
    }

    #[test]
    fn light_theme_and_blur_queries() {
        assert!(is_light_theme(Appearance::SystemLightBlur, false));
        assert!(is_light_theme(Appearance::OpaqueLight, false));
        assert!(!is_light_theme(Appearance::SystemDarkBlur, true));
        assert!(!is_light_theme(Appearance::OpaqueDark, true));
        assert!(is_light_theme(Appearance::FollowSystem, true));
        assert!(uses_system_blur(Appearance::FollowSystem));
        assert!(uses_system_blur(Appearance::SystemLightBlur));
        assert!(uses_system_blur(Appearance::SystemDarkBlur));
        assert!(!uses_system_blur(Appearance::OpaqueLight));
        assert!(!uses_system_blur(Appearance::OpaqueDark));
    }
}
