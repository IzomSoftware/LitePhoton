use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("litephoton-cli-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_file(dir: &Path, name: &str, contents: &[u8]) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, contents).unwrap();
    path
}

fn run_detached(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_LitePhoton"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap()
}

fn run_with_stdin(args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_LitePhoton"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input).unwrap();
    drop(stdin);
    child.wait_with_output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "command failed: {} stderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn prints_all_lines_without_a_filter() {
    let dir = temp_dir("no-filter");
    let file = write_file(&dir, "input.txt", b"alpha\nbeta\ngamma\n");
    let output = run_detached(&["-f", file.to_str().unwrap()]);
    assert_success(&output);
    assert_eq!(stdout(&output), "alpha\nbeta\ngamma\n");
}

#[test]
fn keyword_filters_lines() {
    let dir = temp_dir("keyword");
    let file = write_file(&dir, "input.txt", b"alpha\nbeta\ngamma\n");
    let output = run_detached(&["-f", file.to_str().unwrap(), "-k", "am"]);
    assert_success(&output);
    assert_eq!(stdout(&output), "gamma\n");
}

#[test]
fn regex_filters_lines_and_yields_every_match() {
    let dir = temp_dir("regex");
    let file = write_file(&dir, "input.txt", b"ab12cd34ef\nno-digits\n");
    let output = run_detached(&["-f", file.to_str().unwrap(), "-r", "[0-9]+"]);
    assert_success(&output);
    assert_eq!(stdout(&output), "12\n34\n");
}

#[test]
fn keyword_and_regex_combined_give_keyword_precedence() {
    let dir = temp_dir("both");
    let file = write_file(&dir, "input.txt", b"apple pie\nbanana\napple\ncherry\n");
    let output = run_detached(&["-f", file.to_str().unwrap(), "-k", "apple", "-r", "ba.*"]);
    assert_success(&output);
    assert_eq!(stdout(&output), "apple pie\nbanana\napple\n");
}

#[test]
fn crlf_input_matches_end_anchored_regexes_without_stray_carriage_returns() {
    let dir = temp_dir("crlf");
    let file = write_file(&dir, "input.txt", b"alpha\r\nbeta\r\nx\r\n");
    let output = run_detached(&["-f", file.to_str().unwrap(), "-r", "a$"]);
    assert_success(&output);
    // Each emitted piece is the regex match itself; `$` must bind at the end
    // of the line, not after the carriage return.
    assert_eq!(stdout(&output), "a\na\n");
    assert!(!stdout(&output).contains('\r'));
}

#[test]
fn prefix_and_suffix_decorate_matches() {
    let dir = temp_dir("decorated");
    let file = write_file(&dir, "input.txt", b"alpha\nbeta\n");
    let output = run_detached(&[
        "-f",
        file.to_str().unwrap(),
        "-k",
        "bet",
        "--prefix",
        "<",
        "--suffix",
        ">",
    ]);
    assert_success(&output);
    assert_eq!(stdout(&output), "<beta>\n");
}

#[test]
fn stable_dedup_keeps_first_occurrence_order() {
    let dir = temp_dir("dedup-stable");
    let file = write_file(&dir, "input.txt", b"b\na\nb\nc\na\n");
    let output = run_detached(&["-f", file.to_str().unwrap(), "--dedup"]);
    assert_success(&output);
    assert_eq!(stdout(&output), "b\na\nc\n");
}

#[test]
fn unstable_dedup_yields_the_same_set() {
    let dir = temp_dir("dedup-fast");
    let file = write_file(&dir, "input.txt", b"b\na\nb\nc\na\n");
    let output = run_detached(&["-f", file.to_str().unwrap(), "--dedup", "--stable=false"]);
    assert_success(&output);
    let lines = stdout(&output);
    let mut lines: Vec<&str> = lines.lines().collect();
    lines.sort_unstable();
    assert_eq!(lines, ["a", "b", "c"]);
}

#[test]
fn file_without_trailing_newline_still_scans_its_last_line() {
    let dir = temp_dir("no-trailing");
    let file = write_file(&dir, "input.txt", b"alpha\nbeta");
    let output = run_detached(&["-f", file.to_str().unwrap(), "-k", "beta"]);
    assert_success(&output);
    assert_eq!(stdout(&output), "beta\n");
}

#[test]
fn multiple_files_are_scanned_in_order() {
    let dir = temp_dir("multi");
    let first = write_file(&dir, "first.txt", b"one\n");
    let second = write_file(&dir, "second.txt", b"two\n");
    let output = run_detached(&[
        "-f",
        first.to_str().unwrap(),
        "-f",
        second.to_str().unwrap(),
    ]);
    assert_success(&output);
    assert_eq!(stdout(&output), "one\ntwo\n");
}

#[test]
fn empty_file_yields_no_output_for_every_method() {
    let dir = temp_dir("empty");
    let file = write_file(&dir, "input.txt", b"");
    for method in ["simple", "none", "split", "chunk"] {
        for provider in ["rayon", "stdthread"] {
            let output = run_detached(&[
                "-f",
                file.to_str().unwrap(),
                "-m",
                method,
                "--provider",
                provider,
            ]);
            assert_success(&output);
            assert_eq!(stdout(&output), "", "method {method} provider {provider}");
        }
    }
}

/// A file above the parallel threshold with mixed line shapes: CRLF endings,
/// empty lines, duplicated lines, and keyword carriers whose lengths keep
/// chunk boundaries falling inside lines on any worker count.
fn write_matrix_file(dir: &Path) -> PathBuf {
    let path = dir.join("matrix.txt");
    let mut body = String::with_capacity(3 * 1024 * 1024);
    for i in 0..60_000usize {
        match i % 8 {
            0 => body.push_str(&format!("needle-{i:06}-padding-padding-padding\r\n")),
            1 => body.push('\n'),
            2 => body.push_str(&format!("noise-{i:06}-needle-here\n")),
            3 => body.push_str("needle-dup-shared-line\n"),
            _ => body.push_str(&format!("filler-{i:06}-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n")),
        }
    }
    fs::write(&path, body.as_bytes()).unwrap();
    path
}

