# گزارش تغییرات LitePhoton (فارسی)

مبنای نسخه: `3.0.3` (بسته‌ی آپلودشده‌ی `LitePhoton-main.zip`)
دامنه: پیاده‌سازی کامل مشخصات داده‌شده — باگ‌های بحرانی، امنیت، کارایی، معماری و CI/CD.
راستی‌آزمایی: `cargo check`، `cargo clippy --all-targets -- -D warnings`، `cargo fmt --all --check` و `cargo test --all-targets` همه بدون خطا اجرا می‌شوند (۳۵ تست: ۳ تست واحد، ۹ تست API، ۲۳ تست CLI)؛ بیلد Release (با `panic=abort` و `lto=fat`) موفق است؛ پوشه‌ی `example/` کامپایل و اجرا می‌شود.

> نکات رفتاری (تغییرات عمدی و مستندشده):
> - تطبیق (matching) اکنون روی **خط خام** انجام می‌شود و `--prefix`/`--suffix` در یک مرحله‌ی خروجی مشترک اعمال می‌شوند. قبلاً prefix/suffix **قبل از** تطبیق به خط چسبانده می‌شدند؛ در نتیجه یک کلمه‌کلیدی یا regex لنگرشده به `^` می‌توانست ناخواسته با بایت‌های تزئینی تطبیق کند (یا از آن ناکام بماند).
> - در حالت regex هر **تطبیقِ regex** چاپ می‌شود و در حالت کلمه‌کلیدی **کل خط**؛ این همان رفتار قدیمی بود که اکنون روی همه‌ی اسکنرها یکدست شده است.
> - فایل‌هایی که اندازه‌ی آن‌ها در متادیتا `0` است (مثل `/proc/*` که محتوای واقعی دارند) به‌جای mmap به‌صورت بافرداشته خوانده می‌شوند و دیگر خروجی خالی نمی‌دهند.

---

## ۱. باگ‌های بحرانی و عملکرد اصلی

### [BUG-01] آرگومان `--regex` / `-r` فقط parse می‌شد و هیچ‌گاه وصل نبود
CLI مقدار `-r` را می‌گرفت و بی‌صدا نادیده می‌گرفت؛ فقط matcher کلمه‌کلیدی ساخته می‌شد. اکنون کامپایل regex از ابتدا با `RegexBuilder` (به‌همراه محدودیت حجم) انجام می‌شود، خطاها به‌صورت `ScanError::Regex` منتقل می‌شوند و در صورت دادن هم‌زمان keyword و regex، حالت `Matcher::Both` (با اولویت مستندشده‌ی کلمه‌کلیدی در هر خط) انتخاب می‌شود.

```diff
  // src/main.rs — قبل
- matcher: Matcher::Keyword(args.keyword.as_bytes().to_vec()),
```

```diff
  // src/main.rs — بعد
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

### [BUG-02] `--dedup` هیچ‌گاه در خط لوله اعمال نمی‌شد
مقدار `args.dedup` به `ScanProperties` پاس داده می‌شد اما هیچ اسکنری از آن استفاده نمی‌کرد. حذف تکراری‌ها اکنون در یک مرحله‌ی نهایی مشترک، هم در حالت streaming و هم collect، با دو روش (بخش [PERF-05]) انجام می‌شود:

```diff
  // src/scan/mod.rs — finalize()
