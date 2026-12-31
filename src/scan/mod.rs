pub mod none_scanner;
pub mod rayon_scanner;
pub mod stdthread_scanner;

use std::collections::HashSet;
use std::io::{self, BufWriter, Read, Stdout, Write};
use std::str::FromStr;
use std::sync::{Arc, Mutex, PoisonError};

use memchr::memchr;

use crate::error::ScanError;
use crate::input::Input;
use crate::matching::Matcher;
use crate::scan::none_scanner::NoneScanner;
use crate::scan::rayon_scanner::RayonScanner;
use crate::scan::stdthread_scanner::StdThreadScanner;
use crate::utils::stdout_util::create_stdout_buf_write;

/// Files below this size are scanned sequentially instead of spawning
/// parallel workers, whose coordination costs more than the scan itself.
pub const MIN_PARALLEL_SIZE: u64 = 1024 * 1024;
/// Target size of one work unit for the `split` method.
pub const SPLIT_TARGET: usize = 1024 * 1024;
/// Streamed matches are written to stdout in batches of at least this size to
/// keep the output lock out of the per-line path.
const WRITE_BATCH: usize = 64 * 1024;
/// Upper bound for one buffered line in the streaming scanners; a file or
/// stream without newlines cannot make memory usage grow past this.
pub const MAX_LINE_CAPACITY: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConcurrencyProvider {
    Rayon,
    StdThread,
}

impl FromStr for ConcurrencyProvider {
    type Err = ScanError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "rayon" => Ok(Self::Rayon),
            "stdthread" => Ok(Self::StdThread),
            _ => Err(ScanError::UnknownProvider(s.to_owned())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConcurrencyMethod {
    /// Sequential scan; `simple` is the documented name, `none` a legacy alias.
    None,
    /// Line work units split at fine-grained boundaries and pulled dynamically.
    Split,
    /// One boundary-aligned byte range per worker.
    Chunk,
}

impl FromStr for ConcurrencyMethod {
    type Err = ScanError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "simple" | "none" => Ok(Self::None),
            "split" => Ok(Self::Split),
            "chunk" => Ok(Self::Chunk),
            _ => Err(ScanError::UnknownMethod(s.to_owned())),
        }
    }
}

/// Worker-local output sink. Stream mode batches decorated lines into a
/// private buffer and only touches the shared writer once per batch; collect
/// mode accumulates results for the caller without any shared lock.
pub(crate) enum WorkerOut {
    Collect {
        results: Vec<String>,
        scratch: Vec<u8>,
    },
    Stream {
        writer: Arc<Mutex<BufWriter<Stdout>>>,
        batch: Vec<u8>,
    },
}

impl WorkerOut {
    pub(crate) fn collect() -> Self {
        WorkerOut::Collect {
            results: Vec::new(),
            scratch: Vec::new(),
        }
    }

    pub(crate) fn stream(writer: Arc<Mutex<BufWriter<Stdout>>>) -> Self {
        WorkerOut::Stream {
            writer,
            batch: Vec::with_capacity(WRITE_BATCH),
        }
    }

    fn push(&mut self, prefix: &[u8], line: &[u8], suffix: &[u8]) -> io::Result<()> {
        match self {
            WorkerOut::Collect { results, scratch } => {
                scratch.clear();
                scratch.extend_from_slice(prefix);
                scratch.extend_from_slice(line);
                scratch.extend_from_slice(suffix);
                results.push(String::from_utf8_lossy(scratch).into_owned());
                Ok(())
            }
            WorkerOut::Stream { writer, batch } => {
                batch.extend_from_slice(prefix);
                batch.extend_from_slice(line);
                batch.extend_from_slice(suffix);
                batch.push(b'\n');
                if batch.len() >= WRITE_BATCH {
                    flush_batch(batch, writer)?;
                }
                Ok(())
            }
        }
    }

    /// Writes out any pending batch and flushes the underlying writer so
    /// callers never lose buffered output on success.
    fn finish(&mut self) -> io::Result<()> {
        if let WorkerOut::Stream { writer, batch } = self {
            flush_batch(batch, writer)?;
            writer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .flush()?;
        }
        Ok(())
    }

