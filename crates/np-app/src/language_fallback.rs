//! Port of the legacy `src/language_fallback.h`.

/// Parsed BCP-47-ish language tag.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LanguageTagParts {
    /// Lower-case tag with `_` normalized to `-`.
    pub normalized: String,
    /// Primary language subtag.
    pub language: String,
    /// Four-letter script subtag, if present.
    pub script: String,
    /// Two- or three-letter region subtag, if present.
    pub region: String,
}

/// Chinese script variant inferred from script or region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChineseVariant {
    /// Not Chinese, or no variant clue.
    Unknown,
    /// Simplified Chinese.
    Simplified,
    /// Traditional Chinese.
    Traditional,
}

/// Parses a language tag, matching `ParseLanguageTag`.
#[must_use]
pub fn parse_language_tag(value: &str) -> LanguageTagParts {
    let mut result = LanguageTagParts {
        normalized: value
            .chars()
            .map(|character| {
                if character == '_' {
                    '-'
                } else {
                    character.to_ascii_lowercase()
                }
            })
            .collect(),
        ..Default::default()
    };

    let mut begin = 0usize;
    let mut part = 0usize;
    while begin < result.normalized.len() {
        let end = result.normalized[begin..]
            .find('-')
            .map(|offset| begin + offset);
        let token = &result.normalized[begin..end.unwrap_or(result.normalized.len())];
        if part == 0 {
            result.language = token.to_owned();
        } else if token.len() == 4 && result.script.is_empty() {
            result.script = token.to_owned();
        } else if (token.len() == 2 || token.len() == 3) && result.region.is_empty() {
            result.region = token.to_owned();
        }
        part += 1;
        let Some(end) = end else {
            break;
        };
        begin = end + 1;
    }
    result
}

/// Infers the Chinese variant of a tag.
#[must_use]
pub fn chinese_variant(tag: &LanguageTagParts) -> ChineseVariant {
    if tag.language != "zh" {
        return ChineseVariant::Unknown;
    }
    if tag.script == "hant"
        || tag.region == "hk"
        || tag.region == "mo"
        || tag.region == "tw"
    {
        return ChineseVariant::Traditional;
    }
    if tag.script == "hans"
        || tag.region == "cn"
        || tag.region == "my"
        || tag.region == "sg"
    {
        return ChineseVariant::Simplified;
    }
    ChineseVariant::Unknown
}

/// Whether the Spanish region belongs to Latin America.
#[must_use]
pub fn is_latin_american_spanish_region(region: &str) -> bool {
    matches!(
        region,
        "419"
            | "ar"
            | "bo"
            | "cl"
            | "co"
            | "cr"
            | "cu"
            | "do"
            | "ec"
            | "gt"
            | "hn"
            | "mx"
            | "ni"
            | "pa"
            | "pe"
            | "pr"
            | "py"
            | "sv"
            | "uy"
            | "ve"
    )
}

/// Scores a candidate against the requested tag, matching the legacy math.
#[must_use]
pub fn match_score(requested: &LanguageTagParts, candidate: &LanguageTagParts) -> i32 {
    if requested.language.is_empty() || requested.language != candidate.language {
        return -1;
    }

    let mut score = 100;
    if requested.script == candidate.script && !requested.script.is_empty() {
        score += 100;
    }
    if requested.region == candidate.region && !requested.region.is_empty() {
        score += 200;
    }

    if requested.language == "zh" {
        let requested_variant = chinese_variant(requested);
        let candidate_variant = chinese_variant(candidate);
        if requested_variant != ChineseVariant::Unknown
            && candidate_variant != ChineseVariant::Unknown
        {
            if requested_variant != candidate_variant {
                return -1;
            }
            score += 500;
        }
    } else if requested.language == "es" {
        let requested_latin_american = is_latin_american_spanish_region(&requested.region);
        let candidate_latin_american = is_latin_american_spanish_region(&candidate.region);
        if requested_latin_american == candidate_latin_american
            && !requested.region.is_empty()
            && !candidate.region.is_empty()
        {
            score += 75;
        }
    }
    score
}

/// Picks the best available language for the requested tag.
#[must_use]
pub fn resolve_best_language(available_languages: &[String], requested_language: &str) -> String {
    let requested = parse_language_tag(requested_language);
    let mut best = String::new();
    let mut best_normalized = String::new();
    let mut best_score = -1;

    for candidate_code in available_languages {
        let candidate = parse_language_tag(candidate_code);
        if requested.normalized == candidate.normalized {
            return candidate_code.clone();
        }

        let score = match_score(&requested, &candidate);
        if score < 0 {
            continue;
        }
        if score > best_score
            || (score == best_score
                && (best.is_empty() || candidate.normalized < best_normalized))
        {
            best.clone_from(candidate_code);
            best_normalized.clone_from(&candidate.normalized);
            best_score = score;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::{chinese_variant, parse_language_tag, resolve_best_language, ChineseVariant};

    #[test]
    fn tags_normalize_underscores_and_case() {
        let parts = parse_language_tag("zh_Hant_TW");
        assert_eq!(parts.normalized, "zh-hant-tw");
        assert_eq!(parts.language, "zh");
        assert_eq!(parts.script, "hant");
        assert_eq!(parts.region, "tw");
        assert_eq!(chinese_variant(&parts), ChineseVariant::Traditional);
    }

    #[test]
    fn exact_tag_wins() {
        let available = vec!["en-US".to_owned(), "zh-CN".to_owned()];
        assert_eq!(resolve_best_language(&available, "zh-CN"), "zh-CN");
        assert_eq!(resolve_best_language(&available, "zh-TW"), "");
        assert_eq!(resolve_best_language(&available, "fr-FR"), "");
    }

    #[test]
    fn chinese_scripts_do_not_cross_variants() {
        let available = vec!["zh-CN".to_owned()];
        assert_eq!(resolve_best_language(&available, "zh-Hant"), "");
    }
}
