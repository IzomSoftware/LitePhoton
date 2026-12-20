mod argument_parser;
pub mod input;
mod logger;
pub mod matching;
pub mod scan;
pub mod utils;
use crate::{
    argument_parser::ARGUMENTS,
    input::{InputBuilder, InputType},
    matching::Matcher,
    scan::{ConcurrencyMethod, ConcurrencyProvider, ScanMethod, ScanProperties, ScannerBuilder},
};
use log::{error, info};
use std::{path::PathBuf, str::FromStr};

fn main() {
    let args = &*ARGUMENTS;

    logger::setup_logger(args.debug).expect("Cannot setup logger");

    info!("Starting up LitePhoton with this environment: {:?}", args);

    let is_tty = !std::io::IsTerminal::is_terminal(&std::io::stdin()) && !args.bypass_stdin_check;
    let (method, input) = if args.file.iter().any(|f| !f.is_empty()) {
        let mut inputs = vec![];
        for file in &args.file {
            if file.is_empty() {
                continue;
            }
            match std::fs::metadata(file) {
                Err(e) => {
                    panic!("main.rs: {e}")
                }
                Ok(m) if m.is_dir() => {
                    panic!("main.rs: File is a directory")
                }
                Ok(_) => {
                    if let Err(e) = std::fs::File::open(file) {
                        panic!("main.rs: {e}")
                    }
                }
            }
            inputs.push(InputBuilder::new(InputType::File(PathBuf::from(file))));
        }
        (
            ConcurrencyMethod::from_str(&args.method).expect("main.rs: Unexpected method"),
            inputs,
        )
    } else if is_tty {
        (
            ConcurrencyMethod::None,
            vec![InputBuilder::new(InputType::Stdin)],
        )
    } else {
        panic!("main.rs: No input file given")
    };
    let provider =
        ConcurrencyProvider::from_str(&args.provider).expect("main.rs: Unexpected provider");

    for input in input {
        ScannerBuilder::new(ScanMethod::new(method.clone(), provider.clone())).scan(
            ScanProperties {
                get: false,
                input,
                matcher: Matcher::Keyword(args.keyword.as_bytes().to_vec()),
                prefix: args.prefix.as_bytes(),
                suffix: args.suffix.as_bytes(),
                dedup: args.dedup,
            },
        );
    }
}
