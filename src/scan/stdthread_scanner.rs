use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use crate::error::ScanError;
use crate::scan::{
    ConcurrencyMethod, ParallelPlan, RangeLines, ScanErrorSlot, ScanProperties, Scanner, WorkerOut,
    finalize, plan_parallel, scan_mmap_range, scan_sequential,
};
use crate::utils::stdout_util::create_stdout_buf_write;

pub struct StdThreadScanner {
    pub method: ConcurrencyMethod,
}

impl Scanner for StdThreadScanner {
    fn scan(&self, scan_properties: ScanProperties) -> Result<Option<Vec<String>>, ScanError> {
        match self.method {
            // A directly constructed scanner with the sequential method still
            // behaves like NoneScanner instead of panicking.
            ConcurrencyMethod::None => scan_sequential(&scan_properties),
            ConcurrencyMethod::Chunk => {
                let workers = thread::available_parallelism().map_or(1, |n| n.get());
                match plan_parallel(&*scan_properties.input, self.method, workers)? {
                    ParallelPlan::Sequential => scan_sequential(&scan_properties),
                    ParallelPlan::Mapped { mmap, ranges } => {
                        self.scan_static(&mmap, &scan_properties, &ranges)
                    }
                }
            }
            ConcurrencyMethod::Split => {
                let workers = thread::available_parallelism().map_or(1, |n| n.get());
                match plan_parallel(&*scan_properties.input, self.method, workers)? {
                    ParallelPlan::Sequential => scan_sequential(&scan_properties),
                    ParallelPlan::Mapped { mmap, ranges } => {
                        self.scan_dynamic(&mmap, &scan_properties, &ranges, workers)
                    }
                }
            }
        }
    }
}

impl StdThreadScanner {
    /// Chunk: one static range per worker thread; results merge in range
    /// order, which is also input order.
    fn scan_static(
        &self,
        data: &[u8],
        scan_properties: &ScanProperties,
        ranges: &[(usize, usize)],
    ) -> Result<Option<Vec<String>>, ScanError> {
        if scan_properties.get || scan_properties.dedup || scan_properties.stable {
            let writer =
                (!scan_properties.get).then(|| Arc::new(Mutex::new(create_stdout_buf_write())));
            let slots: Arc<Mutex<Vec<Option<RangeLines>>>> =
                Arc::new(Mutex::new((0..ranges.len()).map(|_| None).collect()));
            let errors = ScanErrorSlot::default();
            thread::scope(|scope| {
                let errors = &errors;
                for (id, &range) in ranges.iter().enumerate() {
                    let slots = Arc::clone(&slots);
                    scope.spawn(move || {
                        let mut out = WorkerOut::collect(scan_properties.dedup);
                        if let Err(err) = scan_mmap_range(data, scan_properties, range, &mut out) {
                            errors.store(err);
                            return;
                        }
                        slots.lock().unwrap_or_else(PoisonError::into_inner)[id] =
                            Some(out.into_lines());
                    });
                }
            });
            errors.check()?;
            let mut slots = slots.lock().unwrap_or_else(PoisonError::into_inner);
            let lines = std::mem::take(&mut *slots)
                .into_iter()
                .flatten()
                .flatten()
                .collect();
            finalize(scan_properties, lines, writer.as_deref())
        } else {
            let writer = Arc::new(Mutex::new(create_stdout_buf_write()));
            let errors = ScanErrorSlot::default();
            thread::scope(|scope| {
                let errors = &errors;
                for &range in ranges {
                    let writer = Arc::clone(&writer);
                    scope.spawn(move || {
                        let mut out = WorkerOut::stream(Arc::clone(&writer), false);
                        if let Err(err) = scan_mmap_range(data, scan_properties, range, &mut out) {
                            errors.store(err);
                        }
                        if let Err(err) = out.finish() {
                            errors.store(err);
                        }
                    });
                }
            });
            errors.check()?;
            Ok(None)
        }
    }

    /// Split: workers pull fine-grained ranges from an atomic cursor so a
    /// slow line in one range does not idle the pool. Order-preserving runs
    /// tag results with their range index and merge afterwards.
    fn scan_dynamic(
        &self,
        data: &[u8],
        scan_properties: &ScanProperties,
        ranges: &[(usize, usize)],
        workers: usize,
    ) -> Result<Option<Vec<String>>, ScanError> {
        let next = AtomicUsize::new(0);
        if scan_properties.get || scan_properties.dedup || scan_properties.stable {
            let writer =
                (!scan_properties.get).then(|| Arc::new(Mutex::new(create_stdout_buf_write())));
            let collected: Mutex<Vec<(usize, RangeLines)>> = Mutex::new(Vec::new());
            let errors = ScanErrorSlot::default();
            thread::scope(|scope| {
                let next = &next;
                let errors = &errors;
                let collected = &collected;
                for _ in 0..workers {
                    scope.spawn(|| {
                        let mut local: Vec<(usize, RangeLines)> = Vec::new();
                        loop {
                            let index = next.fetch_add(1, Ordering::Relaxed);
                            if index >= ranges.len() {
                                break;
                            }
                            let mut out = WorkerOut::collect(scan_properties.dedup);
                            if let Err(err) =
                                scan_mmap_range(data, scan_properties, ranges[index], &mut out)
                            {
                                errors.store(err);
                                return;
                            }
                            local.push((index, out.into_lines()));
                        }
                        if !local.is_empty() {
                            collected
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .append(&mut local);
                        }
                    });
                }
            });
            errors.check()?;
            let mut merged: Vec<RangeLines> = (0..ranges.len()).map(|_| Vec::new()).collect();
            for (index, lines) in collected
                .into_inner()
                .unwrap_or_else(PoisonError::into_inner)
            {
                merged[index] = lines;
            }
            let lines = merged.into_iter().flatten().collect();
            finalize(scan_properties, lines, writer.as_deref())
        } else {
            let writer = Arc::new(Mutex::new(create_stdout_buf_write()));
            let errors = ScanErrorSlot::default();
            thread::scope(|scope| {
                let next = &next;
                let errors = &errors;
                for _ in 0..workers {
                    let writer = Arc::clone(&writer);
                    scope.spawn(move || {
                        let mut out = WorkerOut::stream(Arc::clone(&writer), false);
                        loop {
                            let index = next.fetch_add(1, Ordering::Relaxed);
                            if index >= ranges.len() {
                                break;
                            }
                            if let Err(err) =
                                scan_mmap_range(data, scan_properties, ranges[index], &mut out)
                            {
                                errors.store(err);
                                return;
                            }
                        }
                        if let Err(err) = out.finish() {
                            errors.store(err);
                        }
                    });
                }
            });
            errors.check()?;
            Ok(None)
        }
    }
}
