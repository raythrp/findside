//! Search query parsing.
//!
//! The grammar is deliberately small:
//!
//! - bare words are required, in any order (`invoice total`)
//! - `"quoted text"` is a phrase
//! - `word*` is a prefix match when the word is alphanumeric
//! - `-word` excludes a term
//! - `name:word` requires the term to appear in the filename
//! - `type:pdf`, `type:pdf,image`, `after:2025-01-01`, `before:2025-12-31`,
//!   and `folder:Projects` narrow the file set
//!
//! Everything else is treated as text. Terms are quoted before they reach
//! FTS5, so user input cannot inject FTS operators.

use anyhow::{Result, bail};

use crate::extract::Kind;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// FTS5 match expression built from the free-text terms.
    pub match_expr: Option<String>,
    /// Structured terms used by live plain-text search. FTS uses `match_expr`;
    /// both are built from the same parsed input.
    pub terms: Vec<Term>,
    /// FTS expression matching any positive term in the name column only.
    /// Used to detect filename matches without the `highlight()` helper, which
    /// contentless FTS tables cannot provide.
    pub name_match_expr: Option<String>,
    pub kinds: Vec<Kind>,
    pub after: Option<String>,
    pub before: Option<String>,
    pub folders: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TermField {
    /// Match the term against the filename or the content.
    Any,
    /// Match the term against the filename only.
    Name,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Term {
    /// Term text without a trailing `*`.
    pub text: String,
    pub field: TermField,
    pub phrase: bool,
    pub prefix: bool,
    pub negated: bool,
}

struct Token {
    negated: bool,
    phrase: bool,
    text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrefixMode {
    None,
    LastTerm,
}

pub fn parse(input: &str) -> Result<Query> {
    parse_with(input, PrefixMode::None)
}

/// Parse like [`parse`], but treat the final search term as a prefix.
///
/// The search window uses this while the user is still typing, so
/// `Scream for L` already finds `Scream for Lulu`.
pub fn parse_prefix_last(input: &str) -> Result<Query> {
    parse_with(input, PrefixMode::LastTerm)
}

fn parse_with(input: &str, prefix_mode: PrefixMode) -> Result<Query> {
    let mut query = Query::default();
    let mut positive = Vec::new();
    let mut negative = Vec::new();
    let mut tokens = tokenize(input)?;
    if prefix_mode == PrefixMode::LastTerm {
        prefix_last_term(&mut tokens);
    }

    for token in tokens {
        let text = token.text.trim();
        if text.is_empty() {
            continue;
        }

        if !token.phrase
            && let Some((key, value)) = text.split_once(':')
        {
            match key.to_ascii_lowercase().as_str() {
                "type" | "kind" | "ext" => {
                    if token.negated {
                        bail!("filters cannot be negated: {text}");
                    }
                    add_kinds(&mut query.kinds, value)?;
                    continue;
                }
                "after" | "before" => {
                    if token.negated {
                        bail!("filters cannot be negated: {text}");
                    }
                    if !is_date(value) {
                        bail!("{key}: expected YYYY-MM-DD, got {value:?}");
                    }
                    if key.eq_ignore_ascii_case("after") {
                        query.after = Some(value.to_string());
                    } else {
                        query.before = Some(value.to_string());
                    }
                    continue;
                }
                "folder" => {
                    if token.negated {
                        bail!("filters cannot be negated: {text}");
                    }
                    if value.trim().is_empty() {
                        bail!("folder: needs a path fragment");
                    }
                    query.folders.push(value.to_string());
                    continue;
                }
                "name" | "filename" => {
                    if token.negated {
                        bail!("filters cannot be negated: {text}");
                    }
                    let Some(term) = fts_term(value, false) else {
                        bail!("name: needs a search term");
                    };
                    positive.push(format!("name : ({term})"));
                    if let Some(term) = structured_term(value, false, false, TermField::Name) {
                        query.terms.push(term);
                    }
                    continue;
                }
                _ => {}
            }
        }

        if let Some(term) = fts_term(text, token.phrase) {
            if let Some(structured) =
                structured_term(text, token.phrase, token.negated, TermField::Any)
            {
                query.terms.push(structured);
            }
            if token.negated {
                negative.push(term);
            } else {
                positive.push(term);
            }
        }
    }

    if positive.is_empty() {
        bail!(
            "add at least one search term (filters alone are not enough; \
             try `findside search \"type:pdf\" report`)"
        );
    }

    // FTS5 spells exclusion as `expr NOT expr`; parentheses keep every
    // positive term on the left when there is more than one.
    let mut expression = format!("({})", positive.join(" AND "));
    for term in negative {
        expression.push_str(" NOT ");
        expression.push_str(&term);
    }
    query.match_expr = Some(expression);
    query.name_match_expr = name_match_expr(&query.terms);
    Ok(query)
}

fn tokenize(input: &str) -> Result<Vec<Token>> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;

    while index < chars.len() {
        while index < chars.len() && chars[index].is_whitespace() {
            index += 1;
        }
        if index == chars.len() {
            break;
        }

        let mut negated = false;
        if chars[index] == '-' && index + 1 < chars.len() && !chars[index + 1].is_whitespace() {
            negated = true;
            index += 1;
        }

        if index < chars.len() && chars[index] == '"' {
            index += 1;
            let mut text = String::new();
            let mut closed = false;
            while index < chars.len() {
                if chars[index] == '"' {
                    index += 1;
                    closed = true;
                    break;
                }
                text.push(chars[index]);
                index += 1;
            }
            if !closed {
                bail!("unterminated quote in query");
            }
            tokens.push(Token {
                negated,
                phrase: true,
                text,
            });
        } else {
            // Bare tokens may contain a quoted span so filter values with
            // spaces stay attached to their key: folder:"Project Files".
            let mut text = String::new();
            while index < chars.len() && !chars[index].is_whitespace() {
                if chars[index] == '"' {
                    index += 1;
                    let mut closed = false;
                    while index < chars.len() {
                        if chars[index] == '"' {
                            index += 1;
                            closed = true;
                            break;
                        }
                        text.push(chars[index]);
                        index += 1;
                    }
                    if !closed {
                        bail!("unterminated quote in query");
                    }
                } else {
                    text.push(chars[index]);
                    index += 1;
                }
            }
            tokens.push(Token {
                negated,
                phrase: false,
                text,
            });
        }
    }

    Ok(tokens)
}

/// Add an implicit `*` to the last content term, ignoring trailing filters.
///
/// Prefixes must be purely alphanumeric to use FTS5's `term*` syntax. A
/// phrase, a punctuation-heavy URL, or an already explicit prefix is left
/// untouched rather than producing a surprising match.
fn prefix_last_term(tokens: &mut [Token]) {
    let Some(token) = tokens
        .iter_mut()
        .rev()
        .find(|token| !is_filter(&token.text))
    else {
        return;
    };
    if token.phrase {
        return;
    }

    let text = token.text.trim();
    if text.is_empty() || text.ends_with('*') {
        return;
    }

    let (key, value) = match text.split_once(':') {
        Some((key, value))
            if key.eq_ignore_ascii_case("name") || key.eq_ignore_ascii_case("filename") =>
        {
            (Some(key), value)
        }
        _ => (None, text),
    };
    let value = value.trim();
    if value.is_empty() || !value.chars().all(char::is_alphanumeric) {
        return;
    }

    token.text = match key {
        Some(key) => format!("{key}:{value}*"),
        None => format!("{value}*"),
    };
}

fn is_filter(text: &str) -> bool {
    let Some((key, _)) = text.split_once(':') else {
        return false;
    };
    matches!(
        key.to_ascii_lowercase().as_str(),
        "type" | "kind" | "ext" | "after" | "before" | "folder"
    )
}

fn add_kinds(kinds: &mut Vec<Kind>, value: &str) -> Result<()> {
    for value in value.split(',').map(str::trim).filter(|v| !v.is_empty()) {
        let mapped = match value.to_ascii_lowercase().as_str() {
            "text" | "txt" => &[Kind::Text][..],
            "pdf" => &[Kind::Pdf][..],
            "word" | "doc" | "docx" => &[Kind::WordProcessing][..],
            "sheet" | "spreadsheet" | "xls" | "xlsx" | "excel" => &[Kind::Spreadsheet][..],
            "slides" | "presentation" | "ppt" | "pptx" => &[Kind::Presentation][..],
            "office" => &[Kind::WordProcessing, Kind::Spreadsheet, Kind::Presentation][..],
            "image" | "images" | "img" | "photo" => &[Kind::Image][..],
            "audio" | "sound" => &[Kind::Audio][..],
            "video" | "movie" => &[Kind::Video][..],
            "media" => &[Kind::Audio, Kind::Video][..],
            _ => bail!(
                "unknown type: {value:?} (use text, pdf, word, sheet, slides, \
                 image, audio, video, office, or media)"
            ),
        };

        for kind in mapped {
            if !kinds.contains(kind) {
                kinds.push(*kind);
            }
        }
    }
    Ok(())
}

fn is_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    if !(digits(0..4) && digits(5..7) && digits(8..10)) {
        return false;
    }
    let month = value[5..7].parse::<u32>().unwrap_or(0);
    let day = value[8..10].parse::<u32>().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

fn name_match_expr(terms: &[Term]) -> Option<String> {
    let parts = terms
        .iter()
        .filter(|term| !term.negated)
        .filter_map(|term| {
            let mut text = term.text.clone();
            if term.prefix {
                text.push('*');
            }
            fts_term(&text, term.phrase).map(|term| format!("name : ({term})"))
        })
        .collect::<Vec<_>>();
    (!parts.is_empty()).then(|| parts.join(" OR "))
}

/// Build the structured form used by live search. Mirrors [`fts_term`]:
/// punctuation-only terms are ignored, and only an all-alphanumeric trailing
/// `*` becomes a prefix.
fn structured_term(text: &str, phrase: bool, negated: bool, field: TermField) -> Option<Term> {
    let text = text.trim();
    if !text.chars().any(char::is_alphanumeric) {
        return None;
    }

    if !phrase
        && let Some(prefix) = text.strip_suffix('*')
        && !prefix.is_empty()
        && prefix.chars().all(|c| c.is_alphanumeric())
    {
        return Some(Term {
            text: prefix.to_string(),
            field,
            phrase: false,
            prefix: true,
            negated,
        });
    }

    Some(Term {
        text: text.to_string(),
        field,
        phrase,
        prefix: false,
        negated,
    })
}

/// Convert one term to safe FTS5 syntax. `None` means the token has no
/// alphanumeric characters and cannot match anything useful.
fn fts_term(text: &str, phrase: bool) -> Option<String> {
    if !text.chars().any(char::is_alphanumeric) {
        return None;
    }

    if !phrase
        && let Some(prefix) = text.strip_suffix('*')
        && !prefix.is_empty()
        && prefix.chars().all(|c| c.is_alphanumeric())
    {
        return Some(format!("{prefix}*"));
    }

    Some(format!("\"{}\"", text.replace('"', "\"\"")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_words_are_required_and_quoted() {
        let query = parse("Quarterly Report").unwrap();
        assert_eq!(
            query.match_expr.as_deref(),
            Some("(\"Quarterly\" AND \"Report\")")
        );
        assert!(query.kinds.is_empty());
    }

    #[test]
    fn phrases_keep_their_words_together() {
        let query = parse(r#""quarterly report" draft"#).unwrap();
        assert_eq!(
            query.match_expr.as_deref(),
            Some("(\"quarterly report\" AND \"draft\")")
        );
    }

    #[test]
    fn supports_prefix_and_exclusion() {
        let query = parse("invoic* -draft").unwrap();
        assert_eq!(query.match_expr.as_deref(), Some("(invoic*) NOT \"draft\""));
    }

    #[test]
    fn prefix_last_matches_a_partial_final_word() {
        let query = parse_prefix_last("Scream for L").unwrap();
        assert_eq!(
            query.match_expr.as_deref(),
            Some("(\"Scream\" AND \"for\" AND L*)")
        );

        let query = parse_prefix_last(r#"name:invoic type:pdf"#).unwrap();
        assert_eq!(query.match_expr.as_deref(), Some("(name : (invoic*))"));
        assert_eq!(query.kinds, vec![Kind::Pdf]);
    }

    #[test]
    fn prefix_last_ignores_phrases_and_punctuation() {
        let query = parse_prefix_last(r#""quarterly report" draft"#).unwrap();
        assert_eq!(
            query.match_expr.as_deref(),
            Some("(\"quarterly report\" AND draft*)")
        );

        let query = parse_prefix_last(r#"Scream for "Lulu""#).unwrap();
        assert_eq!(
            query.match_expr.as_deref(),
            Some("(\"Scream\" AND \"for\" AND \"Lulu\")")
        );

        let query = parse_prefix_last("https://example.com").unwrap();
        assert_eq!(
            query.match_expr.as_deref(),
            Some("(\"https://example.com\")")
        );
    }

    #[test]
    fn parses_type_date_and_folder_filters() {
        let query =
            parse("type:pdf,image after:2025-01-01 before:2025-12-31 folder:Projects invoice")
                .unwrap();
        assert_eq!(
            query.kinds,
            vec![Kind::Pdf, Kind::Image],
            "type filters are a union"
        );
        assert_eq!(query.after.as_deref(), Some("2025-01-01"));
        assert_eq!(query.before.as_deref(), Some("2025-12-31"));
        assert_eq!(query.folders, vec!["Projects"]);
        assert_eq!(query.match_expr.as_deref(), Some("(\"invoice\")"));
    }

    #[test]
    fn expands_group_filters() {
        let query = parse("type:office report").unwrap();
        assert_eq!(
            query.kinds,
            vec![Kind::WordProcessing, Kind::Spreadsheet, Kind::Presentation]
        );
    }

    #[test]
    fn name_scope_restricts_a_term_to_the_filename() {
        let query = parse("name:invoice report").unwrap();
        assert_eq!(
            query.match_expr.as_deref(),
            Some("(name : (\"invoice\") AND \"report\")")
        );

        let query = parse("filename:invoic*").unwrap();
        assert_eq!(query.match_expr.as_deref(), Some("(name : (invoic*))"));
    }

    #[test]
    fn quoted_filter_values_may_contain_spaces() {
        let query = parse(r#"folder:"Project Files" name:"quarterly report""#).unwrap();
        assert_eq!(query.folders, vec!["Project Files"]);
        assert_eq!(
            query.match_expr.as_deref(),
            Some(r#"(name : ("quarterly report"))"#)
        );

        let query = parse(r#"report folder:"Project Files""#).unwrap();
        assert_eq!(query.folders, vec!["Project Files"]);
        assert_eq!(query.match_expr.as_deref(), Some(r#"("report")"#));
    }

    #[test]
    fn name_scope_needs_a_term() {
        assert!(parse("name:").is_err());
    }

    #[test]
    fn rejects_unknown_filter_values() {
        assert!(parse("type:hologram report").is_err());
        assert!(parse("after:yesterday report").is_err());
        assert!(parse("folder: report").is_err());
    }

    #[test]
    fn rejects_filters_without_a_term() {
        let err = parse("type:pdf after:2025-01-01").unwrap_err().to_string();
        assert!(err.contains("at least one search term"));
    }

    #[test]
    fn rejects_unterminated_quotes() {
        assert!(parse(r#""half a phrase"#).is_err());
    }

    #[test]
    fn punctuation_only_terms_are_ignored() {
        let query = parse("+++ report").unwrap();
        assert_eq!(query.match_expr.as_deref(), Some("(\"report\")"));
    }

    #[test]
    fn unknown_colons_are_search_text() {
        let query = parse("http://example.com report").unwrap();
        assert_eq!(
            query.match_expr.as_deref(),
            Some("(\"http://example.com\" AND \"report\")")
        );
    }
}