+ let results = if scan_properties.dedup {
+     dedup_lines(results, scan_properties.stable)
+ } else {
+     results
+ };
```

### [BUG-03] یکپارچه‌سازی `--prefix` / `--suffix` در یک مرحله‌ی خروجی مشترک
قبلاً هر اسکنر خودش `[prefix, line, suffix].concat()` را قبل از تطبیق انجام می‌داد (سه تخصیص heap در هر خط و تطبیق روی بایت‌های تزئینی‌شده). اکنون تزئین در یک تابع مشترک برای همه‌ی اسکنرها انجام می‌شود:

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

### [BUG-04] خرابی خروجی با `chunk_size` صفر یا کوچک وقتی `mmap_size < workers`
`chunk_size = mmap_size / workers` می‌توانست `0` شود؛ در نتیجه بازه‌های کاری اشتباه snap می‌شدند، **خطوط نیمه بریده تکراری** تولید می‌شدند و اگر فایل از تعداد workerها بایت کمتری داشت، **فقط خط اول اسکن می‌شد** (از دست رفتن داده). اکنون بازه‌ها از مرزهای واقعی محاسبه می‌شوند و هر دو همسایه‌ی یک مرز به **همان** newline snap می‌کنند، پس بازه‌ها پیوسته می‌مانند:

```diff
- let chunk_size = mmap_size / rayon::current_num_threads();
- let mut begin = id * chunk_size;
- let mut end = begin + chunk_size;
+ // src/scan/mod.rs
+ pub(crate) fn nominal_ranges(len: usize, target: usize) -> Vec<(usize, usize)> { ... }
+ pub(crate) fn snapped_range(data: &[u8], range: (usize, usize)) -> Option<(usize, usize)> { ... }
+ // حالت Chunk: یک بازه برای هر worker با target = len.div_ceil(workers)
+ // حالت Split: واحدهای کاری حدوداً ۱ مگابایتی که به‌صورت پویا برداشته می‌شوند
+ // فایل‌های کوچک‌تر از MIN_PARALLEL_SIZE (۱ مگابایت): مسیر سریع ترتیبی، بدون spawn کردن worker
```

پوشش رگرسیون: تست‌های ماتریسی CLI یک فایل ۲٫۴ مگابایتی با اشکال متنوع خط را روی تمام ترکیب‌های method × provider اسکن می‌کنند و خروجی یکسان (در حالت stable) یا مجموعه‌یکسان (در حالت unstable) را الزامی می‌کنند.

### [BUG-05] حفره‌های `unimplemented!()` در ماتریس dispatch
ترکیب‌های `StdThread + Split`، `StdThread + None` و `Rayon + None` همه panik می‌کردند. ماتریس کامل شد: `StdThread::Split` پیاده‌سازی شد (صف‌کار پویا با شمارنده‌ی اتمیک) و اسکنرهایی که مستقیماً با `None` ساخته شوند به اسکنر ترتیبی منتقل می‌شوند:

```diff
- ConcurrencyProvider::StdThread => {
-     unimplemented!()
- }
+ ConcurrencyProvider::StdThread => Box::new(StdThreadScanner {
+     method: scan_method.concurrency_method,
+ }),
```

### [BUG-06] `-m simple` (مستند در README) parse نمی‌شد
`EnumString` کتابخانه‌ی strum فقط `none` را می‌پذیرفت. پیاده‌سازی دستی `FromStr` مقدار `simple` (نام مستندشده) را می‌پذیرد و `none` را به‌عنوان نام مستعار قدیمی حفظ می‌کند؛ مقادیر ناشناخته خطای توصیفی می‌دهند:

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

### [BUG-07] پرچم `--stable` توسط اسکنرهای موازی نادیده گرفته می‌شد
این پرچم parse می‌شد ولی دور انداخته می‌شد. حفظ ترتیب اکنون در همه‌جا اعمال می‌شود: Rayon از پیمایش موازی indexدار استفاده می‌کند (collect ترتیب بازه‌ها را حفظ می‌کند)، در StdThread Chunk نتایج هر worker بر اساس شناسه‌ی بازه ادغام می‌شوند، در StdThread Split نتایج با شماره‌ی بازه برچسب‌خورده و سپس ادغام می‌شوند، و خروجی ترتیبی ذاتاً مرتب است:

```diff
  // src/scan/stdthread_scanner.rs — Split، مسیر stable
+ let index = next.fetch_add(1, Ordering::Relaxed);
+ ...
+ local.push((index, out.into_results()));
  // ادغام بعدی:
