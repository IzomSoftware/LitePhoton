use std::io;
use std::sync::{Arc, Mutex};

use rayon::iter::{IndexedParallelIterator, IntoParallelRefIterator, ParallelIterator};

use crate::error::ScanError;
use crate::scan::{
    ConcurrencyMethod, ParallelPlan, RangeLines, ScanProperties, Scanner, WorkerOut, finalize,
    plan_parallel, scan_mmap_range, scan_sequential,
};
use crate::utils::stdout_util::create_stdout_buf_write;

pub struct RayonScanner {
    pub method: ConcurrencyMethod,
}

impl Scanner for RayonScanner {
    fn scan(&self, scan_properties: ScanProperties) -> Result<Option<Vec<String>>, ScanError> {
        match self.method {
            // A directly constructed scanner with the sequential method still
            // behaves like NoneScanner instead of panicking.
            ConcurrencyMethod::None => scan_sequential(&scan_properties),
            ConcurrencyMethod::Split | ConcurrencyMethod::Chunk => {
                let workers = rayon::current_num_threads().max(1);
                match plan_parallel(&*scan_properties.input, self.method, workers)? {
                    ParallelPlan::Sequential => scan_sequential(&scan_properties),
                    ParallelPlan::Mapped { mmap, ranges } => {
                        self.scan_ranges(&mmap, &scan_properties, &ranges)
                    }
                }
            }
        }
    }
}

impl RayonScanner {
    fn scan_ranges(
        &self,
        data: &[u8],
        scan_properties: &ScanProperties,
        ranges: &[(usize, usize)],
    ) -> Result<Option<Vec<String>>, ScanError> {
        if scan_properties.get || scan_properties.dedup || scan_properties.stable {
            // Indexed parallel collect keeps range order, which is what
            // `stable` needs; dedup and the final write happen in `finalize`.
            let writer =
                (!scan_properties.get).then(|| Arc::new(Mutex::new(create_stdout_buf_write())));
            let collected: Vec<RangeLines> = ranges
                .par_iter()
                .enumerate()
                .map(|(_, &range)| {
                    let mut out = WorkerOut::collect(scan_properties.dedup);
                    scan_mmap_range(data, scan_properties, range, &mut out)?;
                    Ok(out.into_lines())
                })
                .collect::<Result<_, io::Error>>()?;
            let lines = collected.into_iter().flatten().collect();
            finalize(scan_properties, lines, writer.as_deref())
        } else {
            let writer = Arc::new(Mutex::new(create_stdout_buf_write()));
            ranges
                .par_iter()
                .try_for_each(|&range| {
                    let mut out = WorkerOut::stream(Arc::clone(&writer), false);
                    scan_mmap_range(data, scan_properties, range, &mut out)?;
                    out.finish()
                })
                .map_err(ScanError::from)?;
            Ok(None)
        }
    }
}
