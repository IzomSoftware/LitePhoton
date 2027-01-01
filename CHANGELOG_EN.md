# LitePhoton — Update Changelog (English)

Version basis: `3.0.3` (uploaded `LitePhoton-main.zip`)
Scope: full implementation of the supplied specification — critical bugs, security, performance, architecture, CI/CD.
Verification: `cargo check`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check`, `cargo test --all-targets` all pass (35 tests: 3 unit, 9 API, 23 CLI); release build (`panic=abort`, `lto=fat`) succeeds; `example/` compiles and runs.

> Behavioral notes (intentional, documented changes):
> - Matching now happens on the **raw line** and `--prefix`/`--suffix` are applied at a single shared output stage. Previously prefix/suffix were concatenated *before* matching, so a keyword or `^`-anchored regex could accidentally match (or fail on) the decoration bytes.
> - Regex mode emits **each regex match**; keyword mode emits the **whole line**. This was already the old behavior; it is now consistent across all scanners.
> - Files with size metadata `0` (e.g. `/proc/*`, which hold real content) are read buffered instead of memory-mapped, so they no longer produce empty output.

---

## 1. Critical Bugs & Core Functionality

### [BUG-01] `--regex` / `-r` was parsed but never connected
The CLI accepted `-r` and silently ignored it; only the keyword matcher was ever built. Regex compilation now happens up front through `RegexBuilder` with a size limit, errors propagate as `ScanError::Regex`, and `keyword + regex` together select `Matcher::Both` (documented keyword precedence per line).

```diff
  // src/main.rs — before
- matcher: Matcher::Keyword(args.keyword.as_bytes().to_vec()),
```

```diff
  // src/main.rs — after
+ let matcher = Matcher::new(args.keyword.as_bytes(), &args.regex)?;
```

```diff
  // src/matching.rs
+ pub fn new(keyword: &[u8], pattern: &str) -> Result<Self, ScanError> {
+     let regex = if pattern.is_empty() {
+         None
+     } else {
+         Some(Self::compile(pattern)?)
+     };
+     Ok(match (keyword.is_empty(), regex) {
+         (true, None) => Matcher::Keyword(Vec::new()),
+         (false, None) => Matcher::Keyword(keyword.to_vec()),
+         (true, Some(regex)) => Matcher::Regex(regex),
+         (false, Some(regex)) => Matcher::Both(keyword.to_vec(), regex),
+     })
+ }
```

### [BUG-02] `--dedup` was never applied in the pipeline
`args.dedup` was passed into `ScanProperties` but no scanner used it. Deduplication is now applied in one shared final stage, in both streaming and collect modes, in two flavors (see [PERF-05]):

```diff
  // src/scan/mod.rs — finalize()
+ let results = if scan_properties.dedup {
+     dedup_lines(results, scan_properties.stable)
+ } else {
+     results
+ };
```

### [BUG-03] `--prefix` / `--suffix` unified into one output stage
Every scanner previously concatenated `[prefix, line, suffix].concat()` itself before matching (three heap allocations per line, and matching against decorated bytes). Decoration now lives in one function used by all scanners:

```diff
  // src/scan/mod.rs
+ pub(crate) fn emit_line(
+     scan_properties: &ScanProperties,
+     line: &[u8],
+     out: &mut WorkerOut,
+ ) -> io::Result<()> {
+     let line = strip_trailing_cr(line);
+     if let Some(matches) = scan_properties.matcher.best_match(line) {
+         for matched in matches {
+             out.push(scan_properties.prefix, matched, scan_properties.suffix)?;
+         }
+     }
+     Ok(())
+ }
```

### [BUG-04] Zero/undersized `chunk_size` when `mmap_size < workers` corrupted output
`chunk_size = mmap_size / workers` could be `0`; workers then snapped ranges incorrectly, producing **duplicated partial lines** and, when a file had fewer bytes than workers, **scanning only the first line** (data loss). Ranges are now computed from actual boundaries and both neighbours snap to the *same* newline, so ranges stay contiguous:

```diff
- let chunk_size = mmap_size / rayon::current_num_threads();
- let mut begin = id * chunk_size;
- let mut end = begin + chunk_size;
+ // src/scan/mod.rs
+ pub(crate) fn nominal_ranges(len: usize, target: usize) -> Vec<(usize, usize)> { ... }
+ pub(crate) fn snapped_range(data: &[u8], range: (usize, usize)) -> Option<(usize, usize)> { ... }
+ // Chunk: one range per worker, target = len.div_ceil(workers)
+ // Split: ~1 MiB work units pulled dynamically
+ // Files < MIN_PARALLEL_SIZE (1 MiB): sequential fast path, no workers spawned
```

Regression coverage: the CLI matrix tests scan a 2.4 MB file with mixed line shapes across all method × provider combinations and require byte-identical (stable) or set-identical (unstable) output.

### [BUG-05] `unimplemented!()` holes in the dispatch matrix
`StdThread + Split`, `StdThread + None`, `Rayon + None` all panicked. The matrix is complete: `StdThread::Split` is implemented (dynamic atomic-cursor work queue), and directly constructed scanners with `None` delegate to the sequential scanner:

```diff
- ConcurrencyProvider::StdThread => {
-     unimplemented!()
- }
+ ConcurrencyProvider::StdThread => Box::new(StdThreadScanner {
+     method: scan_method.concurrency_method,
+ }),
```

### [BUG-06] `-m simple` (documented in README) did not parse
`strum`'s `EnumString` only accepted `none`. Hand-written `FromStr` implementations accept `simple` (documented name) and keep `none` as a backward-compatible alias, with actionable errors for unknown values:

```diff
- #[strum(serialize_all = "lowercase")]
- pub enum ConcurrencyMethod { None, Split, Chunk }
+ impl FromStr for ConcurrencyMethod {
+     fn from_str(s: &str) -> Result<Self, Self::Err> {
+         match s {
+             "simple" | "none" => Ok(Self::None),
+             "split" => Ok(Self::Split),
+             "chunk" => Ok(Self::Chunk),
+             _ => Err(ScanError::UnknownMethod(s.to_owned())),
+         }
+     }
+ }
```

### [BUG-07] `--stable` was ignored by parallel scanners
The flag was parsed and dropped. Order preservation is now enforced everywhere: Rayon uses indexed parallel iteration (collect keeps range order), StdThread Chunk merges per-worker results by range id, StdThread Split tags results with range indices and merges afterwards, and sequential output is naturally ordered:

```diff
  // src/scan/stdthread_scanner.rs — Split, stable path
+ let index = next.fetch_add(1, Ordering::Relaxed);
+ ...
+ local.push((index, out.into_results()));
  // merge afterwards:
+ merged[index] = results;
```

`stable` also selects the order-preserving dedup flavor (first occurrence wins).

### [BUG-08] stdin / `--bypass-stdin-check` logic was a double negative with panics
Old: `is_tty = !is_terminal && !bypass` then `panic!` on the else branch (so `--bypass-stdin-check` without files *panicked* even though the flag means "force stdin"). New logic is direct and errors are reported, never panicked:

```diff
- let is_tty = !std::io::IsTerminal::is_terminal(&std::io::stdin()) && !args.bypass_stdin_check;
  ...
- } else {
-     panic!("main.rs: No input file given")
- };
+ let stdin_is_terminal = io::stdin().is_terminal();
+ if !stdin_is_terminal || args.bypass_stdin_check {
+     vec![InputBuilder::new(InputType::Stdin)?]
+ } else {
+     return Err(ScanError::NoInput);
+ }
```

### [BUG-09] Read/scan errors were logged and swallowed
`Err(err) => { error!(...); break }` truncated output silently; `main` panicked instead of propagating. Every I/O error is now a `ScanError` that aborts the scan and exits non-zero with a message:

```diff
- Err(err) => {
-     error!("none_scanner.rs: Failed reading input {err}");
-     break
- },
+ Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
+ Err(err) => return Err(err.into()),
```

### [BUG-10] Buffered writers were never flushed explicitly
`BufWriter` flush-on-drop silently discards errors. Every path ends with an explicit flush whose error propagates:

```diff
  // src/scan/mod.rs — WorkerOut::finish()
+ flush_batch(batch, writer)?;
+ writer.lock().unwrap_or_else(PoisonError::into_inner).flush()?;
```

### [BUG-11 / OS-01] Windows CRLF broke end-anchored regexes
A line from `a\r\n` ends with `\r`, so `$` never bound. One trailing `\r` is stripped before matching (only one — inner `\r` bytes are preserved):

```diff
+ pub(crate) fn strip_trailing_cr(line: &[u8]) -> &[u8] {
+     match line.last() {
+         Some(b'\r') => &line[..line.len() - 1],
+         _ => line,
+     }
+ }
```

### [BUG-12 / OS-03] `mmap` failures panicked (`mmap().unwrap()`)
Empty files, special files and unmappable paths aborted the process. `plan_parallel` now degrades gracefully: zero-size metadata and mapping failures fall back to buffered reading:

```diff
- let mmap = scan_properties.input.mmap().unwrap();
+ let mmap = match input.mmap() {
+     Ok(mmap) => mmap,
+     Err(err) => {
+         log::debug!("mmap failed ({err}); falling back to buffered reading");
+         return Ok(ParallelPlan::Sequential);
+     }
+ };
```

---

## 2. Security & Reliability

### [SEC-01] `unsafe` mmap invariants documented and encapsulated
The only `unsafe` in the codebase is one call, guarded by the `FileInput::open` contract (regular file, read-only handle, validated on that same handle):

```diff
+ // SAFETY: FileInput::open guarantees the invariants Mmap::map relies
+ // on: the handle is a regular file opened read-only, this process
+ // never writes to it, and validation happened on this same handle.
+ unsafe { Mmap::map(&self.file) }
```

### [SEC-02] Bounded line buffer prevents OOM on newline-less input
The sequential scanner previously grew `line_buf` without limit (a 1 GB file without newlines = 1 GB heap). Streaming now enforces `MAX_LINE_CAPACITY` (16 MiB) and reports `ScanError::LineTooLong` instead of exhausting memory:

```diff
+ if line_buf.len() > MAX_LINE_CAPACITY {
+     return Err(ScanError::LineTooLong { limit: MAX_LINE_CAPACITY });
+ }
```

### [SEC-03] Unbounded/duplicated result allocations removed
`Arc<Mutex<Vec<String>>>` + final `.to_vec()` double-copied every result under one global lock. Workers now own their buffers (`WorkerOut`), merged once at the end:

```diff
- pub enum Out<W> { Results(Arc<Mutex<Vec<String>>>), Writer(Arc<Mutex<BufWriter<W>>>) }
- lock.push(String::from_utf8_lossy(bytes).into());
- let vec = lock.to_vec();
+ pub(crate) enum WorkerOut { Collect { results: Vec<String>, scratch: Vec<u8> }, Stream { ... } }
+ // one lock acquisition per worker (slot store), no full-vector copy
```

### [SEC-04] TOCTOU race between `metadata(path)` and `File::open(path)` eliminated
The old code validated `std::fs::metadata(file)`, then `File::open(file)`, then `InputBuilder` opened the path a *third* time — three separate resolutions of the path. The file is now opened exactly once and all validation happens on that handle:

```diff
- match std::fs::metadata(file) { ... }
- if let Err(e) = std::fs::File::open(file) { panic!(...) }
- inputs.push(InputBuilder::new(InputType::File(PathBuf::from(file))));
+ pub fn open(path: &Path) -> io::Result<Self> {
+     let file = File::open(path)?;
+     let metadata = file.metadata()?;
+     if !metadata.is_file() { return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file")); }
+     Ok(FileInput { file })
+ }
```

### [SEC-05] `unwrap()` / `expect()` / `unimplemented!()` replaced by structured errors
`thiserror` (declared but previously unused) now backs `ScanError`, and the scanner contract is `Result`-based:

```diff
- fn scan(&self, scan_properties: ScanProperties) -> Option<Vec<String>>;
+ fn scan(&self, scan_properties: ScanProperties) -> Result<Option<Vec<String>>, ScanError>;
```

```diff
+ // src/error.rs
+ #[derive(Debug, Error)]
+ pub enum ScanError {
+     #[error("I/O error: {0}")]
+     Io(#[from] io::Error),
+     #[error("failed to compile regex {pattern:?}: {source}")]
+     Regex { pattern: String, #[source] source: regex::Error },
+     #[error("unknown method {0:?}; expected one of: simple, none, split, chunk")]
+     UnknownMethod(String),
+     #[error("unknown provider {0:?}; expected one of: rayon, stdthread")]
+     UnknownProvider(String),
+     #[error("no input: pass -f <file> or pipe data into stdin; use --bypass-stdin-check to read stdin when it is a terminal")]
+     NoInput,
+     #[error("line exceeds the maximum buffered length of {limit} bytes")]
+     LineTooLong { limit: usize },
+ }
```

No `unwrap`/`expect`/`unimplemented!()` remains in runtime paths; lock poisoning is handled via `unwrap_or_else(PoisonError::into_inner)` and `main` returns `ExitCode` instead of panicking.

### [SEC-06] Regex size limit enforced

```diff
- pub fn compile_regex(regex_str: &str) -> Result<Regex, regex::Error> {
-     Regex::new(regex_str)
- }
+ pub fn compile(pattern: &str) -> Result<Regex, ScanError> {
+     RegexBuilder::new(pattern)
+         .size_limit(MAX_REGEX_SIZE)   // 10 MiB
+         .build()
+         .map_err(|source| ScanError::Regex { pattern: pattern.to_owned(), source })
+ }
```

---

## 3. Performance & Modernization

### [PERF-01] Global output `Mutex` out of the per-line path
Every emitted line previously locked the shared `Mutex` (or `Mutex<Vec<String>>`). Stream workers now batch into a private 64 KiB buffer and take the lock once per batch:

```diff
- let mut lock = writer.lock().unwrap();
- lock.write_all_with_newline(bytes).expect("mod.rs: Failed to print output");
+ // WorkerOut::Stream: batch.extend(...); if batch.len() >= WRITE_BATCH { flush_batch(...) }
```

### [PERF-02] Per-line `[prefix, line, suffix].concat()` eliminated
All decoration is now written into a reused scratch buffer (collect mode) or straight into the batch buffer (stream mode) — no intermediate `String` per line on the streaming path, and matches are borrowed `&[u8]` slices end to end.

```diff
- let line = [prefix, &line_buf[begin..i], suffix].concat();
- let line = line.as_slice();
+ out.push(scan_properties.prefix, matched, scan_properties.suffix)?;
```

### [PERF-03] `par_bridge()` replaced with true parallel slice processing
`mmap.split(b'\n').par_bridge()` funnels a sequential iterator through the bridge. Both methods now operate on disjoint, boundary-aligned ranges via indexed parallel iteration (`par_iter().enumerate()` / static ranges / atomic-cursor work queue for StdThread Split):

```diff
- mmap.split(|&b| b == b'\n')
-     .par_bridge()
-     .filter_map(|line| { ... })
-     .for_each(|iter| { ... });
+ ranges.par_iter().try_for_each(|&range| {
+     let mut out = WorkerOut::stream(Arc::clone(&writer));
+     scan_mmap_range(data, scan_properties, range, &mut out)?;
+     out.finish()
+ })?;
```

### [PERF-04] No double regex scan, no per-worker `ScanProperties` clones
`best_match` returned `is_match` then `find_iter` — the line was scanned twice for regex mode. The lazy `find_iter` is returned directly (an iterator over zero matches behaves like `None`). `ScanProperties::clone` (which re-opened the file and copied the keyword per worker) is gone entirely: workers borrow `&ScanProperties`, `&Mmap` through `rayon`/`thread` scopes.

```diff
- Matcher::Regex(regex) => {
-     if regex.is_match(line) {
-         return Some(MatchStrategyIterator::Regex(regex.find_iter(line)));
-     }
- }
+ Matcher::Regex(regex) => Some(MatchStrategyIterator::Regex(regex.find_iter(line))),
```

```diff
- impl<'a> Clone for ScanProperties<'a> { ... input: self.input.clone(), matcher: self.matcher.clone() ... }
- let scan_properties = scan_properties.clone();  // per worker
+ // closures borrow &ScanProperties; no clones, no re-opened handles
```

### [PERF-05] Order-preserving dedup alongside fast unordered dedup
`dedup_vec` round-tripped a `HashSet`, destroying input order unconditionally. `--stable --dedup` keeps the first occurrence of each line in input order; without `--stable` the fast unordered path is kept:

```diff
- pub fn dedup_vec(lines: Vec<String>) -> Vec<String> {
-     let hashset: HashSet<String> = lines.into_iter().collect();
-     let vec: Vec<String> = hashset.into_iter().collect();
-     vec
- }
+ pub(crate) fn dedup_lines(lines: Vec<String>, stable: bool) -> Vec<String> {
+     if stable {
+         let mut seen = HashSet::with_capacity(lines.len());
+         let mut kept = Vec::with_capacity(lines.len());
+         for line in lines {
+             if seen.insert(line.clone()) { kept.push(line); }
+         }
+         kept
+     } else {
+         lines.into_iter().collect::<HashSet<_>>().into_iter().collect()
+     }
+ }
```

### [PERF-06] Sequential fast path below a size threshold
Files under `MIN_PARALLEL_SIZE` (1 MiB) are scanned on the current thread instead of paying worker spawn/coordination costs; a single computed range also runs sequentially without spawning threads.

```diff
+ pub const MIN_PARALLEL_SIZE: u64 = 1024 * 1024;
+ Some(len) if len < MIN_PARALLEL_SIZE => Ok(ParallelPlan::Sequential),
```

---

## 4. Architecture, Cross-Platform & CI/CD

### [ARCH-01 / OS-04] `Input` trait cleaned up
Default methods containing `unimplemented!()` are gone. The trait now declares explicit capabilities that all return `io::Result`, unsupported capabilities return `io::ErrorKind::Unsupported` (never panic), and the shadowing `fn clone(&self) -> Box<dyn Input>` is removed:

```diff
  pub trait Input: Send + Sync {
-     fn open(&self) -> io::Result<File> { unimplemented!() }
-     fn get_metadata(&self) -> io::Result<Metadata> { unimplemented!() }
-     fn mmap(&self) -> io::Result<Mmap> { unimplemented!() }
-     fn create_read_buf(&self) -> io::Result<BufReader<Box<dyn Read + Send>>> { unimplemented!() }
-     fn clone(&self) -> Box<dyn Input> { unimplemented!() }
+     fn create_read_buf(&self) -> io::Result<BufReader<Box<dyn Read + Send>>>;
+     fn mmap(&self) -> io::Result<Mmap>;
+     fn size(&self) -> io::Result<Option<u64>>;
  }
```

### [ARCH-02] Dead commented-out legacy files removed
`src/input/get_input.rs` (443 lines) and `src/input/print_input.rs` (601 lines) — entirely commented-out code — are deleted.

### [ARCH-03] `example/src/main.rs` fixed
It referenced non-existent modules (`LitePhoton::input::print_input`, `LitePhoton::common::Method`) and `unsafe`. Rewritten against the public API; it compiles and runs:

```diff
- use LitePhoton::input::Input;
- use LitePhoton::input::print_input;
- unsafe {
-     print_input::input(LitePhoton::common::Method::Rayon, input, true, "test".into(),)
-         .expect("Cannot iterate over file");
- }
+ let results = scanner.scan(ScanProperties {
+     input, matcher: Matcher::new(b"test", "")?, prefix: b"", suffix: b"",
+     get: true, stable: true, dedup: false,
+ })?;
+ println!("{results:?}");
```

### [ARCH-04] Integration test suite added
`tests/cli.rs` (23 tests) and `tests/api.rs` (9 tests) cover: empty files, small files, the chunk-boundary matrix (all method × provider combinations on a 2.4 MB mixed-shape file), CRLF + `$` regex, regex multi-match, keyword+regex precedence, stable ordering across parallel scanners, stable/unordered dedup, piped stdin, `--bypass-stdin-check`, missing file / directory / unknown method / unknown provider / oversized line / oversized regex failures, and binary (lossy UTF-8) input. Plus 3 unit tests for the byte-range math and CRLF stripping.

### [ARCH-05 / ARCH-07] `Cargo.toml` cleaned up
Declared `rust-version = "1.85"` (edition 2024 baseline), removed `strum`/`strum_macros` (dead after hand-written `FromStr`), `thiserror` is now actually used, and the file was normalized to LF like every other file in the repo. UTF-8 vs byte handling is clarified in crate docs: scanning is byte-oriented (`regex::bytes`), collected results use lossy UTF-8 conversion.

```diff
+ rust-version = "1.85"
- strum = "0.28.0"
- strum_macros = "0.28.0"
```

### [CI-01 to CI-04 / OS-02] GitHub Actions rewritten
- Archived `actions/create-release@v1` / `actions/upload-release-asset@v1` replaced by `softprops/action-gh-release@v2` ([CI-01]).
- `fmt` → `clippy -D warnings` → `test` run in a `verify` job that gates the release jobs, so releases can no longer be created from a failing build ([CI-02]).
- Linux / Windows / macOS build matrix with per-triple asset names ([CI-03]).
- Least-privilege permissions: top-level `contents: read`; only the `version` and `release` jobs get `contents: write`; the useless `packages: write` is gone ([CI-04]).

```diff
- uses: actions/create-release@v1
- uses: actions/upload-release-asset@v1
+ uses: softprops/action-gh-release@v2
+   tag_name: ${{ needs.version.outputs.version }}
+   files: ${{ matrix.asset }}*
```

```diff
- permissions:
-   contents: write
-   packages: write
+ permissions:
+   contents: read        # top level
+   # contents: write only in version/release jobs
```

```diff
  jobs:
+   verify:
+     steps:
+       - run: cargo fmt --all --check
+       - run: cargo clippy --all-targets -- -D warnings
+       - run: cargo test --all-targets
+   release:
+     needs: [verify, version]
+     strategy:
+       matrix:
+         include:
+           - { os: ubuntu-latest, asset: LitePhoton-x86_64-unknown-linux-gnu }
+           - { os: windows-latest, asset: LitePhoton-x86_64-pc-windows-msvc }
+           - { os: macos-latest, asset: LitePhoton-aarch64-apple-darwin }
```

---

## Verification transcript (summary)

```
$ cargo clippy --all-targets -- -D warnings
    Finished `dev` profile ... (0 warnings)

$ cargo fmt --all --check
    (clean)

$ cargo test --all-targets
running 3 tests ... test result: ok. 3 passed; 0 failed
running 9 tests ... test result: ok. 9 passed; 0 failed
running 23 tests ... test result: ok. 23 passed; 0 failed

$ cargo build --release
    Finished `release` profile [optimized] (panic=abort, lto=fat)

$ cd example && cargo check && cargo run
    Finished ... Some(["this is a test line", "test again"])
```

Manual smoke tests (release binary): `/proc/version` scanned correctly via both parallel and sequential paths; 55 MB file scanned identically by `split` (rayon) and `chunk` (stdthread) in ~50 ms; 17 MB single-line file handled via mmap path (the 16 MiB cap is enforced on the streaming path only, by design); piped stdin dedup preserved order.

---

# Optimization Update — Hardware-Accelerated Dedup, L2 Batching, madvise

Three low-level optimizations across the dedup pipeline, the worker output batching, and the memory-mapping layer. Verification: `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo build --release` clean; `cargo check` passes for `x86_64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, and `aarch64-apple-darwin`.

Measured effect (release binary, 19.2 MB / 600k-line file with ~5k unique values, `--dedup`): **99 ms → 20 ms (~5x faster)** versus the previous build; plain keyword streaming is unchanged (12 ms both builds).

## [OPT-1] Hardware-accelerated zero-string deduplication (`gxhash` + u64 identity set)

`gxhash` 3.5 (AES-NI on x86_64, ARM crypto extensions on aarch64) replaces SipHash-on-`String` in the dedup pipeline. Deduplication now runs on the raw decorated line bytes through a `HashSet<u64, BuildHasherDefault<IdentityHasher>>` identity set, so a duplicate line is dropped **before any heap allocation** — collect mode no longer allocates a `String` (or even a byte `Vec`) for it.

Because `gxhash` is AES-round based, the crate requires `aes` target features; `.cargo/config.toml` enables them per-arch for every cargo invocation (including CI and `example/`, which inherits the root config through parent-directory discovery).

```diff
  // Cargo.toml
+ gxhash = "3"
```

```diff
+ // .cargo/config.toml
+ [target.'cfg(target_arch = "x86_64")']
+ rustflags = ["-C", "target-feature=+aes,+sse2"]
+
+ [target.'cfg(target_arch = "aarch64")']
+ rustflags = ["-C", "target-feature=+aes,+neon"]
```

```diff
  // src/scan/mod.rs
- use std::collections::HashSet;
+ use std::collections::HashSet;
+ use std::hash::{BuildHasherDefault, Hasher};
```

```diff
+ #[derive(Default)]
+ pub(crate) struct IdentityHasher(u64);
+
+ impl Hasher for IdentityHasher {
+     fn write(&mut self, _bytes: &[u8]) {}
+     fn write_u64(&mut self, value: u64) {
+         self.0 = value;
+     }
+     fn finish(&self) -> u64 {
+         self.0
+     }
+ }
+
+ type SeenSet = HashSet<u64, BuildHasherDefault<IdentityHasher>>;
```

The identity `BuildHasher` stores the `gxhash64` value directly (`write_u64` passthrough), avoiding a second hash of the hash.

Emission-time dedup in the worker sink — the hash check runs on the reused scratch buffer before any per-line allocation:

```diff
  // src/scan/mod.rs — WorkerOut::push, Collect arm
- results.push(String::from_utf8_lossy(scratch).into_owned());
+ if seen
+     .as_mut()
+     .is_some_and(|seen| !seen.insert(gxhash::gxhash64(scratch, 0)))
+ {
+     return Ok(());
+ }
+ lines.push(scratch.clone());
```

Stream mode dedups on contiguous byte slices too (used by the sequential scanner, so `--dedup` on stdin/small files streams uniques directly instead of buffering everything):

```diff
  // src/scan/mod.rs — WorkerOut::push, Stream arm
+ Some(seen) => {
+     scratch.clear();
+     scratch.extend_from_slice(prefix);
+     scratch.extend_from_slice(line);
+     scratch.extend_from_slice(suffix);
+     if !seen.insert(gxhash::gxhash64(scratch, 0)) {
+         return Ok(());
+     }
+     scratch
+ }
```

Collect mode now stores raw byte lines (`RangeLines = Vec<Vec<u8>>`) and the final `String` conversion happens once in `finalize` only for lines that survive the cross-worker dedup pass:

```diff
- pub(crate) fn dedup_lines(lines: Vec<String>, stable: bool) -> Vec<String>
+ fn filter_seen(lines: RangeLines) -> RangeLines {
+     let mut seen = SeenSet::with_capacity_and_hasher(lines.len(), BuildHasherDefault::default());
+     lines
+         .into_iter()
+         .filter(|line| seen.insert(gxhash::gxhash64(line, 0)))
+         .collect()
+ }
```

```diff
  // src/scan/mod.rs — finalize()
- let results = if scan_properties.dedup {
-     dedup_lines(results, scan_properties.stable)
- } else { results };
- if scan_properties.get { return Ok(Some(results)); }
+ let lines = if scan_properties.dedup { filter_seen(lines) } else { lines };
+ if scan_properties.get {
+     return Ok(Some(lines.into_iter()
+         .map(|line| String::from_utf8_lossy(&line).into_owned()).collect()));
+ }
```

Semantics preserved (C2):
- `--stable --dedup`: per-worker/range identity sets remove intra-range duplicates at emission (before allocation); the ordered merge then runs `filter_seen`, which keeps the **first occurrence in deterministic input order**. Proof of equivalence: a line's first occurrence in merged order survives both stages; every later copy was already dropped or is removed by the filter.
- `--dedup` (fast, unordered): same filter; order was already unspecified before (randomized `HashSet` iteration), now it is deterministic.

Trade-off documented: deduplication is now on 64-bit hashes, so two distinct lines with an identical `gxhash64` value would collapse — the probability is ~n^2/2^65 per run, the standard cost of a u64 identity set. All outputs are byte-identical to the previous build on comparison runs (stable dedup diff-clean; unordered dedup set-equal).

## [OPT-2] L2-cache-aligned worker output batching (256 KiB)

`WRITE_BATCH` grows from 64 KiB to 262_144 bytes, pre-allocated once per worker; the flush decision now happens **before** a line is appended, so a batch never overruns the buffer mid-line, and `flush_batch` clears without deallocating capacity. Decoration uses direct slice copies (`extend_from_slice` + `push(b'\n')`) — no intermediate line `String`/`Vec`.

```diff
- /// Streamed matches are written to stdout in batches of at least this size to
- /// keep the output lock out of the per-line path.
- const WRITE_BATCH: usize = 64 * 1024;
+ /// Streamed matches are written to stdout in 256 KiB batches sized to stay
+ /// resident in core-private L2 cache, keeping the output lock and the kernel
+ /// write path out of the per-line cost.
+ const WRITE_BATCH: usize = 262_144;
```

```diff
+ fn append_line(
+     batch: &mut Vec<u8>,
+     writer: &Mutex<BufWriter<Stdout>>,
+     pieces: &[&[u8]],
+ ) -> io::Result<()> {
+     let total = pieces.iter().map(|piece| piece.len()).sum::<usize>() + 1;
+     if batch.len() + total > WRITE_BATCH {
+         flush_batch(batch, writer)?;
+     }
+     for piece in pieces {
+         batch.extend_from_slice(piece);
+     }
+     batch.push(b'\n');
+     Ok(())
+ }
```

```diff
- WorkerOut::Stream { writer, batch } => {
-     batch.extend_from_slice(prefix);
-     batch.extend_from_slice(line);
-     batch.extend_from_slice(suffix);
-     batch.push(b'\n');
-     if batch.len() >= WRITE_BATCH {
-         flush_batch(batch, writer)?;
-     }
-     Ok(())
- }
+ WorkerOut::Stream { writer, batch, scratch, seen } => {
+     ...
+     None => {
+         append_line(batch, writer, &[prefix, line, suffix])?;
+         return Ok(());
+     }
+     ...
+     append_line(batch, writer, &[decorated])?;
+     Ok(())
+ }
```

## [OPT-3] Kernel memory-mapping hints (madvise sequential + transparent huge pages)

Applied immediately after mapping in `FileInput::mmap`; both are best-effort (`let _ = ...`) so virtual filesystems or unsupported mounts can never fail the scan. `Advice::Sequential` maximizes kernel read-ahead for the line-scan access pattern; `Advice::HugePage` (MADV_HUGEPAGE) hints 2 MiB Transparent Huge Pages on Linux to reduce TLB misses. `memmap2::Advice`/`Mmap::advise` are `#[cfg(unix)]`-gated upstream, so the sequential hint is unix-scoped and the hugepage hint linux-scoped; Windows/macOS compile cleanly (verified via `cargo check --target x86_64-pc-windows-msvc` and `--target aarch64-apple-darwin`).

```diff
  // src/input.rs — FileInput::mmap (SAFETY comment unchanged)
- unsafe { Mmap::map(&self.file) }
+ let mmap = unsafe { Mmap::map(&self.file)? };
+ #[cfg(unix)]
+ let _ = mmap.advise(memmap2::Advice::Sequential);
+ #[cfg(target_os = "linux")]
+ let _ = mmap.advise(memmap2::Advice::HugePage);
+ Ok(mmap)
```

## Verification transcript (this update)

```
$ cargo fmt --all --check                     → clean
$ cargo clippy --all-targets -- -D warnings   → 0 warnings
$ cargo build --release                       → ok
$ cargo check --target x86_64-pc-windows-msvc → ok
$ cargo check --target aarch64-apple-darwin   → ok

Behavioral comparison vs previous release binary:
  --dedup (stable)            → byte-identical output (diff clean)
  --dedup --stable=false      → set-identical output
  -k / CRLF regex / prefix+suffix / stdin → identical
  split|chunk x rayon|stdthread matrix (2.3 MB mixed-shape file) → all md5-identical
  stable dedup matrix vs sequential dedup → all md5-identical

Timing (19.2 MB, 600k lines, ~5k unique, --dedup): baseline 99 ms → optimized 20 ms (~5x)
Timing (19.2 MB keyword streaming): 12 ms → 12 ms (no regression)
```
