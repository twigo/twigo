//! The text filter (ARCHITECTURE 3.4): a substring of a shown cell, in any
//! case of ASCII letters; `!` before it keeps the rows without one; `/…/`
//! is a regex, also case-insensitive, and `!/…/` its negation. Until the
//! closing slash the text is a substring, so typing a regex never makes
//! the list an error.

use regex::{Regex, RegexBuilder};
use regex_automata::Input;
use regex_automata::dfa::{Automaton, StartKind, dense};
use regex_automata::nfa::thompson;
use regex_automata::util::syntax;
use twigo_ipc::{ErrorCode, IpcError};

use crate::table::Cell;

/// The most bytes a filter's regex compiles to, as regex 1.13.2 asks of a
/// pattern that comes from outside (its crate docs, "Untrusted patterns"),
/// since a search's time grows with it.
const SIZE: usize = 256 << 10;

/// The most bytes a regex with a Unicode word boundary compiles to: it
/// leaves the lazy DFA at the first non-ASCII byte (regex-automata 0.4.19,
/// `hybrid/dfa.rs`), and the engine that searches then pays the compiled
/// size at each byte.
const WORD: usize = 16 << 10;

/// The most bytes of the lazy DFA's cache that one search holds.
const DFA: usize = 512 << 10;

/// The most bytes of the NFA a [`DfaFilter`]'s DFA is built from. With
/// [`DETERMINIZE`] and [`DENSE`] it bounds the time of a build (ARCHITECTURE
/// 6.6).
const NFA: usize = 128 << 10;

/// The most bytes the determinizer holds besides the DFA as it builds one.
const DETERMINIZE: usize = 256 << 10;

/// The most bytes of a [`DfaFilter`]'s DFA.
const DENSE: usize = 1 << 20;

/// What a refusal past one of the three bounds suggests.
const NARROWER: &str = "; a narrower pattern, or ASCII's classes such as (?-u:\\w), builds smaller";

#[derive(Debug, Clone, PartialEq)]
pub struct TextFilter {
    matcher: Matcher,
    negated: bool,
}

#[derive(Debug, Clone)]
enum Matcher {
    /// In ASCII lower case.
    Substring(String),
    Regex(Regex),
}

impl PartialEq for Matcher {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Matcher::Substring(a), Matcher::Substring(b)) => a == b,
            (Matcher::Regex(a), Matcher::Regex(b)) => a.as_str() == b.as_str(),
            _ => false,
        }
    }
}

impl TextFilter {
    /// None for text that keeps every row: empty, or a bare `!`.
    pub fn parse(text: &str) -> Result<Option<Self>, IpcError> {
        let (negated, read) = read(text);
        let matcher = match read {
            Read::Regex(pattern) => {
                let word = word_unicode(pattern);
                let size = if word { WORD } else { SIZE };
                Matcher::Regex(
                    RegexBuilder::new(pattern)
                        .case_insensitive(true)
                        .size_limit(size)
                        .dfa_size_limit(DFA)
                        .build()
                        .map_err(|error| {
                            let said = match error {
                                regex::Error::CompiledTooBig(_) if word => format!(
                                    "compiles past {} KiB with a Unicode \\b; (?-u:\\b) is ASCII's",
                                    size >> 10
                                ),
                                regex::Error::CompiledTooBig(_) => {
                                    format!("compiles past {} KiB", size >> 10)
                                }
                                error => format!("is no regex: {error}"),
                            };
                            IpcError::new(
                                ErrorCode::FilterInvalidRegex,
                                format!("the filter /{pattern}/ {said}"),
                            )
                        })?,
                )
            }
            Read::Substring(substring) => Matcher::Substring(substring.to_ascii_lowercase()),
            Read::Every => return Ok(None),
        };
        Ok(Some(Self { matcher, negated }))
    }

    /// Whether `text` is a regex, `/…/` or `!/…/`, read without compiling
    /// it.
    pub fn is_regex(text: &str) -> bool {
        matches!(read(text).1, Read::Regex(_))
    }

    /// Whether a row whose shown cells read as `texts` passes.
    pub fn keeps(&self, texts: impl IntoIterator<Item = impl AsRef<str>>) -> bool {
        let hit = texts.into_iter().any(|text| match &self.matcher {
            Matcher::Substring(needle) => contains(text.as_ref(), needle),
            Matcher::Regex(regex) => regex.is_match(text.as_ref()),
        });
        hit != self.negated
    }
}