    fn into_results(self) -> Vec<String> {
        match self {
            WorkerOut::Collect { results, .. } => results,
            WorkerOut::Stream { .. } => Vec::new(),
        }
    }
}

fn flush_batch(batch: &mut Vec<u8>, writer: &Mutex<BufWriter<Stdout>>) -> io::Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let mut writer = writer.lock().unwrap_or_else(PoisonError::into_inner);
    writer.write_all(batch)?;
    batch.clear();
    Ok(())
}

pub struct ScanProperties<'a> {
    pub input: Box<dyn Input>,
    pub matcher: Matcher,
    pub prefix: &'a [u8],
    pub suffix: &'a [u8],
    /// Collect the decorated lines instead of streaming them to stdout.
    pub get: bool,
    /// Preserve input order in parallel scanners and in deduplication.
    pub stable: bool,
    /// Emit each distinct output line once, keeping the first occurrence.
    pub dedup: bool,
}

pub trait Scanner {
    /// Runs the scan; `Some` when `get` is set, `None` when results were
    /// streamed to stdout. I/O and matching failures abort with `ScanError`
    /// instead of producing partial output.
    fn scan(&self, scan_properties: ScanProperties) -> Result<Option<Vec<String>>, ScanError>;
}

pub struct ScanMethod {
    concurrency_method: ConcurrencyMethod,
    concurrency_provider: ConcurrencyProvider,
}

impl ScanMethod {
    pub fn new(method: ConcurrencyMethod, provider: ConcurrencyProvider) -> Self {
        ScanMethod {
            concurrency_method: method,
            concurrency_provider: provider,
        }
    }
}

pub struct ScannerBuilder;

impl ScannerBuilder {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(scan_method: ScanMethod) -> Box<dyn Scanner> {
        match scan_method.concurrency_method {
            ConcurrencyMethod::None => Box::new(NoneScanner),
            ConcurrencyMethod::Split => match scan_method.concurrency_provider {
                ConcurrencyProvider::Rayon => Box::new(RayonScanner {
                    method: scan_method.concurrency_method,
                }),
                ConcurrencyProvider::StdThread => Box::new(StdThreadScanner {
                    method: scan_method.concurrency_method,
                }),
            },
            ConcurrencyMethod::Chunk => match scan_method.concurrency_provider {
                ConcurrencyProvider::Rayon => Box::new(RayonScanner {
                    method: scan_method.concurrency_method,
                }),
                ConcurrencyProvider::StdThread => Box::new(StdThreadScanner {
                    method: scan_method.concurrency_method,
                }),
            },
        }
    }
}

/// Removes a single trailing carriage return so Windows line endings do not
/// feed a stray `\r` into end-anchored regexes.
pub(crate) fn strip_trailing_cr(line: &[u8]) -> &[u8] {
    match line.last() {
        Some(b'\r') => &line[..line.len() - 1],
        _ => line,
    }
}

/// Matches one raw line and writes every hit, decorated with the prefix and
/// suffix, to `out`.
pub(crate) fn emit_line(
    scan_properties: &ScanProperties,
    line: &[u8],
    out: &mut WorkerOut,
) -> io::Result<()> {
    let line = strip_trailing_cr(line);
    if let Some(matches) = scan_properties.matcher.best_match(line) {
        for matched in matches {
            out.push(scan_properties.prefix, matched, scan_properties.suffix)?;
        }
    }
    Ok(())
}