+ merged[index] = results;
```

پرچم `stable` همچنین نوع حفظِ ترتیبِ حذف تکراری‌ها را انتخاب می‌کند (اولین وقوع باقی می‌ماند).

### [BUG-08] منطق stdin و `--bypass-stdin-check` دو منفیِ گیج‌کننده با panik بود
قبلی: `is_tty = !is_terminal && !bypass` و سپس `panic!` در شاخه‌ی else (یعنی `--bypass-stdin-check` بدون فایل **panik می‌کرد** در حالی که معنای پرچم «stdin را اجباری بخوان» است). منطق جدید مستقیم است و خطاها گزارش می‌شوند، هرگز panik نمی‌کنند:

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

### [BUG-09] خطاهای خواندن/اسکن لاگ و نادیده گرفته می‌شدند
`Err(err) => { error!(...); break }` خروجی را بی‌صدا قطع می‌کرد و `main` به‌جای انتشار خطا panik می‌کرد. اکنون هر خطای I/O یک `ScanError` است که اسکن را متوقف و با کد خروج غیرصفر و پیام مناسب خارج می‌شود:

```diff
- Err(err) => {
-     error!("none_scanner.rs: Failed reading input {err}");
-     break
- },
+ Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
+ Err(err) => return Err(err.into()),
```

### [BUG-10] بافرهای خروجی هرگز به‌صورت صریح flush نمی‌شدند
flush-در-drop بافر خطاها را بی‌صدا دور می‌ریزد. همه‌ی مسیرها اکنون با یک flush صریح تمام می‌شوند که خطای آن منتقل می‌شود:

```diff
  // src/scan/mod.rs — WorkerOut::finish()