/// The text filter's dialect, with its regex a dense DFA built whole before
/// it searches, for a text from outside Twigo, such as an agent's: its search
/// costs the same at each byte whatever the pattern, and what a pattern costs
/// is its build, which [`NFA`], [`DETERMINIZE`] and [`DENSE`] bound.
pub struct DfaFilter {
    matcher: Dense,
    negated: bool,
}

enum Dense {
    /// In ASCII lower case.
    Substring(String),
    Dfa(Box<dense::DFA<Vec<u32>>>),
}

impl DfaFilter {
    /// None for text that keeps every line: empty, or a bare `!`.
    pub fn build(text: &str) -> Result<Option<Self>, IpcError> {
        let (negated, read) = read(text);
        let matcher = match read {
            Read::Regex(pattern) => Dense::Dfa(Box::new(dfa(pattern)?)),
            Read::Substring(substring) => Dense::Substring(substring.to_ascii_lowercase()),
            Read::Every => return Ok(None),
        };
        Ok(Some(Self { matcher, negated }))
    }

    /// Whether a line that reads as `text` passes.
    pub fn keeps(&self, text: &str) -> bool {
        let hit = match &self.matcher {
            Dense::Substring(needle) => contains(text, needle),
            Dense::Dfa(dfa) => dfa
                .try_search_fwd(&Input::new(text).earliest(true))
                .expect("a DFA with no quit byte searches any text unanchored")
                .is_some(),
        };
        hit != self.negated
    }
}

/// `pattern`'s DFA, case-insensitive and unanchored; refused where it does
/// not parse, holds a Unicode word boundary, which no DFA has, or builds past
/// a bound.
fn dfa(pattern: &str) -> Result<dense::DFA<Vec<u32>>, IpcError> {
    let refused = |said: String| {
        IpcError::new(
            ErrorCode::FilterInvalidRegex,
            format!("the filter /{pattern}/ {said}"),
        )
    };
    let hir = syntax::parse_with(pattern, &syntax::Config::new().case_insensitive(true))
        .map_err(|error| refused(format!("is no regex: {error}")))?;
    if hir.properties().look_set().contains_word_unicode() {
        return Err(refused(
            "holds a Unicode \\b, which a DFA cannot search; (?-u:\\b) is ASCII's".to_owned(),
        ));
    }
    let nfa = thompson::Compiler::new()
        .configure(
            thompson::Config::new()
                .nfa_size_limit(Some(NFA))
                .which_captures(thompson::WhichCaptures::None),
        )
        .build_from_hir(&hir)
        .map_err(|error| match error.size_limit() {
            Some(_) => refused(format!("builds an NFA past {} KiB{NARROWER}", NFA >> 10)),
            None => refused(format!("is no regex: {error}")),
        })?;
    dense::Builder::new()
        .configure(
            dense::Config::new()
                .start_kind(StartKind::Unanchored)
                .determinize_size_limit(Some(DETERMINIZE))
                .dfa_size_limit(Some(DENSE)),
        )
        .build_from_nfa(&nfa)
        .map_err(|error| refused(format!("builds past a bound: {error}{NARROWER}")))
}

