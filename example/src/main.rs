use std::error::Error;
use std::path::PathBuf;

use LitePhoton::input::{InputBuilder, InputType};
use LitePhoton::matching::Matcher;
use LitePhoton::scan::{
    ConcurrencyMethod, ConcurrencyProvider, ScanMethod, ScanProperties, ScannerBuilder,
};

fn main() -> Result<(), Box<dyn Error>> {
    let input = InputBuilder::new(InputType::File(PathBuf::from("./test_run/test.txt")))?;
    let scanner =
        ScannerBuilder::new(ScanMethod::new(ConcurrencyMethod::Split, ConcurrencyProvider::Rayon));
    let results = scanner.scan(ScanProperties {
        input,
        matcher: Matcher::new(b"test", "")?,
        prefix: b"",
        suffix: b"",
        get: true,
        stable: true,
        dedup: false,
    })?;
    println!("{results:?}");
    Ok(())
}
