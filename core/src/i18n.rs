//! Translations, powered by Fluent (`locales/<lang>/*.ftl`).
//!
//! No user-visible text is written in the code: everything goes through a
//! message id. Languages are discovered at build time from the `locales/`
//! folder, so adding one needs no code change. English is the fallback for
//! any missing message.
//!
//! Numbers and units are formatted with separators taken from the language
//! files themselves (`number-decimal-separator`, `unit-khz`...), which keeps
//! the code locale-agnostic.

use fluent_bundle::{FluentBundle, FluentResource};
use unic_langid::LanguageIdentifier;

pub use fluent_bundle::{FluentArgs, FluentValue};

include!(concat!(env!("OUT_DIR"), "/locales.rs"));

const FALLBACK: &str = "en";

pub struct Localizer {
    language: String,
    bundle: FluentBundle<FluentResource>,
    fallback: FluentBundle<FluentResource>,
}

impl std::fmt::Debug for Localizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Localizer").field("language", &self.language).finish()
    }
}

/// Language tags shipped in this build (`["en", "fr", ...]`).
pub fn available_languages() -> Vec<&'static str> {
    LOCALES.iter().map(|(tag, _)| *tag).collect()
}

/// Picks the best shipped language for the user's preferences
/// (most preferred first, e.g. `["fr-FR", "en-US"]`).
pub fn negotiate(preferred: &[String]) -> String {
    use fluent_langneg::{NegotiationStrategy, negotiate_languages};

    let requested: Vec<LanguageIdentifier> = preferred.iter().filter_map(|p| p.parse().ok()).collect();
    let available: Vec<LanguageIdentifier> = available_languages().iter().filter_map(|p| p.parse().ok()).collect();
    let default: LanguageIdentifier = FALLBACK.parse().unwrap();
    let chosen = negotiate_languages(&requested, &available, Some(&default), NegotiationStrategy::Lookup);
    chosen.first().map(|l| l.to_string()).unwrap_or_else(|| FALLBACK.to_owned())
}

fn build_bundle(tag: &str) -> Option<FluentBundle<FluentResource>> {
    let (_, sources) = LOCALES.iter().find(|(t, _)| *t == tag)?;
    let langid: LanguageIdentifier = tag.parse().ok()?;
    let mut bundle = FluentBundle::new(vec![langid]);
    // Unicode isolation marks show up as boxes in some Win32 controls.
    bundle.set_use_isolating(false);
    for src in sources.iter() {
        let res = match FluentResource::try_new((*src).to_owned()) {
            Ok(r) => r,
            Err((r, _errors)) => r,
        };
        bundle.add_resource_overriding(res);
    }
    Some(bundle)
}

impl Localizer {
    /// Builds a localizer for the best match among `preferred`.
    pub fn new(preferred: &[String]) -> Self {
        Self::for_language(&negotiate(preferred))
    }

    /// Builds a localizer for an exact shipped language, falling back to
    /// English if it does not exist.
    pub fn for_language(tag: &str) -> Self {
        let fallback = build_bundle(FALLBACK).expect("English translations are required");
        match build_bundle(tag) {
            Some(bundle) => Self { language: tag.to_owned(), bundle, fallback },
            None => Self { language: FALLBACK.to_owned(), bundle: build_bundle(FALLBACK).unwrap(), fallback },
        }
    }

    pub fn language(&self) -> &str {
        &self.language
    }

    /// Text of a message without arguments.
    pub fn text(&self, id: &str) -> String {
        self.format(id, None)
    }

    /// Text of a message with arguments. Missing messages fall back to
    /// English, then to the id itself (visible but never a crash).
    pub fn format(&self, id: &str, args: Option<&FluentArgs>) -> String {
        for bundle in [&self.bundle, &self.fallback] {
            if let Some(pattern) = bundle.get_message(id).and_then(|m| m.value()) {
                let mut errors = Vec::new();
                return bundle.format_pattern(pattern, args, &mut errors).into_owned();
            }
        }
        id.to_owned()
    }

