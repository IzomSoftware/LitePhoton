use std::io::{BufWriter, Write};

pub fn create_buf_write<W>(inner: W) -> BufWriter<W>
where
    W: Sized + Write,
{
    BufWriter::with_capacity(64 * 1024, inner)
}
