//! Byte-oriented text scanner: reads files or stdin, filters lines by keyword
//! or regex, and streams the decorated matches to stdout or collects them for
//! the caller.
//!
//! Input is treated as raw bytes throughout; results collected through
//! [`scan::Scanner::scan`] with `get: true` are converted with lossy UTF-8
//! decoding so binary input never aborts a scan.

#![allow(non_snake_case)]

pub mod error;
pub mod input;
pub mod matching;
pub mod scan;
pub mod utils;
