//! Minimal, dependency-free UI localization for UAD-ng.
//!
//! Every locale is a flat JSON object of `key -> text` pairs embedded into the
//! binary at compile time. `{placeholder}` tokens are filled in with
//! [`t_args`]. The global language is English unless the GUI selects another
//! one, so the CLI and the tests keep their original output.

use serde_json::from_str;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU8, Ordering};

const EN_JSON: &str = include_str!("../../../resources/assets/locales/en.json");
const RU_JSON: &str = include_str!("../../../resources/assets/locales/ru.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    English,
    Russian,
}

impl Language {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Russian => "ru",
        }
    }

    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "en" => Some(Self::English),
            "ru" => Some(Self::Russian),
            _ => None,
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(Language::English as u8);

/// Language the GUI currently renders in.
#[must_use]
pub fn current() -> Language {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Language::Russian,
        _ => Language::English,
    }
}

/// Sets the language used by [`t`], [`t_args`] and the `Display` impls.
pub fn set_language(language: Language) {
    CURRENT.store(language as u8, Ordering::Relaxed);
}

/// Resolves a stored config value. An empty or unknown code means "follow the
/// system language", matching the behaviour of the "Auto" setting.
#[must_use]
pub fn resolve(code: &str) -> Language {
    Language::from_code(code).unwrap_or_else(detect_system_language)
}

/// Best-effort detection of the OS display language.
#[must_use]
pub fn detect_system_language() -> Language {
    #[cfg(target_os = "windows")]
    {
        // SAFETY: `GetUserDefaultUILanguage` takes no arguments, reads an
        // immutable system setting, and has no preconditions.
        let lang_id = unsafe { GetUserDefaultUILanguage() };
        // Primary language identifier 0x19 is Russian; the low 10 bits hold it.
        if lang_id & 0x03ff == 0x19 {
            Language::Russian
        } else {
            Language::English
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let mut detected = Language::English;
        for name in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(value) = std::env::var(name) {
                if value.to_ascii_lowercase().starts_with("ru") {
                    detected = Language::Russian;
                    break;
                }
            }
        }
        detected
    }
}

#[cfg(target_os = "windows")]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetUserDefaultUILanguage() -> u16;
}

fn parse(json: &str) -> HashMap<String, String> {
    from_str(json).expect("translation catalogue must be valid JSON")
}

fn catalogue(language: Language) -> &'static HashMap<String, String> {
    static EN: LazyLock<HashMap<String, String>> = LazyLock::new(|| parse(EN_JSON));
    static RU: LazyLock<HashMap<String, String>> = LazyLock::new(|| parse(RU_JSON));
    match language {
        Language::English => &EN,
        Language::Russian => &RU,
    }
}

/// Returns the text for `key` in `language`, falling back to English and then
/// to the key itself when a translation is missing.
#[must_use]
pub fn text(language: Language, key: &'static str) -> &'static str {
    if let Some(value) = catalogue(language).get(key) {
        return value.as_str();
    }
    if let Some(value) = catalogue(Language::English).get(key) {
        return value.as_str();
    }
    key
}

/// [`t`] for an explicit language. Used by tests and by code that must stay in
/// a fixed language regardless of the UI setting.
#[must_use]
pub fn text_args(language: Language, key: &'static str, args: &[(&str, &str)]) -> String {
    let mut result = text(language, key).to_string();
    for (name, value) in args {
        result = result.replace(&format!("{{{name}}}"), value);
    }
    result
}

/// Returns the text for `key` in the language selected with [`set_language`].
#[must_use]
pub fn t(key: &'static str) -> &'static str {
    text(current(), key)
}

/// Returns the text for `key` with `{name}` placeholders replaced.
#[must_use]
pub fn t_args(key: &'static str, args: &[(&str, &str)]) -> String {
    text_args(current(), key, args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn keys(language: Language) -> BTreeSet<&'static str> {
        catalogue(language).keys().map(String::as_str).collect()
    }

    fn placeholders(value: &str) -> BTreeSet<&str> {
        let mut found = BTreeSet::new();
        let mut rest = value;
        while let Some(start) = rest.find('{') {
            let after = &rest[start + 1..];
            let Some(end) = after.find('}') else { break };
            found.insert(&after[..end]);
            rest = &after[end + 1..];
        }
        found
    }

    #[test]
    fn catalogues_have_identical_keys() {
        assert_eq!(keys(Language::English), keys(Language::Russian));
    }

    #[test]
    fn catalogues_have_no_empty_values() {
        for language in [Language::English, Language::Russian] {
            for (key, value) in catalogue(language) {
                assert!(!value.trim().is_empty(), "{key} is empty in {language:?}");
            }
        }
    }

    #[test]
    fn placeholders_match_between_languages() {
        for key in keys(Language::English) {
            let english = placeholders(text(Language::English, key));
            let russian = placeholders(text(Language::Russian, key));
            assert_eq!(english, russian, "placeholders differ for {key}");
        }
    }

    #[test]
    fn explicit_language_is_used() {
        assert_eq!(text(Language::English, "action.disable"), "Disable");
        assert_eq!(text(Language::Russian, "action.disable"), "Отключить");
        assert_eq!(
            text_args(
                Language::Russian,
                "list.review_selection",
                &[("count", "3")]
            ),
            "Проверить выбор (3)"
        );
    }

    #[test]
    fn missing_translation_falls_back_to_english() {
        assert_eq!(text(Language::Russian, "does.not.exist"), "does.not.exist");
    }
}