+ flush_batch(batch, writer)?;
+ writer.lock().unwrap_or_else(PoisonError::into_inner).flush()?;
```

### [BUG-11 / OS-01] خط‌پایان ویندوزی CRLF، regexهای لنگر به انتها را می‌شکست
خطی که از `a\r\n` می‌آید به `\r` ختم می‌شد، پس `$` هرگز برقرار نمی‌شد. اکنون فقط یک `\r` انتهایی قبل از تطبیق حذف می‌شود (فقط یکی — `\r`های میانی حفظ می‌شوند):

```diff
+ pub(crate) fn strip_trailing_cr(line: &[u8]) -> &[u8] {
+     match line.last() {
+         Some(b'\r') => &line[..line.len() - 1],
+         _ => line,
+     }
+ }
```

### [BUG-12 / OS-03] شکست mmap با `mmap().unwrap()` برنامه را می‌خواباند
فایل خالی، فایل‌های خاص و مسیرهای غیرقابل‌map باعث abort می‌شدند. اکنون `plan_parallel` با ملایمت افت می‌کند: متادیتای اندازه‌ی صفر و شکست mmap به خواندن بافرداشته برمی‌گردند:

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

## ۲. امنیت و قابلیت اطمینان

### [SEC-01] مستندسازی و کپسوله‌کردن invariantهای `unsafe` مربوط به mmap
تنها `unsafe` کل کدبیس یک فراخوانی است که با قرارداد `FileInput::open` محافظت می‌شود (فایل معمولی، هندل فقط‌خواندنی، اعتبارسنجی روی همان هندل):

```diff
+ // SAFETY: FileInput::open guarantees the invariants Mmap::map relies
+ // on: the handle is a regular file opened read-only, this process
+ // never writes to it, and validation happened on this same handle.
+ unsafe { Mmap::map(&self.file) }
```

### [SEC-02] محدودیت ظرفیت بافر خط، جلوگیری از OOM روی ورودی بدون newline
اسکنر ترتیبی قبلاً `line_buf` را بدون حد رشد می‌داد (فایل ۱ گیگابایتی بدون newline یعنی ۱ گیگابایت heap). اکنون مسیر streaming حد `MAX_LINE_CAPACITY` (۱۶ مگابایت) را اعمال می‌کند و به‌جای مصرف حافظه، `ScanError::LineTooLong` می‌دهد:

```diff
+ if line_buf.len() > MAX_LINE_CAPACITY {
+     return Err(ScanError::LineTooLong { limit: MAX_LINE_CAPACITY });
+ }
```

### [SEC-03] حذف تخصیص‌های تکراری و بدون‌کران برای نتایج
`Arc<Mutex<Vec<String>>>` به‌همراه `.to_vec()` نهایی هر نتیجه را دو بار زیر یک قفل سراسری کپی می‌کرد. اکنون هر worker بافر خودش را دارد (`WorkerOut`) و فقط یک‌بار در پایان ادغام می‌شود:

```diff
- pub enum Out<W> { Results(Arc<Mutex<Vec<String>>>), Writer(Arc<Mutex<BufWriter<W>>>) }
- lock.push(String::from_utf8_lossy(bytes).into());
- let vec = lock.to_vec();
+ pub(crate) enum WorkerOut { Collect { results: Vec<String>, scratch: Vec<u8> }, Stream { ... } }
+ // فقط یک قفل به ازای هر worker (ذخیره‌ی اسلات)، بدون کپی کامل بردار
```

### [SEC-04] حذف شرایط TOCTOU بین `metadata(path)` و `File::open(path)`
کد قدیمی ابتدا `std::fs::metadata(file)` را می‌گرفت، سپس `File::open(file)` می‌کرد و بعد `InputBuilder` مسیر را برای سومین بار باز می‌کرد — سه resolve جداگانه از یک مسیر. اکنون فایل دقیقاً یک‌بار باز می‌شود و اعتبارسنجی روی همان هندل انجام می‌شود:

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

### [SEC-05] جایگزینی `unwrap()` / `expect()` / `unimplemented!()` با خطاهای ساخت‌یافته
`thiserror` (که در Cargo.toml بود ولی استفاده نمی‌شد) اکنون پشتوانه‌ی `ScanError` است و قرارداد اسکنر بر پایه‌ی `Result` است:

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

هیچ `unwrap`/`expect`/`unimplemented!()` در مسیرهای زمان اجرا باقی نمانده؛ مسموم‌شدن قفل با `unwrap_or_else(PoisonError::into_inner)` مدیریت می‌شود و `main` به‌جای panik، `ExitCode` برمی‌گرداند.

### [SEC-06] اعمال محدودیت حجم regex

```diff
- pub fn compile_regex(regex_str: &str) -> Result<Regex, regex::Error> {
-     Regex::new(regex_str)
- }
+ pub fn compile(pattern: &str) -> Result<Regex, ScanError> {
+     RegexBuilder::new(pattern)
+         .size_limit(MAX_REGEX_SIZE)   // ۱۰ مگابایت
+         .build()
+         .map_err(|source| ScanError::Regex { pattern: pattern.to_owned(), source })
+ }
```

---

## ۳. کارایی و مدرن‌سازی

### [PERF-01] برداشتن قفل سراسری خروجی از مسیر هر خط
قبلاً هر خطِ منتشرشده قفل سراسری را می‌گرفت (یا `Mutex<Vec<String>>`). اکنون workerهای streaming در یک بافر خصوصی ۶۴ کیلوبایتی دسته می‌سازند و فقط به‌ازای هر دسته قفل می‌گیرند:

```diff
- let mut lock = writer.lock().unwrap();
- lock.write_all_with_newline(bytes).expect("mod.rs: Failed to print output");
+ // WorkerOut::Stream: batch.extend(...); if batch.len() >= WRITE_BATCH { flush_batch(...) }
```

### [PERF-02] حذف `[prefix, line, suffix].concat()` به‌ازای هر خط
تزئین اکنون مستقیماً در یک بافر scratch قابل‌استفاده‌مجدد (حالت collect) یا مستقیماً در بافر دسته (حالت stream) نوشته می‌شود — در مسیر streaming هیچ `String` میانی به‌ازای هر خط ساخته نمی‌شود و تطبیق‌ها از ابتدا تا انتها اسلایس قرضی `&[u8]` هستند.

```diff
- let line = [prefix, &line_buf[begin..i], suffix].concat();
- let line = line.as_slice();
+ out.push(scan_properties.prefix, matched, scan_properties.suffix)?;
```

### [PERF-03] جایگزینی `par_bridge()` با پردازش موازی واقعی روی اسلایس‌ها
`mmap.split(b'\n').par_bridge()` یک iterator ترتیبی را از پل عبور می‌داد. اکنون هر دو روش روی بازه‌های مجزا و منطبق بر مرز خط کار می‌کنند (پیمایش موازی indexدار `par_iter().enumerate()` / بازه‌های ایستا / صف‌کار با شمارنده‌ی اتمیک برای Split در StdThread):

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

### [PERF-04] حذف اسکن دوباره‌ی regex و کلون‌های `ScanProperties` به‌ازای هر worker
`best_match` ابتدا `is_match` و بعد `find_iter` برمی‌گرداند — خط در حالت regex دو بار اسکن می‌شد. اکنون `find_iter` تنبل مستقیماً برگردانده می‌شود (iteratorی که چیزی نمی‌دهد مثل `None` عمل می‌کند). `ScanProperties::clone` (که به‌ازای هر worker فایل را دوباره باز و کلمه‌کلیدی را کپی می‌کرد) به‌کلی حذف شد: workerها از طریق scopeهای `rayon`/`thread` به `&ScanProperties` و `&Mmap` قرض می‌گیرند.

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
- let scan_properties = scan_properties.clone();  // به ازای هر worker
+ // کلوزورها &ScanProperties قرض می‌گیرند؛ بدون clone و بدون هندل دوباره‌بازشده
```

