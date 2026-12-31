use std::io;
use thiserror::Error;

/// Every failure that can abort a scan or startup, with actionable context.
#[derive(Debug, Error)]
pub enum ScanError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),

    #[error("failed to compile regex {pattern:?}: {source}")]
    Regex {
        pattern: String,
        #[source]
        source: regex::Error,
    },

    #[error("unknown method {0:?}; expected one of: simple, none, split, chunk")]
    UnknownMethod(String),

    #[error("unknown provider {0:?}; expected one of: rayon, stdthread")]
    UnknownProvider(String),

    #[error(
        "no input: pass -f <file> or pipe data into stdin; use --bypass-stdin-check to read stdin when it is a terminal"
    )]
    NoInput,

    #[error("line exceeds the maximum buffered length of {limit} bytes")]
    LineTooLong { limit: usize },
}