/// What a filter's text says before anything compiles.
enum Read<'a> {
    /// Empty, or a bare `!`: every row passes.
    Every,
    Substring(&'a str),
    Regex(&'a str),
}

/// Whether `!` negates `text`, and what the rest says. Only ASCII
/// whitespace around it is trimmed, space, tab, line feed, form feed and
/// carriage return, as the webview's `parseText` trims it.
fn read(text: &str) -> (bool, Read<'_>) {
    let text = text.trim_ascii();
    let (negated, rest) = match text.strip_prefix('!') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let read = match rest
        .strip_prefix('/')
        .and_then(|inner| inner.strip_suffix('/'))
    {
        Some(pattern) => Read::Regex(pattern),
        None if rest.is_empty() => Read::Every,
        None => Read::Substring(rest),
    };
    (negated, read)
}

/// Whether `pattern` holds a Unicode word boundary; one that does not
/// parse is left to `RegexBuilder` to refuse.
fn word_unicode(pattern: &str) -> bool {
    regex_syntax::ParserBuilder::new()
        .case_insensitive(true)
        .build()
        .parse(pattern)
        .is_ok_and(|hir| hir.properties().look_set().contains_word_unicode())
}

/// `haystack` holds `needle`, which is in ASCII lower case, in any case of
/// ASCII letters.
fn contains(haystack: &str, needle: &str) -> bool {
    let (haystack, needle) = (haystack.as_bytes(), needle.as_bytes());
    needle.is_empty()
        || haystack
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
}

/// A cell as the filter, the values, the counts and the groups read it:
/// empty when it is null or an Age, which the webview renders.
pub fn text(cell: &Cell) -> std::borrow::Cow<'_, str> {
    match cell {
        Cell::Null | Cell::Age => "".into(),
        Cell::Bool(value) => value.to_string().into(),
        Cell::Int(value) => value.to_string().into(),
        Cell::Number(value) => value.to_string().into(),
        Cell::Text(text) => (&**text).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keeps(filter: &str, cells: &[&str]) -> bool {
        TextFilter::parse(filter)
            .unwrap()
            .is_none_or(|filter| filter.keeps(cells))
    }

    #[test]
    fn a_substring_in_any_case_of_any_shown_cell() {
        assert!(keeps("WEB", &["db-1", "web-7"]));
        assert!(keeps("  web ", &["Web-7"]), "trimmed");
        assert!(!keeps("api", &["db-1", "web-7"]));
        assert!(!keeps("web.7", &["web-7"]), "no regex without slashes");
    }

    #[test]
    fn a_bang_negates() {
        assert!(keeps("!api", &["web-7"]));
        assert!(!keeps("!web", &["web-7"]));
        assert!(keeps("!", &["web-7"]), "a bare bang keeps every row");
        assert!(keeps("", &[]));
    }

    #[test]
    fn slashes_make_a_regex_in_any_case() {
        assert!(keeps("/^WEB-\\d$/", &["web-7"]));
        assert!(!keeps("/^web-\\d$/", &["web-17"]));
        assert!(keeps("!/^web/", &["db-1"]));
        assert!(!keeps("!/^web/", &["web-1"]));
        assert!(
            keeps("/web-[", &["/web-[0"]),
            "a substring until it is closed"
        );
    }

    #[test]
    fn a_closed_regex_that_does_not_parse_is_invalid_input() {
        let error = TextFilter::parse("/web-[/").unwrap_err();
        assert_eq!(error.code, ErrorCode::FilterInvalidRegex);
    }

    #[test]
    fn a_regex_that_compiles_past_its_size_is_invalid_input() {
        let error = TextFilter::parse(r"/(?:\w*\W*){1,100}#/").unwrap_err();
        assert_eq!(error.code, ErrorCode::FilterInvalidRegex);
        assert!(keeps(r"/^\w+-\w+-\w+$/", &["web-1-abc"]));
    }

    #[test]
    fn a_regex_with_a_unicode_word_boundary_compiles_within_less() {
        let error = TextFilter::parse(r"/(?:\b[a-z0-9]*[^a-z0-9]*){1,10}#/").unwrap_err();
        assert_eq!(error.code, ErrorCode::FilterInvalidRegex);
        assert!(TextFilter::parse(r"/(?:(?-u:\b)[a-z0-9]*[^a-z0-9]*){1,10}#/").is_ok());
        assert!(keeps(r"/\bпомилка\b/", &["сталася помилка: ой"]));
        assert!(!keeps(r"/\bпомилка\b/", &["непомилка"]));
    }

    #[derive(serde::Deserialize)]
    struct Cases {
        rows: Vec<CaseRow>,
        cases: Vec<Case>,
    }

    #[derive(serde::Deserialize)]
    struct CaseRow {
        name: String,
        texts: Vec<String>,
    }

    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        text: String,
        #[serde(default)]
        keeps: Vec<String>,
        refused: Option<ErrorCode>,
    }

    #[test]
    fn the_dialect_is_the_one_the_shared_cases_say() {
        let cases: Cases = serde_json::from_str(include_str!(
            "../../../../packages/protocol/src/text-cases.json"
        ))
        .unwrap();
        let wrong: Vec<&str> = cases
            .cases
            .iter()
            .filter(|case| {
                let kept = TextFilter::parse(&case.text)
                    .map(|filter| {
                        cases
                            .rows
                            .iter()
                            .filter(|row| {
                                filter
                                    .as_ref()
                                    .is_none_or(|filter| filter.keeps(&row.texts))
                            })
                            .map(|row| row.name.as_str())
                            .collect::<Vec<_>>()
                    })
                    .map_err(|error| error.code);
                let wanted = match case.refused {
                    Some(code) => Err(code),
                    None => Ok(case.keeps.iter().map(String::as_str).collect()),
                };
                kept != wanted
            })
            .map(|case| case.name.as_str())
            .collect();
        assert_eq!(wrong, Vec::<&str>::new());
    }

    fn dfa(text: &str) -> Result<Option<DfaFilter>, IpcError> {
        DfaFilter::build(text)
    }

    #[test]
    fn a_dfa_filter_keeps_each_text_the_window_s_filter_keeps() {
        let cases: Cases = serde_json::from_str(include_str!(
            "../../../../packages/protocol/src/text-cases.json"
        ))
        .unwrap();
        let wrong: Vec<(&str, &str)> = cases
            .cases
            .iter()
            .flat_map(|case| {
                cases
                    .rows
                    .iter()
                    .flat_map(|row| &row.texts)
                    .map(move |text| (case, text))
            })
            .filter(|(case, text)| {
                let window = TextFilter::parse(&case.text)
                    .map(|filter| filter.is_none_or(|filter| filter.keeps([text])))
                    .map_err(|error| error.code);
                let line = dfa(&case.text)
                    .map(|filter| filter.is_none_or(|filter| filter.keeps(text)))
                    .map_err(|error| error.code);
                window != line
            })
            .map(|(case, text)| (case.name.as_str(), text.as_str()))
            .collect();
        assert_eq!(wrong, Vec::<(&str, &str)>::new());
    }

    #[test]
    fn a_dfa_filter_refuses_a_unicode_word_boundary_and_names_ascii_s() {
        for text in [
            r"/\bslow\b/",
            r"/\b(?-i:[\x00-\x7f]*){142}[\x{E000}-\x{F8FF}]/",
            r"/(?-i:[a-z0-9.:\/-]*[a-m][a-z0-9.:\/-]{8}[\x{E000}-\x{F8FF}]|\b(?:[\x00-\x7f]?){102}[\x{E000}-\x{F8FF}])/",
        ] {
            let refused = dfa(text).err().unwrap();
            assert_eq!(refused.code, ErrorCode::FilterInvalidRegex, "{text}");
            assert!(refused.message.contains(r"(?-u:\b)"), "{text}");
        }
        let ascii = dfa(r"/(?-u:\b)SLOW(?-u:\b)/").unwrap().unwrap();
        assert!(ascii.keeps("level=warn slow query"));
        assert!(!ascii.keeps("level=warn slowly"));
    }

    #[test]
    fn a_dfa_filter_past_a_bound_of_its_build_is_refused() {
        for text in [
            "/^[a-z]{1000}/",
            "/(?:a?){400}#/",
            r"/(?-i:[!#%')+\-/13579;=?ACEGIKMOQSUWY\[\]_acegikmoqsuwy{}]?){60}\w/",
            r"/(?-i:[\x00-\x7f]?){1817}[\x{E000}-\x{F8FF}]/",
            r"/(?-i:[a-z0-9.:\/-]*[a-m][a-z0-9.:\/-]{8}[\x{E000}-\x{F8FF}]|(?:[\x00-\x7f]?){1809}[\x{E000}-\x{F8FF}])/",
        ] {
            let refused = dfa(text).err().map(|error| error.code);
            assert_eq!(refused, Some(ErrorCode::FilterInvalidRegex), "{text}");
        }
        for (text, kept, dropped) in [
            (
                r"/\w+@\w+\.\w+/",
                "from ops@example.com",
                "from ops at example",
            ),
            (
                r"/(?-i:[\x00-\x7f]?){300}[\x{E000}-\x{F8FF}]/",
                "level=info \u{E000}",
                "level=info",
            ),
            (
                r"/(?-i:[a-z0-9.:\/-]*[a-m][a-z0-9.:\/-]{8}[\x{E000}-\x{F8FF}])/",
                "web:a12345678\u{E001}",
                "web:A12345678\u{E001}",
            ),
        ] {
            let filter = dfa(text).unwrap().unwrap();
            assert!(filter.keeps(kept), "{text} keeps {kept}");
            assert!(!filter.keeps(dropped), "{text} drops {dropped}");
        }
    }

    #[test]
    fn cells_read_as_text() {
        assert_eq!(text(&Cell::Int(3)), "3");
        assert_eq!(text(&Cell::Number(1.5)), "1.5");
        assert_eq!(text(&Cell::Number(2.0)), "2");
        assert_eq!(text(&Cell::Bool(true)), "true");
        assert_eq!(text(&Cell::Null), "");
        assert_eq!(text(&Cell::Age), "");
    }
}