### [PERF-05] حذف تکراریِ حفظ‌کننده‌ی ترتیب در کنار مسیر سریع بی‌ترتیب
`dedup_vec` قبلاً از `HashSet` عبور می‌کرد و بی‌قیدوشرط ترتیب ورودی را نابود می‌کرد. با `--stable --dedup` اولین وقوع هر خط به ترتیب ورودی باقی می‌ماند؛ بدون `--stable` مسیر سریع بی‌ترتیب حفظ شده است:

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

### [PERF-06] مسیر سریع ترتیبی برای فایل‌های کوچک
فایل‌های زیر `MIN_PARALLEL_SIZE` (۱ مگابایت) روی نخ جاری اسکن می‌شوند و هزینه‌ی spawn و هماهنگی workerها پرداخت نمی‌شود؛ یک بازه‌ی محاسبه‌شده‌ی واحد هم بدون spawn نخ، ترتیبی اجرا می‌شود.

```diff
+ pub const MIN_PARALLEL_SIZE: u64 = 1024 * 1024;
+ Some(len) if len < MIN_PARALLEL_SIZE => Ok(ParallelPlan::Sequential),
```

---

## ۴. معماری، چندسکویی و CI/CD

### [ARCH-01 / OS-04] پاکسازی trait ورودی `Input`
متدهای پیش‌فرضِ حاوی `unimplemented!()` حذف شدند. این trait اکنون قابلیت‌های صریحی اعلام می‌کند که همگی `io::Result` برمی‌گردانند، قابلیت‌های پشتیبانی‌نشده `io::ErrorKind::Unsupported` می‌دهند (هرگز panik نمی‌کنند) و `fn clone(&self) -> Box<dyn Input>` که متد `Clone` استاندارد را می‌پوشاند حذف شده است:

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

### [ARCH-02] حذف فایل‌های میراثِ کامنت‌شده و مرده
`src/input/get_input.rs` (۴۴۳ خط) و `src/input/print_input.rs` (۶۰۱ خط) — به‌طور کامل کد کامنت‌شده — حذف شدند.

### [ARCH-03] اصلاح `example/src/main.rs`
این فایل به ماژول‌های ناموجود (`LitePhoton::input::print_input`، `LitePhoton::common::Method`) و `unsafe` ارجاع می‌داد. بر اساس API عمومی بازنویسی شد؛ کامپایل و اجرا می‌شود:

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

### [ARCH-04] افزودن مجموعه‌ی تست‌های یکپارچه
`tests/cli.rs` (۲۳ تست) و `tests/api.rs` (۹ تست) پوشش می‌دهند: فایل خالی، فایل کوچک، ماتریس مرزهای chunk (همه‌ی ترکیب‌های method × provider روی فایل ۲٫۴ مگابایتی با اشکال متنوع)، CRLF و regex با `$`، چندتطبیقی بودن regex، تقدم keyword+regex، حفظ ترتیب در اسکنرهای موازی، حذف تکراری stable/بی‌ترتیب، stdin لوله‌شده، `--bypass-stdin-check`، و شکست‌های فایل ناموجود / دایرکتوری / method ناشناخته / provider ناشناخته / خط بیش‌ازحد بلند / regex بزرگ، و ورودی باینری (UTF-8 با اتلاف). به‌علاوه ۳ تست واحد برای ریاضیات بازه‌های بایتی و حذف CRLF.