/// Sequential buffered scan shared by the `none` method, the small-file fast
/// path, stream inputs, and mmap fallbacks.
pub(crate) fn scan_sequential(
    scan_properties: &ScanProperties,
) -> Result<Option<Vec<String>>, ScanError> {
    let (mut out, writer) = if scan_properties.get {
        (WorkerOut::collect(), None)
    } else {
        let writer = Arc::new(Mutex::new(create_stdout_buf_write()));
        let out = if scan_properties.dedup {
            WorkerOut::collect()
        } else {
            WorkerOut::stream(Arc::clone(&writer))
        };
        (out, Some(writer))
    };

    let mut reader = scan_properties.input.create_read_buf()?;
    let mut line_buf = crate::utils::string_util::create_line_buf();
    let mut read_buf = crate::utils::string_util::create_read_buf();
    let mut tail = 0usize;

    loop {
        let read = match reader.read(&mut read_buf) {
            Ok(read) => read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err.into()),
        };
        if read == 0 {
            break;
        }
        line_buf.extend_from_slice(&read_buf[..read]);

        let mut search = tail;
        while let Some(pos) = memchr(b'\n', &line_buf[search..]) {
            let end = search + pos;
            emit_line(scan_properties, &line_buf[tail..end], &mut out)?;
            tail = end + 1;
            search = tail;
        }
        if tail > 0 {
            line_buf.drain(..tail);
            tail = 0;
        }
        if line_buf.len() > MAX_LINE_CAPACITY {
            return Err(ScanError::LineTooLong {
                limit: MAX_LINE_CAPACITY,
            });
        }
    }
    if tail < line_buf.len() {
        emit_line(scan_properties, &line_buf[tail..], &mut out)?;
    }

    out.finish()?;
    let results = out.into_results();
    finalize(scan_properties, results, writer.as_deref())
}

/// Decides how a parallel scanner should process its input: buffered reading
/// or mapped byte ranges. Stream inputs, zero-size metadata (which can hide
/// real content, e.g. procfs), small files, and mapping failures all degrade
/// to the sequential buffered scan instead of aborting.
pub(crate) enum ParallelPlan {
    Sequential,
    Mapped {
        mmap: memmap2::Mmap,
        ranges: Vec<(usize, usize)>,
    },
}

pub(crate) fn plan_parallel(
    input: &dyn Input,
    method: ConcurrencyMethod,
    workers: usize,
) -> Result<ParallelPlan, ScanError> {
    match input.size()? {
        None => Ok(ParallelPlan::Sequential),
        Some(len) if len < MIN_PARALLEL_SIZE => Ok(ParallelPlan::Sequential),
        Some(_) => {
            let mmap = match input.mmap() {
                Ok(mmap) => mmap,
                Err(err) => {
                    log::debug!("mmap failed ({err}); falling back to buffered reading");
                    return Ok(ParallelPlan::Sequential);
                }
            };
            let len = mmap.len();
            let target = match method {
                ConcurrencyMethod::Chunk => len.div_ceil(workers.max(1)),
                _ => SPLIT_TARGET,
            };
            let ranges = nominal_ranges(len, target)
                .into_iter()
                .filter_map(|range| snapped_range(&mmap, range))
                .collect();
            Ok(ParallelPlan::Mapped { mmap, ranges })
        }
    }
}

/// Splits `len` bytes into contiguous nominal ranges of at most `target`
/// bytes. Line boundaries are applied per range by [`snapped_range`].
pub(crate) fn nominal_ranges(len: usize, target: usize) -> Vec<(usize, usize)> {
    let target = target.max(1);
    let mut ranges = Vec::new();
    let mut begin = 0;
    while begin < len {
        let end = (begin + target).min(len);
        ranges.push((begin, end));
        begin = end;
    }
    ranges
}

/// Snaps a nominal range to line boundaries. Both neighbors of a boundary
/// search for the first newline at or after it, so the previous range extends
/// over the straddling line and the next range starts right after it: ranges
/// stay contiguous with no gaps or duplicated lines. Ranges past the last
/// newline collapse to nothing.
pub(crate) fn snapped_range(data: &[u8], range: (usize, usize)) -> Option<(usize, usize)> {
    let (begin, end) = range;
    let begin = if begin == 0 {
        0
    } else {
        begin + memchr(b'\n', &data[begin..])? + 1
    };
    let end = if end == data.len() {
        end
    } else {
        match memchr(b'\n', &data[end..]) {
            Some(pos) => end + pos + 1,
            None => data.len(),
        }
    };
    if begin < end {
        Some((begin, end))
    } else {
        None
    }
}

