mod argument_parser;
mod logger;

use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::process::ExitCode;
use std::str::FromStr;

use LitePhoton::error::ScanError;
use LitePhoton::input::{InputBuilder, InputType};
use LitePhoton::matching::Matcher;
use LitePhoton::scan::{
    ConcurrencyMethod, ConcurrencyProvider, ScanMethod, ScanProperties, ScannerBuilder,
};

use crate::argument_parser::ARGUMENTS;

fn main() -> ExitCode {
    let args = &*ARGUMENTS;

    if let Err(err) = logger::setup_logger(args.debug) {
        eprintln!("LitePhoton: cannot set up logger: {err}");
        return ExitCode::FAILURE;
    }
    log::info!("starting up LitePhoton with this environment: {args:?}");

    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("LitePhoton: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &argument_parser::Arguments) -> Result<(), ScanError> {
    let files: Vec<&str> = args
        .file
        .iter()
        .map(String::as_str)
        .filter(|file| !file.is_empty())
        .collect();

    // Stdin is always drained sequentially; file inputs honor -m/--method.
    let method = if files.is_empty() {
        log::debug!("reading stdin; method forced to sequential");
        ConcurrencyMethod::None
    } else {
        ConcurrencyMethod::from_str(&args.method)?
    };
    let provider = ConcurrencyProvider::from_str(&args.provider)?;

    let inputs = if files.is_empty() {
        let stdin_is_terminal = io::stdin().is_terminal();
        if !stdin_is_terminal || args.bypass_stdin_check {
            vec![InputBuilder::new(InputType::Stdin)?]
        } else {
            return Err(ScanError::NoInput);
        }
    } else {
        let mut inputs = Vec::with_capacity(files.len());
        for file in &files {
            inputs.push(
                InputBuilder::new(InputType::File(PathBuf::from(file)))
                    .map_err(|err| io::Error::new(err.kind(), format!("{file}: {err}")))?,
            );
        }
        inputs
    };

    let matcher = Matcher::new(args.keyword.as_bytes(), &args.regex)?;

    for input in inputs {
        ScannerBuilder::new(ScanMethod::new(method, provider)).scan(ScanProperties {
            input,
            matcher: matcher.clone(),
            prefix: args.prefix.as_bytes(),
            suffix: args.suffix.as_bytes(),
            get: false,
            stable: args.stable,
            dedup: args.dedup,
        })?;
    }
    Ok(())
}