    /// Shortcut for one string argument.
    pub fn format1(&self, id: &str, name: &'static str, value: impl Into<String>) -> String {
        let mut args = FluentArgs::new();
        args.set(name, FluentValue::from(value.into()));
        self.format(id, Some(&args))
    }

    /// Shortcut for a count argument (plural rules).
    pub fn count(&self, id: &str, count: usize) -> String {
        let mut args = FluentArgs::new();
        args.set("count", FluentValue::from(count));
        self.format(id, Some(&args))
    }

    /// Formats a number with the separators of the current language.
    pub fn number(&self, value: f64, decimals: usize) -> String {
        let decimal_sep = self.text("number-decimal-separator");
        let group_sep = self.text("number-group-separator");
        format_number(value, decimals, &decimal_sep, &group_sep)
    }

    fn unit(&self, id: &str, value: f64, decimals: usize) -> String {
        self.format1(id, "value", self.number(value, decimals))
    }

    /// `48 kHz`, `44,1 kHz`...
    pub fn khz(&self, value: f64) -> String {
        let decimals = if value.fract() == 0.0 { 0 } else { 1 };
        self.unit("unit-khz", value, decimals)
    }

    pub fn kbps(&self, value: f64) -> String {
        self.unit("unit-kbps", value, 0)
    }

    pub fn ms(&self, value: f64) -> String {
        self.unit("unit-ms", value, 0)
    }

    /// Formats a calendar date with the language's pattern.
    pub fn date(&self, year: i64, month: u32, day: u32) -> String {
        let mut args = FluentArgs::new();
        args.set("year", FluentValue::from(year.to_string()));
        args.set("month", FluentValue::from(format!("{month:02}")));
        args.set("day", FluentValue::from(format!("{day:02}")));
        self.format("format-date", Some(&args))
    }

    /// Joins a list the way the language does ("A, B and C").
    pub fn list(&self, items: &[String]) -> String {
        match items {
            [] => String::new(),
            [one] => one.clone(),
            [rest @ .., last] => {
                let mut args = FluentArgs::new();
                args.set("first", FluentValue::from(rest.join(&self.text("list-separator"))));
                args.set("last", FluentValue::from(last.clone()));
                self.format("list-and", Some(&args))
            }
        }
    }
}

