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
