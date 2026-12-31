use crate::error::ScanError;
use crate::scan::{ScanProperties, Scanner, scan_sequential};

pub struct NoneScanner;

impl Scanner for NoneScanner {
    fn scan(&self, scan_properties: ScanProperties) -> Result<Option<Vec<String>>, ScanError> {
        scan_sequential(&scan_properties)
    }
}
