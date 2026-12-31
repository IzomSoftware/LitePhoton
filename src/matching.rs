use regex::bytes::{Matches, Regex, RegexBuilder};

use crate::error::ScanError;

/// Upper bound on compiled regex size; rejects pathological patterns instead
/// of exhausting memory during compilation.
pub const MAX_REGEX_SIZE: usize = 10 * 1024 * 1024;

pub enum MatchStrategyIterator<'a> {
    Keyword(std::iter::Once<&'a [u8]>),
    Regex(Matches<'a, 'a>),
}

impl<'a> Iterator for MatchStrategyIterator<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            MatchStrategyIterator::Keyword(iter) => iter.next(),
            MatchStrategyIterator::Regex(iter) => iter.next().map(|m| m.as_bytes()),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Matcher {
    /// Substring match; an empty keyword matches every line.
    Keyword(Vec<u8>),
    Regex(Regex),
    /// Keyword takes precedence: a line containing the keyword yields the
    /// whole line, otherwise the regex matches are yielded individually.
    Both(Vec<u8>, Regex),
}

impl Matcher {
    /// Builds the matcher from the keyword and regex options. An empty regex
    /// string means no regex filter; combining both options gives the
    /// keyword-precedence [`Matcher::Both`] behavior.
    pub fn new(keyword: &[u8], pattern: &str) -> Result<Self, ScanError> {
        let regex = if pattern.is_empty() {
            None
        } else {
            Some(Self::compile(pattern)?)
        };
        Ok(match (keyword.is_empty(), regex) {
            (true, None) => Matcher::Keyword(Vec::new()),
            (false, None) => Matcher::Keyword(keyword.to_vec()),
            (true, Some(regex)) => Matcher::Regex(regex),
            (false, Some(regex)) => Matcher::Both(keyword.to_vec(), regex),
        })
    }

    /// Compiles a byte-oriented regex under [`MAX_REGEX_SIZE`].
    pub fn compile(pattern: &str) -> Result<Regex, ScanError> {
        RegexBuilder::new(pattern)
            .size_limit(MAX_REGEX_SIZE)
            .build()
            .map_err(|source| ScanError::Regex {
                pattern: pattern.to_owned(),
                source,
            })
    }

    /// Yields the byte slices of `line` that should be emitted. The regex arm
    /// returns the lazy `find_iter` directly so each line is scanned once;
    /// an iterator over zero matches behaves like `None` downstream.
    pub fn best_match<'a>(&'a self, line: &'a [u8]) -> Option<MatchStrategyIterator<'a>> {
        match self {
            Matcher::Keyword(keyword) => {
                if Self::contains(line, keyword) {
                    Some(MatchStrategyIterator::Keyword(std::iter::once(line)))
                } else {
                    None
                }
            }
            Matcher::Regex(regex) => Some(MatchStrategyIterator::Regex(regex.find_iter(line))),
            Matcher::Both(keyword, regex) => {
                if Self::contains(line, keyword) {
                    return Some(MatchStrategyIterator::Keyword(std::iter::once(line)));
                }
                Some(MatchStrategyIterator::Regex(regex.find_iter(line)))
            }
        }
    }

    fn contains(line: &[u8], keyword: &[u8]) -> bool {
        keyword.is_empty() || memchr::memmem::find(line, keyword).is_some()
    }
}