/// Scans one snapped byte range line by line.
pub(crate) fn scan_mmap_range(
    data: &[u8],
    scan_properties: &ScanProperties,
    range: (usize, usize),
    out: &mut WorkerOut,
) -> io::Result<()> {
    let (mut begin, end) = range;
    while begin < end {
        match memchr(b'\n', &data[begin..end]) {
            Some(pos) => {
                emit_line(scan_properties, &data[begin..begin + pos], out)?;
                begin += pos + 1;
            }
            None => {
                emit_line(scan_properties, &data[begin..end], out)?;
                break;
            }
        }
    }
    Ok(())
}

/// Deduplicates `lines`. With `stable`, first occurrences keep their input
/// order; otherwise the order is unspecified.
pub(crate) fn dedup_lines(lines: Vec<String>, stable: bool) -> Vec<String> {
    if stable {
        let mut seen = HashSet::with_capacity(lines.len());
        let mut kept = Vec::with_capacity(lines.len());
        for line in lines {
            if seen.insert(line.clone()) {
                kept.push(line);
            }
        }
        kept
    } else {
        lines
            .into_iter()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect()
    }
}

fn write_results(writer: &Mutex<BufWriter<Stdout>>, lines: &[String]) -> io::Result<()> {
    let mut writer = writer.lock().unwrap_or_else(PoisonError::into_inner);
    for line in lines {
        writer.write_all(line.as_bytes())?;
        writer.write_all(b"\n")?;
    }
    writer.flush()?;
    Ok(())
}

/// Shared final stage: deduplicates when requested, then either hands the
/// results to the caller or writes them to stdout.
pub(crate) fn finalize(
    scan_properties: &ScanProperties,
    results: Vec<String>,
    writer: Option<&Mutex<BufWriter<Stdout>>>,
) -> Result<Option<Vec<String>>, ScanError> {
    let results = if scan_properties.dedup {
        dedup_lines(results, scan_properties.stable)
    } else {
        results
    };
    if scan_properties.get {
        return Ok(Some(results));
    }
    if !results.is_empty() {
        let writer = writer.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "collected results need an output writer when get is false",
            )
        })?;
        write_results(writer, &results)?;
    }
    Ok(None)
}

/// Error slot for scoped-thread workers: the first failure wins and aborts
/// the whole scan once every worker has wound down.
#[derive(Default)]
pub(crate) struct ScanErrorSlot {
    error: Mutex<Option<io::Error>>,
}

impl ScanErrorSlot {
    pub(crate) fn store(&self, error: io::Error) {
        let mut slot = self.error.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(error);
        }
    }

    pub(crate) fn check(&self) -> Result<(), ScanError> {
        match self
            .error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            Some(err) => Err(err.into()),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_single_trailing_carriage_return_only() {
        assert_eq!(strip_trailing_cr(b"line\r"), b"line");
        assert_eq!(strip_trailing_cr(b"line\r\r"), b"line\r");
        assert_eq!(strip_trailing_cr(b"line"), b"line");
        assert_eq!(strip_trailing_cr(b""), b"");
    }

    #[test]
    fn nominal_ranges_cover_the_whole_length() {
        let ranges = nominal_ranges(10, 4);
        assert_eq!(ranges, vec![(0, 4), (4, 8), (8, 10)]);
        assert_eq!(nominal_ranges(0, 4), Vec::<(usize, usize)>::new());
        assert_eq!(
            nominal_ranges(5, 0),
            vec![(0, 1), (1, 2), (2, 3), (3, 4), (4, 5)]
        );
    }

    #[test]
    fn snapped_ranges_stay_contiguous_and_line_aligned() {
        let data = b"aaa\nbbb\nccc\nddd\n";
        // Two nominal ranges whose boundary splits a line.
        let first = snapped_range(data, (0, 6)).unwrap();
        let second = snapped_range(data, (6, 12)).unwrap();
        assert_eq!(first, (0, 8)); // aaa\nbbb\n
        assert_eq!(second, (8, 16)); // ccc\nddd\n
        assert_eq!(first.1, second.0);

        // A boundary after the last newline collapses to an empty range.
        assert_eq!(snapped_range(data, (16, 16)), None);
        // Data without any newline: a single range covers everything.
        let flat = b"one-line";
        assert_eq!(snapped_range(flat, (0, 4)), Some((0, 8)));
        assert_eq!(snapped_range(flat, (4, 8)), None);
    }
}
