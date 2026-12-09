//! Shared text matching for live plain-text search and stored segments.
//!
//! FTS5 finds candidate rows, but contentless tables cannot produce snippets
//! or highlighted names. Both paths therefore score and highlight with this
//! matcher, so live and stored results render identically.

use unicode_normalization::UnicodeNormalization;

use super::query::{Query, Term, TermField};
use super::{HIGHLIGHT_CLOSE, HIGHLIGHT_OPEN, MatchSource, collapse_whitespace};

const SNIPPET_RADIUS: usize = 240;

pub struct Analysis {
    pub matched: MatchSource,
    pub name_ranges: Vec<(usize, usize)>,
    pub content_ranges: Vec<(usize, usize)>,
    pub score: f64,
}

impl Analysis {
    pub fn content_match(&self) -> bool {
        !self.content_ranges.is_empty()
    }
}

/// Tokenized text stored in one normalized string plus compact spans. Keeping
/// the folded bytes together avoids a heap allocation per token, which matters
/// when a query reads many megabytes of source or log text.
#[derive(Default)]
struct Tokens {
    folded: String,
    spans: Vec<TokenSpan>,
}

#[derive(Clone, Copy)]
struct TokenSpan {
    folded_start: u32,
    folded_end: u32,
    start: u32,
    end: u32,
}

impl Tokens {
    fn len(&self) -> usize {
        self.spans.len()
    }

    fn folded(&self, index: usize) -> &str {
        let span = self.spans[index];
        &self.folded[span.folded_start as usize..span.folded_end as usize]
    }

    fn start(&self, index: usize) -> usize {
        self.spans[index].start as usize
    }

    fn end(&self, index: usize) -> usize {
        self.spans[index].end as usize
    }
}

struct QuerySequence {
    tokens: Vec<String>,
    prefix_last: bool,
}

/// Match `query` against `text` and `name`. Returns `None` when the file does
/// not satisfy every term, mirroring the FTS expression.
pub fn analyze(text: &str, name: &str, query: &Query) -> Option<Analysis> {
    let content_tokens = if text.is_empty() {
        Tokens::default()
    } else {
        tokenize(text)
    };
    let name_tokens = tokenize(name);

    let mut any_name = false;
    let mut name_ranges = Vec::new();
    let mut content_ranges = Vec::new();
    let mut content_terms = 0usize;
    let mut content_matches = 0usize;

    for term in &query.terms {
        let Some(sequence) = query_sequence(term) else {
            continue;
        };
        let name_hits = if term.field == TermField::Name || term.field == TermField::Any {
            occurrences(&name_tokens, &sequence)
        } else {
            Vec::new()
        };
        let content_hits = if term.field == TermField::Any {
            occurrences(&content_tokens, &sequence)
        } else {
            Vec::new()
        };

        if term.negated {
            if !name_hits.is_empty() || !content_hits.is_empty() {
                return None;
            }
            continue;
        }

        if term.field == TermField::Name {
            if name_hits.is_empty() {
                return None;
            }
        } else if name_hits.is_empty() && content_hits.is_empty() {
            return None;
        }

        if !name_hits.is_empty() {
            any_name = true;
            name_ranges.extend(name_hits);
        }
        if !content_hits.is_empty() {
            content_terms += 1;
            content_matches += content_hits.len();
            content_ranges.extend(content_hits);
        }
    }

    let matched = if any_name {
        MatchSource::Name
    } else {
        MatchSource::Content
    };
    let score = if any_name {
        -1000.0
    } else {
        -(1.0 + content_terms as f64 + (content_matches as f64).ln())
    };

    Some(Analysis {
        matched,
        name_ranges,
        content_ranges,
        score,
    })
}

/// Highlight the supplied byte ranges in a filename.
pub fn highlight_name(name: &str, ranges: &[(usize, usize)]) -> String {
    highlight_ranges(name, 0, name.len(), ranges)
}

/// Build a whitespace-collapsed window around the first content match.
pub fn snippet(text: &str, ranges: &[(usize, usize)]) -> Option<String> {
    let first = ranges.iter().map(|(start, _)| *start).min()?;
    let mut start = first.saturating_sub(SNIPPET_RADIUS);
    while start > 0 && !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = first.saturating_add(SNIPPET_RADIUS).min(text.len());
    while end < text.len() && !text.is_char_boundary(end) {
        end += 1;
    }
    let mut snippet = highlight_ranges(text, start, end, ranges);
    if start > 0 {
        snippet.insert(0, '…');
    }
    if end < text.len() {
        snippet.push('…');
    }
    let snippet = collapse_whitespace(&snippet);
    (!snippet.is_empty()).then_some(snippet)
}

fn query_sequence(term: &Term) -> Option<QuerySequence> {
    let tokens = tokenize(&term.text);
    if tokens.len() == 0 {
        return None;
    }
    let tokens = (0..tokens.len())
        .map(|index| tokens.folded(index).to_string())
        .collect::<Vec<_>>();
    Some(QuerySequence {
        tokens,
        prefix_last: term.prefix,
    })
}