### [ARCH-05 / ARCH-07] پاکسازی `Cargo.toml`
اعلان `rust-version = "1.85"` (پایه‌ی edition 2024)، حذف `strum`/`strum_macros` (پس از `FromStr` دستی مرده شدند)، استفاده‌ی واقعی از `thiserror`، و نرمال‌سازی فایل به LF مطابق بقیه‌ی فایل‌های مخزن. تمایز UTF-8 و بایت هم در مستندات crate روشن شده است: اسکن بایت‌محور است (`regex::bytes`) و نتایج گردآوری‌شده با تبدیل UTF-8 با اتلاف انجام می‌شود.

```diff
+ rust-version = "1.85"
- strum = "0.28.0"
- strum_macros = "0.28.0"
```

### [CI-01 تا CI-04 / OS-02] بازنویسی GitHub Actions
- جایگزینی `actions/create-release@v1` و `actions/upload-release-asset@v1` منسوخ‌شده با `softprops/action-gh-release@v2` ([CI-01]).
- اجرای `fmt`، سپس `clippy -D warnings`، سپس `test` در جاب `verify` که جاب‌های release را گیت می‌کند؛ یعنی دیگر از یک بیلد شکست‌خورده release ساخته نمی‌شود ([CI-02]).
- ماتریس بیلد Linux / Windows / macOS با نام asset متناظر با هر tripple ([CI-03]).
- مجوزهای حداقلی: سطح بالا `contents: read`؛ فقط جاب‌های `version` و `release` مجوز `contents: write` دارند؛ `packages: write` بی‌استفاده حذف شد ([CI-04]).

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
+   contents: read        # سطح بالا
+   # فقط جاب‌های version/release: contents: write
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

## خلاصه‌ی گزارش راستی‌آزمایی

```
$ cargo clippy --all-targets -- -D warnings
    Finished `dev` profile ... (0 warnings)

$ cargo fmt --all --check
    (بدون ایراد)

$ cargo test --all-targets
running 3 tests ... test result: ok. 3 passed; 0 failed
running 9 tests ... test result: ok. 9 passed; 0 failed
running 23 tests ... test result: ok. 23 passed; 0 failed

$ cargo build --release
    Finished `release` profile [optimized] (panic=abort, lto=fat)

$ cd example && cargo check && cargo run
    Finished ... Some(["this is a test line", "test again"])
```

تست‌های دودی دستی (باینری release): اسکن صحیح `/proc/version` از هر دو مسیر موازی و ترتیبی؛ اسکن یکسان فایل ۵۵ مگابایتی توسط `split` (rayon) و `chunk` (stdthread) در حدود ۵۰ میلی‌ثانیه؛ مدیریت صحیح فایل تک‌خطی ۱۷ مگابایتی از مسیر mmap (محدودیت ۱۶ مگابایتی فقط بر مسیر streaming اعمال می‌شود که طراحی عمدی است)؛ و حفظ ترتیب در حذف تکراریِ stdin لوله‌شده.

---

# به‌روزرسانی بهینه‌سازی — حذف تکراری شتاب‌یافته‌ی سخت‌افزاری، دسته‌بندی L2 و madvise

سه بهینه‌سازی سطح پایین در خط لوله‌ی حذف تکراری، دسته‌بندی خروجی workerها و لایه‌ی نگاشت حافظه. راستی‌آزمایی: `cargo fmt --all --check`، `cargo clippy --all-targets -- -D warnings` و `cargo build --release` همه بدون خطا؛ `cargo check` برای سه هدف `x86_64-unknown-linux-gnu`، `x86_64-pc-windows-msvc` و `aarch64-apple-darwin` موفق است.

اثر اندازه‌گیری‌شده (باینری release، فایل ۱۹٫۲ مگابایتی با ۶۰۰ هزار خط و حدود ۵ هزار مقدار یکتا، با `--dedup`): **۹۹ میلی‌ثانیه → ۲۰ میلی‌ثانیه (تقریباً ۵ برابر سریع‌تر)** نسبت به بیلد قبلی؛ اسکن streaming با کلمه‌کلیدی بدون تغییر است (۱۲ میلی‌ثانیه در هر دو).

