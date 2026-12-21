//! Port of the legacy `src/shortcut_application_rules.h`.

pub fn upper_ascii(value: u16) -> u16 {
    if (b'a' as u16..=b'z' as u16).contains(&value) {
        value - b'a' as u16 + b'A' as u16
    } else {
        value
    }
}

pub fn trim(value: &[u16]) -> &[u16] {
    let is_space =
        |c: u16| c == b' ' as u16 || c == b'\t' as u16 || c == b'\r' as u16 || c == b'\n' as u16;
    let mut start = 0;
    while start < value.len() && is_space(value[start]) {
        start += 1;
    }
    let mut end = value.len();
    while end > start && is_space(value[end - 1]) {
        end -= 1;
    }
    &value[start..end]
}

pub fn equals_ignore_case(left: &[u16], right: &[u16]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .all(|(&l, &r)| upper_ascii(l) == upper_ascii(r))
}

pub fn starts_with_ignore_case(value: &[u16], prefix: &[u16]) -> bool {
    value.len() >= prefix.len() && equals_ignore_case(&value[..prefix.len()], prefix)
}

pub fn contains_ignore_case(value: &[u16], token: &[u16]) -> bool {
    if token.is_empty() {
        return true;
    }
    if value.len() < token.len() {
        return false;
    }
    (0..=value.len() - token.len())
        .any(|offset| equals_ignore_case(&value[offset..offset + token.len()], token))
}

pub fn has_extension(path: &[u16], extension: &[u16]) -> bool {
    let path = trim(path);
    path.len() >= extension.len()
        && equals_ignore_case(&path[path.len() - extension.len()..], extension)
}

pub fn looks_like_applications_parsing_name(value: &[u16]) -> bool {
    let value = trim(value);
    contains_ignore_case(value, &wide("SHELL:APPSFOLDER"))
        || contains_ignore_case(value, &wide("APPSFOLDER\\"))
        || contains_ignore_case(value, &wide("{4234D49B-0245-4DF3-B780-3893943456E1}"))
}

pub fn looks_like_app_user_model_id(value: &[u16]) -> bool {
    let value = trim(value);
    let Some(separator) = value.iter().position(|&c| c == b'!' as u16) else {
        return false;
    };
    if separator == 0 || separator + 1 >= value.len() {
        return false;
    }
    !value
        .iter()
        .any(|&c| c == b'\\' as u16 || c == b'/' as u16 || c == b':' as u16)
}

pub fn is_explorer_executable(path: &[u16]) -> bool {
    let path = trim(path);
    let path = match path
        .iter()
        .rposition(|&c| c == b'\\' as u16 || c == b'/' as u16)
    {
        Some(separator) => &path[separator + 1..],
        None => path,
    };
    equals_ignore_case(path, &wide("EXPLORER.EXE"))
}

pub fn is_applications_shell_link_target(
    resolved_path: &[u16],
    arguments: &[u16],
    app_user_model_id: &[u16],
    target_parsing_path: &[u16],
    applications_pidl_target: bool,
) -> bool {
    if applications_pidl_target || !trim(app_user_model_id).is_empty() {
        return true;
    }
    if looks_like_applications_parsing_name(target_parsing_path) {
        return true;
    }
    if trim(resolved_path).is_empty() && looks_like_app_user_model_id(target_parsing_path) {
        return true;
    }
    is_explorer_executable(resolved_path) && looks_like_applications_parsing_name(arguments)
}

pub fn is_steam_application_url(url: &[u16]) -> bool {
    let url = trim(url);
    let prefixes = [wide("STEAM://RUNGAMEID/"), wide("STEAM://RUN/")];
    for prefix in &prefixes {
        if !starts_with_ignore_case(url, prefix) {
            continue;
        }
        let mut cursor = prefix.len();
        let first_digit = cursor;
        while cursor < url.len() && (b'0' as u16..=b'9' as u16).contains(&url[cursor]) {
            cursor += 1;
        }
        if cursor == first_digit {
            return false;
        }
        if cursor == url.len() {
            return true;
        }
        let suffix = url[cursor];
        return suffix == b'/' as u16
            || suffix == b'?' as u16
            || suffix == b'#' as u16
            || suffix == b' ' as u16
            || suffix == b'\t' as u16
            || suffix == b'\r' as u16
            || suffix == b'\n' as u16;
    }
    false
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_case_helpers() {
        assert!(equals_ignore_case(
            &wide("Explorer.EXE"),
            &wide("EXPLORER.exe")
        ));
        assert!(starts_with_ignore_case(
            &wide("Steam://run/123"),
            &wide("STEAM://RUN/")
        ));
        assert!(contains_ignore_case(
            &wide("shell:AppsFolder\\x"),
            &wide("appsfolder\\")
        ));
        assert!(has_extension(&wide(" C:\\a.txt \t"), &wide(".TXT")));
    }

    #[test]
    fn aumid_and_parsing_names() {
        assert!(looks_like_app_user_model_id(&wide(
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
        )));
        assert!(!looks_like_app_user_model_id(&wide("no-bang")));
        assert!(!looks_like_app_user_model_id(&wide("!leading")));
        assert!(!looks_like_app_user_model_id(&wide("trailing!")));
        assert!(!looks_like_app_user_model_id(&wide("a!b\\c")));
        assert!(looks_like_applications_parsing_name(&wide(
            "::{4234D49B-0245-4DF3-B780-3893943456E1}"
        )));
    }

    #[test]
    fn shell_link_target_detection() {
        assert!(is_applications_shell_link_target(
            &[],
            &[],
            &wide("App"),
            &[],
            false
        ));
        assert!(is_applications_shell_link_target(
            &[],
            &[],
            &[],
            &wide("shell:AppsFolder\\x"),
            false
        ));
        assert!(is_applications_shell_link_target(
            &[],
            &[],
            &[],
            &wide("Pkg!App"),
            false
        ));
        assert!(is_applications_shell_link_target(
            &wide("C:\\Windows\\explorer.exe"),
            &wide("shell:AppsFolder\\x"),
            &[],
            &[],
            false
        ));
        assert!(!is_applications_shell_link_target(
            &wide("notepad.exe"),
            &[],
            &[],
            &[],
            false
        ));
        assert!(is_explorer_executable(&wide("C:\\Windows\\EXPLORER.EXE")));
    }

    #[test]
    fn steam_urls() {
        assert!(is_steam_application_url(&wide("steam://rungameid/730")));
        assert!(is_steam_application_url(&wide("STEAM://RUN/123?foo")));
        assert!(is_steam_application_url(&wide("STEAM://RUN/123 ")));
        assert!(!is_steam_application_url(&wide("STEAM://RUN/")));
        assert!(!is_steam_application_url(&wide("STEAM://RUN/abc")));
        assert!(!is_steam_application_url(&wide("https://steam/1")));
    }
}