fn occurrences(tokens: &Tokens, sequence: &QuerySequence) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if sequence.tokens.is_empty() || tokens.len() < sequence.tokens.len() {
        return out;
    }
    for start in 0..=tokens.len() - sequence.tokens.len() {
        let mut matched = true;
        for (offset, expected) in sequence.tokens.iter().enumerate() {
            let actual = tokens.folded(start + offset);
            let is_last = offset + 1 == sequence.tokens.len();
            let ok = if is_last && sequence.prefix_last {
                actual.starts_with(expected)
            } else {
                actual == expected
            };
            if !ok {
                matched = false;
                break;
            }
        }
        if matched {
            out.push((
                tokens.start(start),
                tokens.end(start + sequence.tokens.len() - 1),
            ));
        }
    }
    out
}

fn tokenize(text: &str) -> Tokens {
    let mut tokens = Tokens::default();
    let mut folded_start = 0u32;
    let mut start = 0u32;
    let mut end = 0u32;
    let mut in_token = false;

    for (offset, ch) in text.char_indices() {
        if is_combining_mark(ch) {
            continue;
        }
        let char_end = (offset + ch.len_utf8()) as u32;
        let mut got_alnum = false;
        for normalized in ch.to_lowercase().nfd() {
            if is_combining_mark(normalized) {
                continue;
            }
            if normalized.is_alphanumeric() {
                if !in_token {
                    folded_start = tokens.folded.len() as u32;
                    start = offset as u32;
                    in_token = true;
                }
                tokens.folded.push(normalized);
                end = char_end;
                got_alnum = true;
            }
        }
        if !got_alnum && in_token {
            close_token(&mut tokens, folded_start, start, end);
            in_token = false;
        }
    }
    if in_token {
        close_token(&mut tokens, folded_start, start, end);
    }
    tokens
}

fn close_token(tokens: &mut Tokens, folded_start: u32, start: u32, end: u32) {
    let folded_end = tokens.folded.len() as u32;
    tokens.folded.push('\0');
    tokens.spans.push(TokenSpan {
        folded_start,
        folded_end,
        start,
        end,
    });
}

fn is_combining_mark(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
    )
}

fn highlight_ranges(text: &str, start: usize, end: usize, ranges: &[(usize, usize)]) -> String {
    let mut clipped = ranges
        .iter()
        .copied()
        .filter(|(range_start, range_end)| *range_end > start && *range_start < end)
        .map(|(range_start, range_end)| (range_start.max(start), range_end.min(end)))
        .collect::<Vec<_>>();
    clipped.sort_unstable();
    clipped.dedup();

    let mut out = String::new();
    let mut cursor = start;
    for (range_start, range_end) in clipped {
        if range_start < cursor {
            continue;
        }
        out.push_str(&text[cursor..range_start]);
        out.push(HIGHLIGHT_OPEN);
        out.push_str(&text[range_start..range_end]);
        out.push(HIGHLIGHT_CLOSE);
        cursor = range_end;
    }
    out.push_str(&text[cursor..end]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::query;

    fn analyze_query(text: &str, name: &str, input: &str) -> Option<Analysis> {
        analyze(text, name, &query::parse(input).unwrap())
    }

    #[test]
    fn name_and_content_matches_are_reported() {
        let found = analyze_query("the invoice total", "notes.txt", "invoice").unwrap();
        assert_eq!(found.matched, MatchSource::Content);
        assert!(found.content_match());

        let found = analyze_query("nothing here", "invoice.txt", "invoice").unwrap();
        assert_eq!(found.matched, MatchSource::Name);
        assert!(!found.content_match());
        assert!(highlight_name("invoice.txt", &found.name_ranges).contains(HIGHLIGHT_OPEN));
    }

    #[test]
    fn negated_terms_reject_the_file() {
        assert!(analyze_query("invoice draft", "notes.txt", "invoice -draft").is_none());
        assert!(analyze_query("invoice final", "notes.txt", "invoice -draft").is_some());
    }

    #[test]
    fn phrases_prefixes_and_diacritics_match_live_rules() {
        assert!(analyze_query("quarterly total", "a.txt", "\"quarterly total\"").is_some());
        assert!(analyze_query("quarterly total", "a.txt", "\"total quarterly\"").is_none());
        assert!(analyze_query("Scream for Lulu", "a.txt", "Scream for L").is_none());
        let query = query::parse_prefix_last("Scream for L").unwrap();
        assert!(analyze("Scream for Lulu", "a.txt", &query).is_some());
        assert!(analyze_query("Café résumé", "a.txt", "cafe resume").is_some());
    }

    #[test]
    fn snippet_highlights_the_first_match() {
        let text = "a long introduction that should be trimmed away before the needle appears here";
        let found = analyze_query(text, "a.txt", "needle").unwrap();
        let snippet = snippet(text, &found.content_ranges).unwrap();
        assert!(
            crate::search::render_highlight(&snippet).contains("[needle]"),
            "{snippet}"
        );
    }
}
