//! Which languages the user prefers, as BCP-47 tags, most preferred first.

/// On Windows: `GetUserPreferredUILanguages`. Elsewhere (development, tests):
/// the `LC_ALL` / `LC_MESSAGES` / `LANG` environment variables.
pub fn preferred_languages() -> Vec<String> {
    #[cfg(windows)]
    {
        let langs = crate::platform::windows::locale::user_preferred_ui_languages();
        if !langs.is_empty() {
            return langs;
        }
    }
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .filter_map(|v| posix_to_bcp47(&v))
        .take(1)
        .collect()
}

/// `fr_FR.UTF-8` → `fr-FR`. `C` / `POSIX` / empty → `None`.
pub fn posix_to_bcp47(value: &str) -> Option<String> {
    let base = value.split(['.', '@']).next()?.trim();
    if base.is_empty() || base == "C" || base == "POSIX" {
        return None;
    }
    Some(base.replace('_', "-"))
}

/// Splits a Windows multi-string (`fr-FR\0en-US\0\0`) into tags.
pub fn split_multi_sz(buffer: &[u16]) -> Vec<String> {
    buffer.split(|c| *c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_values() {
        assert_eq!(posix_to_bcp47("fr_FR.UTF-8").as_deref(), Some("fr-FR"));
        assert_eq!(posix_to_bcp47("de_DE@euro").as_deref(), Some("de-DE"));
        assert_eq!(posix_to_bcp47("C"), None);
        assert_eq!(posix_to_bcp47(""), None);
    }

    #[test]
    fn multi_sz() {
        let buf: Vec<u16> = "fr-FR\0en-US\0\0".encode_utf16().collect();
        assert_eq!(split_multi_sz(&buf), vec!["fr-FR", "en-US"]);
    }
}