## [OPT-1] حذف تکراریِ صفر-رشته‌ایِ شتاب‌یافته با سخت‌افزار (`gxhash` + مجموعه‌ی هویتی u64)

کتابخانه‌ی `gxhash` نسخه‌ی ۳٫۵ (AES-NI روی x86_64 و افزونه‌های رمزنگاری ARM روی aarch64) جایگزین SipHash-روی-`String` در خط لوله‌ی حذف تکراری شد. حذف تکراری اکنون روی **بایت‌های خامِ خط تزئین‌شده** از طریق مجموعه‌ی هویتی `HashSet<u64, BuildHasherDefault<IdentityHasher>>` انجام می‌شود؛ بنابراین یک خط تکراری **قبل از هر تخصیص heap** کنار گذاشته می‌شود — در حالت collect دیگر هیچ `String` (و حتی هیچ `Vec` بایتی) برای خط تکراری تخصیص داده نمی‌شود.

از آنجا که الگوریتم gxhash بر پایه‌ی راندهای AES است، این crate ویژگی‌های هدف `aes` را الزامی می‌کند؛ فایل `.cargo/config.toml` این ویژگی‌ها را برای هر معماری و برای همه‌ی فراخوانی‌های cargo فعال می‌کند (از جمله CI و `example/` که از طریق پیمایش پوشه‌های والد، پیکربندی ریشه را به ارث می‌برد).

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

`BuildHasher` هویتی مقدار `gxhash64` را مستقیم ذخیره می‌کند (عبور مستقیم در `write_u64`) و از هش دوباره‌ی هش جلوگیری می‌کند.

حذف تکراری در زمان انتشار در sink خروجی worker — بررسی هش روی بافر scratch قابل‌استفاده‌مجدد، **قبل از هر تخصیص به‌ازای هر خط**:

```diff
  // src/scan/mod.rs — WorkerOut::push، شاخه‌ی Collect
- results.push(String::from_utf8_lossy(scratch).into_owned());
+ if seen
+     .as_mut()
+     .is_some_and(|seen| !seen.insert(gxhash::gxhash64(scratch, 0)))
+ {
+     return Ok(());
+ }
+ lines.push(scratch.clone());
```

حالت stream هم روی اسلایس‌های بایتی پیوسته حذف تکراری می‌کند (توسط اسکنر ترتیبی استفاده می‌شود؛ بنابراین `--dedup` روی stdin/فایل‌های کوچک خطوط یکتا را مستقیم و بدون بافرکردن همه‌چیز می‌نویسد):

