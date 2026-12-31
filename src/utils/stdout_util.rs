use std::io::{self, BufWriter, Stdout};

use crate::utils::write_util::create_buf_write;

pub fn create_stdout_buf_write() -> BufWriter<Stdout> {
    create_buf_write(io::stdout())
}