#[test]
fn scanner_matrix_is_identical_across_methods_and_providers() {
    let dir = temp_dir("matrix");
    let file = write_matrix_file(&dir);
    let file = file.to_str().unwrap();

    let mut baseline = None;
    for method in ["simple", "split", "chunk"] {
        for provider in ["rayon", "stdthread"] {
            let output = run_detached(&[
                "-f",
                file,
                "-m",
                method,
                "--provider",
                provider,
                "--stable=false",
            ])
            .stdout;
            let lines = String::from_utf8_lossy(&output).into_owned();
            let sorted = {
                let mut lines: Vec<String> = lines.lines().map(str::to_owned).collect();
                lines.sort_unstable();
                lines
            };
            match &baseline {
                None => baseline = Some(sorted),
                Some(expected) => {
                    assert_eq!(&sorted, expected, "method {method} provider {provider}")
                }
            }
            assert!(
                !lines.is_empty(),
                "method {method} provider {provider} produced no output"
            );
        }
    }
}

#[test]
fn stable_scanner_matrix_preserves_sequential_order() {
    let dir = temp_dir("matrix-stable");
    let file = write_matrix_file(&dir);
    let file = file.to_str().unwrap();

    let baseline = run_detached(&["-f", file, "-m", "simple", "-k", "needle"]).stdout;
    for method in ["split", "chunk"] {
        for provider in ["rayon", "stdthread"] {
            let output = run_detached(&[
                "-f",
                file,
                "-m",
                method,
                "--provider",
                provider,
                "--stable=true",
                "-k",
                "needle",
            ]);
            assert_success(&output);
            assert_eq!(
                output.stdout, baseline,
                "method {method} provider {provider} diverged from sequential order"
            );
        }
    }
}

#[test]
fn stable_dedup_matrix_matches_sequential_dedup() {
    let dir = temp_dir("matrix-dedup");
    let file = write_matrix_file(&dir);
    let file = file.to_str().unwrap();

    let baseline = run_detached(&["-f", file, "-m", "simple", "--dedup", "--prefix", "#"]).stdout;
    assert!(!baseline.is_empty());
    for method in ["split", "chunk"] {
        for provider in ["rayon", "stdthread"] {
            let output = run_detached(&[
                "-f",
                file,
                "-m",
                method,
                "--provider",
                provider,
                "--dedup",
                "--stable=true",
                "--prefix",
                "#",
            ]);
            assert_success(&output);
            assert_eq!(
                output.stdout, baseline,
                "method {method} provider {provider} diverged on dedup"
            );
        }
    }
}

#[test]
fn piped_stdin_is_scanned() {
    let output = run_with_stdin(&["-k", "y"], b"x\ny\nz\n");
    assert_success(&output);
    assert_eq!(stdout(&output), "y\n");
}

#[test]
fn bypass_stdin_check_reads_stdin() {
    let output = run_with_stdin(&["--bypass-stdin-check"], b"hello\n");
    assert_success(&output);
    assert_eq!(stdout(&output), "hello\n");
}

#[test]
fn detached_stdin_reads_to_eof() {
    let output = run_detached(&["-k", "x"]);
    assert_success(&output);
    assert_eq!(stdout(&output), "");
}

#[test]
fn missing_file_reports_a_failure() {
    let dir = temp_dir("missing");
    let absent = dir.join("absent.txt").to_str().unwrap().to_owned();
    let output = run_detached(&["-f", &absent]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(&absent), "stderr: {stderr}");
}

#[test]
fn directory_input_is_rejected() {
    let dir = temp_dir("directory");
    let output = run_detached(&["-f", dir.to_str().unwrap()]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not a regular file"), "stderr: {stderr}");
}

#[test]
fn unknown_method_and_provider_are_rejected() {
    let dir = temp_dir("bad-args");
    let file = write_file(&dir, "input.txt", b"alpha\n");
    let file = file.to_str().unwrap();

    let output = run_detached(&["-f", file, "-m", "bogus"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown method"));

    let output = run_detached(&["-f", file, "--provider", "bogus"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown provider"));
}

#[test]
fn invalid_regex_reports_a_compilation_failure() {
    let dir = temp_dir("bad-regex");
    let file = write_file(&dir, "input.txt", b"alpha\n");
    let output = run_detached(&["-f", file.to_str().unwrap(), "-r", "a("]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("failed to compile regex"),
        "stderr: {stderr}"
    );
}

#[test]
fn oversized_regex_hits_the_size_limit() {
    let dir = temp_dir("big-regex");
    let file = write_file(&dir, "input.txt", b"alpha\n");
    let output = run_detached(&["-f", file.to_str().unwrap(), "-r", "(?:a{10000}){10000}"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("failed to compile regex"),
        "stderr: {stderr}"
    );
}

#[test]
fn oversized_streamed_line_is_rejected_instead_of_exhausting_memory() {
    let dir = temp_dir("long-line");
    let file = dir.join("long-line.txt");
    let mut handle = fs::File::create(&file).unwrap();
    let chunk = vec![b'x'; 1024 * 1024];
    for _ in 0..17 {
        handle.write_all(&chunk).unwrap();
    }
    let output = run_detached(&["-f", file.to_str().unwrap(), "-m", "simple"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("maximum buffered length"),
        "stderr: {stderr}"
    );
}