/// Converts a Unix timestamp (seconds) plus a UTC offset into a calendar
/// date. Algorithm from Howard Hinnant's `civil_from_days`.
pub fn civil_date(unix: i64, utc_offset_secs: i64) -> (i64, u32, u32) {
    let days = (unix + utc_offset_secs).div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn format_number(value: f64, decimals: usize, decimal_sep: &str, group_sep: &str) -> String {
    let raw = format!("{:.*}", decimals, value.abs());
    let (int_part, frac_part) = match raw.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (raw.as_str(), None),
    };
    let mut grouped = String::new();
    let digits: Vec<char> = int_part.chars().collect();
    for (i, c) in digits.iter().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push_str(group_sep);
        }
        grouped.push(*c);
    }
    let mut out = String::new();
    if value < 0.0 && raw.chars().any(|c| c != '0' && c != '.') {
        out.push('-');
    }
    out.push_str(&grouped);
    if let Some(f) = frac_part {
        out.push_str(decimal_sep);
        out.push_str(f);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ships_english_and_french() {
        let langs = available_languages();
        assert!(langs.contains(&"en"));
        assert!(langs.contains(&"fr"));
    }

    #[test]
    fn negotiation_picks_region_match_and_falls_back() {
        assert_eq!(negotiate(&["fr-FR".into(), "en-US".into()]), "fr");
        assert_eq!(negotiate(&["fr-CA".into()]), "fr");
        assert_eq!(negotiate(&["de-DE".into(), "en-GB".into()]), "en");
        assert_eq!(negotiate(&["ja-JP".into()]), "en");
        assert_eq!(negotiate(&[]), "en");
    }

    #[test]
    fn every_language_has_every_english_message() {
        let en = LOCALES.iter().find(|(t, _)| *t == "en").unwrap();
        let en_ids = message_ids(en.1);
        for (tag, sources) in LOCALES {
            let ids = message_ids(sources);
            let missing: Vec<_> = en_ids.iter().filter(|id| !ids.contains(*id)).collect();
            assert!(missing.is_empty(), "{tag} is missing {missing:?}");
        }
    }

    #[test]
    fn every_file_parses_cleanly() {
        for (tag, sources) in LOCALES {
            for src in sources.iter() {
                if let Err((_, errors)) = FluentResource::try_new((*src).to_owned()) {
                    panic!("{tag}: {errors:?}");
                }
            }
        }
    }

    #[test]
    fn every_message_used_by_the_rules_exists() {
        use crate::rules::{Finding, FindingKind, Severity};
        let kinds = [
            FindingKind::HdmiAllGood,
            FindingKind::HdmiStereoOnly,
            FindingKind::AtmosAvailable,
            FindingKind::AtmosReady,
            FindingKind::DtsxAvailable,
            FindingKind::DtsxReady,
            FindingKind::FormatRefusedByWindows { format: "x" },
            FindingKind::HdmiUnknownSink,
            FindingKind::HandsFreeActive { apps: vec![] },
            FindingKind::HandsFreeBlocked,
            FindingKind::BluetoothAllGood,
        ];
        let en = Localizer::for_language("en");
        for kind in kinds {
            let f = Finding {
                device_id: String::new(),
                device_name: String::new(),
                kind,
                severity: Severity::Ok,
                proposal: None,
            };
            let id = f.message_id();
            assert!(en.bundle.has_message(id), "missing {id}");
        }
    }

    fn message_ids(sources: &[&str]) -> Vec<String> {
        sources
            .iter()
            .flat_map(|s| s.lines())
            .filter_map(|l| {
                let (id, _) = l.split_once(" =")?;
                let ok = !id.is_empty()
                    && id.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                    && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
                ok.then(|| id.to_owned())
            })
            .collect()
    }

    #[test]
    fn plurals_and_args() {
        let en = Localizer::for_language("en");
        let fr = Localizer::for_language("fr");
        assert_eq!(en.count("overview-pending", 1), "1 thing can be improved.");
        assert_eq!(en.count("overview-pending", 3), "3 things can be improved.");
        assert_eq!(fr.count("overview-pending", 1), "1 point peut être amélioré.");
        assert_eq!(fr.count("overview-pending", 2), "2 points peuvent être améliorés.");
    }

    #[test]
    fn numbers_follow_locale() {
        let en = Localizer::for_language("en");
        let fr = Localizer::for_language("fr");
        assert_eq!(en.khz(44.1), "44.1 kHz");
        assert_eq!(fr.khz(44.1), "44,1\u{a0}kHz");
        assert_eq!(en.kbps(990.0), "990 kbps");
        assert_eq!(en.number(1234567.5, 1), "1,234,567.5");
        assert_eq!(fr.number(1234567.5, 1), "1\u{202f}234\u{202f}567,5");
        assert_eq!(en.ms(120.0), "120 ms");
    }

    #[test]
    fn dates_follow_locale() {
        let (y, m, d) = civil_date(1_796_342_400, 0); // 2026-12-04 UTC
        assert_eq!((y, m, d), (2026, 12, 4));
        assert_eq!(Localizer::for_language("fr").date(y, m, d), "04/12/2026");
        assert_eq!(Localizer::for_language("en").date(y, m, d), "2026-12-04");
        assert_eq!(civil_date(0, 0), (1970, 1, 1));
        assert_eq!(civil_date(-1, 0), (1969, 12, 31));
    }

    #[test]
    fn lists_follow_locale() {
        let items = vec!["Discord".to_owned(), "Teams".to_owned(), "Zoom".to_owned()];
        assert_eq!(Localizer::for_language("en").list(&items), "Discord, Teams and Zoom");
        assert_eq!(Localizer::for_language("fr").list(&items), "Discord, Teams et Zoom");
        assert_eq!(Localizer::for_language("fr").list(&items[..1]), "Discord");
    }

    #[test]
    fn unknown_language_falls_back_to_english() {
        assert_eq!(Localizer::for_language("xx").language(), "en");
        assert_eq!(Localizer::for_language("en").text("no-such-message"), "no-such-message");
    }
}