```diff
  // src/scan/mod.rs — WorkerOut::push، شاخه‌ی Stream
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

حالت collect اکنون خطوط را به‌صورت بایت خام نگه می‌دارد (`RangeLines = Vec<Vec<u8>>`) و تبدیل نهایی به `String` فقط یک‌بار در `finalize` و فقط برای خطوطی انجام می‌شود که از گذر حذف تکراریِ بین-worker جانبه در بدر بروند:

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

حفظ دقت معنایی (C2):
- `--stable --dedup`: مجموعه‌های هویتیِ به‌ازای هر worker/بازه، تکراری‌های درون-بازه‌ای را در زمان انتشار حذف می‌کنند (قبل از تخصیص)؛ سپس ادغام مرتب‌شده تابع `filter_seen` را اجرا می‌کند که **اولین وقوع را به ترتیب قطعی ورودی** نگه می‌دارد. اثبات هم‌ارزی: اولین وقوع هر خط در ترتیب ادغام‌شده از هر دو مرحله جانبه در بدر می‌شود و هر کپی بعدی یا پیش‌تر حذف شده یا توسط فیلتر حذف می‌شود.
- `--dedup` (سریع، بی‌ترتیب): همان فیلتر؛ ترتیب قبلاً هم مشخص نبود (پیمایش تصادفی `HashSet`)، اکنون قطعی است.

مصالحه‌ی مستندشده: حذف تکراری اکنون روی هش‌های ۶۴ بیتی است؛ دو خط متمایز با مقدار `gxhash64` برابر به‌اشتباه ادغام می‌شوند — احتمالش حدود n²/2^65 در هر اجراست که هزینه‌ی استاندارد مجموعه‌ی هویتی u64 است. همه‌ی خروجی‌ها در مقایسه با بیلد قبلی بایت‌به‌بایت یکسان بودند (حذف تکراری stable بدون تفاوت؛ حذف تکراری بی‌ترتیب از نظر مجموعه برابر).

## [OPT-2] دسته‌بندی خروجی worker هم‌تراز با کش L2 (بافر ۲۵۶ کیلوبایتی)

`WRITE_BATCH` از ۶۴ کیلوبایت به ۲۶۲_۱۴۴ بایت افزایش یافت و یک‌بار به‌ازای هر worker از پیش تخصیص داده می‌شود؛ تصمیم flush اکنون **قبل از** افزودن هر خط گرفته می‌شود تا دسته هرگز وسط یک خط از ظرفیت عبور نکند و `flush_batch` با `clear()` ظرفیت را آزاد نمی‌کند. تزئین خطوط با کپی مستقیم اسلایس‌ها (`extend_from_slice` + `push(b'\n')`) انجام می‌شود — بدون `String`/`Vec` میانی برای خط.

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

## [OPT-3] راهنماهای نگاشت حافظه‌ی هسته (madvise ترتیبی + صفحات حجیم شفاف)

هر دو راهنما بلافاصله پس از نگاشت در `FileInput::mmap` اعمال می‌شوند و هر دو «تلاش معقول» هستند (`let _ = ...`) تا سیستم‌فایل‌های مجازی یا مونت‌های بدون پشتیبانی هرگز اسکن را شکست ندهند. `Advice::Sequential` خواندن پیش‌دسته‌ی هسته را برای الگوی دسترسی خط‌به‌خط حداکثر می‌کند و `Advice::HugePage` (MADV_HUGEPAGE) روی لینوکس صفحات حجیم شفاف ۲ مگابایتی را برای کاهش TLB miss پیشنهاد می‌دهد. چون `memmap2::Advice` و `Mmap::advise` در کتابخانه با `#[cfg(unix)]` گیت شده‌اند، راهنمای ترتیبی در گیت unix و راهنمای hugepage در گیت لینوکس قرار گرفت؛ ویندوز و macOS بدون خطا کامپایل می‌شوند (با `cargo check --target x86_64-pc-windows-msvc` و `--target aarch64-apple-darwin` راستی‌آزمایی شد).

```diff
  // src/input.rs — FileInput::mmap (کامنت SAFETY بدون تغییر)
- unsafe { Mmap::map(&self.file) }
+ let mmap = unsafe { Mmap::map(&self.file)? };
+ #[cfg(unix)]
+ let _ = mmap.advise(memmap2::Advice::Sequential);
+ #[cfg(target_os = "linux")]
+ let _ = mmap.advise(memmap2::Advice::HugePage);
+ Ok(mmap)
```

## گزارش راستی‌آزمایی (این به‌روزرسانی)

```
$ cargo fmt --all --check                     → بدون ایراد
$ cargo clippy --all-targets -- -D warnings   → صفر هشدار
$ cargo build --release                       → موفق
$ cargo check --target x86_64-pc-windows-msvc → موفق
$ cargo check --target aarch64-apple-darwin   → موفق

مقایسه‌ی رفتاری با باینری release قبلی:
  --dedup (stable)            → خروجی بایت‌به‌بایت یکسان (diff بدون تفاوت)
  --dedup --stable=false      → خروجی برابر از نظر مجموعه
  -k / regex با CRLF / prefix+suffix / stdin → یکسان
  ماتریس split|chunk × rayon|stdthread (فایل ۲٫۳ مگابایتی با اشکال متنوع) → همه‌ی md5 یکسان
  ماتریس حذف تکراری stable در برابر ترتیبی → همه‌ی md5 یکسان

زمان‌سنجی (۱۹٫۲ مگابایت، ۶۰۰ هزار خط، حدود ۵ هزار مقدار یکتا، --dedup): پایه ۹۹ ms → بهینه ۲۰ ms (تقریباً ۵ برابر)
زمان‌سنجی (اسکن streaming با کلمه‌کلیدی، ۱۹٫۲ مگابایت): ۱۲ ms → ۱۲ ms (بدون پس‌رفت)
```
