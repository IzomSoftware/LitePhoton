use std::fs;
use std::path::{Path, PathBuf};

use LitePhoton::error::ScanError;
use LitePhoton::input::{Input, InputBuilder, InputType};
use LitePhoton::matching::Matcher;
use LitePhoton::scan::{
    ConcurrencyMethod, ConcurrencyProvider, ScanMethod, ScanProperties, ScannerBuilder,
};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("litephoton-api-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_file(dir: &Path, name: &str, contents: &[u8]) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, contents).unwrap();
    path
}

fn collect(
    input: Box<dyn Input>,
    matcher: Matcher,
    method: ConcurrencyMethod,
    dedup: bool,
) -> Vec<String> {
    ScannerBuilder::new(ScanMethod::new(method, ConcurrencyProvider::Rayon))
        .scan(ScanProperties {
            input,
            matcher,
            prefix: b"",
            suffix: b"",
            get: true,
            stable: true,
            dedup,
        })
        .unwrap()
        .expect("get: true must collect results")
}

#[test]
fn get_mode_collects_decorated_lines() {
    let dir = temp_dir("collect");
    let file = write_file(&dir, "input.txt", b"alpha\nbeta\n");
    let input = InputBuilder::new(InputType::File(file)).unwrap();
    let results = collect(
        input,
        Matcher::new(b"alp", "").unwrap(),
        ConcurrencyMethod::None,
        false,
    );
    assert_eq!(results, vec!["alpha"]);
}

#[test]
fn empty_file_collects_no_results() {
    let dir = temp_dir("empty");
    let file = write_file(&dir, "input.txt", b"");
    for method in [
        ConcurrencyMethod::None,
        ConcurrencyMethod::Split,
        ConcurrencyMethod::Chunk,
    ] {
        let input = InputBuilder::new(InputType::File(file.clone())).unwrap();
        let results = collect(input, Matcher::new(b"", "").unwrap(), method, false);
        assert!(
            results.is_empty(),
            "method {method:?} collected {:?}",
            results
        );
    }
}

#[test]
fn stable_dedup_preserves_first_occurrence_order() {
    let dir = temp_dir("dedup");
    let file = write_file(&dir, "input.txt", b"b\na\nb\nc\na\n");
    let input = InputBuilder::new(InputType::File(file)).unwrap();
    let results = collect(
        input,
        Matcher::new(b"", "").unwrap(),
        ConcurrencyMethod::None,
        true,
    );
    assert_eq!(results, vec!["b", "a", "c"]);
}

#[test]
fn parallel_stable_collection_matches_sequential_order() {
    let dir = temp_dir("parallel-stable");
    let path = dir.join("input.txt");
    let mut body = String::with_capacity(2 * 1024 * 1024);
    for i in 0..40_000usize {
        match i % 5 {
            0 => body.push_str(&format!("keep-{i:06}-padding-padding-padding-padding\n")),
            _ => body.push_str(&format!("drop-{i:06}-padding-padding-padding-padding\n")),
        }
    }
    fs::write(&path, body.as_bytes()).unwrap();

    let expected = collect(
        InputBuilder::new(InputType::File(path.clone())).unwrap(),
        Matcher::new(b"keep", "").unwrap(),
        ConcurrencyMethod::None,
        false,
    );
    assert_eq!(expected.len(), 8_000);

    for method in [ConcurrencyMethod::Split, ConcurrencyMethod::Chunk] {
        for provider in [ConcurrencyProvider::Rayon, ConcurrencyProvider::StdThread] {
            let results = ScannerBuilder::new(ScanMethod::new(method, provider))
                .scan(ScanProperties {
                    input: InputBuilder::new(InputType::File(path.clone())).unwrap(),
                    matcher: Matcher::new(b"keep", "").unwrap(),
                    prefix: b"",
                    suffix: b"",
                    get: true,
                    stable: true,
                    dedup: false,
                })
                .unwrap()
                .unwrap();
            assert_eq!(
                results, expected,
                "method {method:?} provider {provider:?} diverged from sequential order"
            );
        }
    }
}

#[test]
fn binary_input_is_lossily_converted() {
    let dir = temp_dir("binary");
    let file = write_file(&dir, "input.bin", b"ok\xff\nfine\n");
    let input = InputBuilder::new(InputType::File(file)).unwrap();
    let results = collect(
        input,
        Matcher::new(b"ok", "").unwrap(),
        ConcurrencyMethod::None,
        false,
    );
    assert_eq!(results, vec!["ok\u{FFFD}"]);
}

#[test]
fn invalid_regex_is_reported_with_its_pattern() {
    let error = Matcher::new(b"", "a(").unwrap_err();
    assert!(error.to_string().contains("a("), "error: {error}");
}

#[test]
fn oversized_regex_compilation_is_rejected() {
    let error = Matcher::new(b"", "(?:a{10000}){10000}").unwrap_err();
    assert!(matches!(error, ScanError::Regex { .. }), "error: {error}");
}

#[test]
fn input_builder_validates_files_on_open() {
    let dir = temp_dir("builder");
    let result = InputBuilder::new(InputType::File(dir.join("absent.txt")));
    assert!(result.is_err());

    let result = InputBuilder::new(InputType::File(dir.clone()));
    let error = match result {
        Err(error) => error.to_string(),
        Ok(_) => panic!("a directory must be rejected"),
    };
    assert!(error.contains("not a regular file"), "error: {error}");

    let stdin = InputBuilder::new(InputType::Stdin).unwrap();
    assert_eq!(stdin.size().unwrap(), None);
}

#[test]
fn file_input_reports_its_size() {
    let dir = temp_dir("size");
    let file = write_file(&dir, "input.txt", b"alpha\n");
    let input = InputBuilder::new(InputType::File(file.clone())).unwrap();
    assert_eq!(input.size().unwrap(), Some(6));

    let empty = write_file(&dir, "empty.txt", b"");
    let input = InputBuilder::new(InputType::File(empty)).unwrap();
    assert_eq!(input.size().unwrap(), Some(0));
}
