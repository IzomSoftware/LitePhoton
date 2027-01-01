use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};

use memmap2::Mmap;

/// Source of bytes for a scan. Every input can produce a buffered reader;
/// only regular files can additionally be memory-mapped. Unsupported
/// capabilities return an error instead of panicking.
pub trait Input: Send + Sync {
    /// Buffered sequential reader over the whole input.
    fn create_read_buf(&self) -> io::Result<BufReader<Box<dyn Read + Send>>>;

    /// Read-only memory map of the input. Inputs that cannot be mapped
    /// (stdin) return an error of kind [`io::ErrorKind::Unsupported`].
    fn mmap(&self) -> io::Result<Mmap>;

    /// Input size in bytes when known up front; `None` for streams such as
    /// stdin, where the length is only known once the input is drained.
    fn size(&self) -> io::Result<Option<u64>>;
}

pub enum InputType {
    Stdin,
    File(PathBuf),
}

pub struct StdinInput;

impl Input for StdinInput {
    fn create_read_buf(&self) -> io::Result<BufReader<Box<dyn Read + Send>>> {
        Ok(BufReader::with_capacity(64 * 1024, Box::new(io::stdin())))
    }

    fn mmap(&self) -> io::Result<Mmap> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "stdin cannot be memory-mapped",
        ))
    }

    fn size(&self) -> io::Result<Option<u64>> {
        Ok(None)
    }
}

/// A regular file opened once up front. Metadata, mapping and buffered reads
/// all go through this handle, so a file swapped behind its path after
/// opening cannot make validation disagree with what is actually read.
pub struct FileInput {
    file: File,
}

impl FileInput {
    /// Opens `path` and validates it on the returned handle: anything that is
    /// not a regular file (directories, devices, sockets) is rejected here,
    /// before any scanner runs.
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        Ok(FileInput { file })
    }
}

impl Input for FileInput {
    fn create_read_buf(&self) -> io::Result<BufReader<Box<dyn Read + Send>>> {
        let file = self.file.try_clone()?;
        Ok(BufReader::with_capacity(64 * 1024, Box::new(file)))
    }

    fn mmap(&self) -> io::Result<Mmap> {
        // SAFETY: FileInput::open guarantees the invariants Mmap::map relies
        // on: the handle is a regular file opened read-only, this process
        // never writes to it, and validation happened on this same handle.
        // The mapping is only invalidated by an external truncation, which is
        // inherent to mmap; zero-length and special files fail here and
        // callers fall back to buffered reading.
        let mmap = unsafe { Mmap::map(&self.file)? };
        #[cfg(unix)]
        let _ = mmap.advise(memmap2::Advice::Sequential);
        #[cfg(target_os = "linux")]
        let _ = mmap.advise(memmap2::Advice::HugePage);
        Ok(mmap)
    }

    fn size(&self) -> io::Result<Option<u64>> {
        Ok(Some(self.file.metadata()?.len()))
    }
}

pub struct InputBuilder;

impl InputBuilder {
    /// Opens the input eagerly so validation happens before any scan starts.
    #[allow(clippy::new_ret_no_self)]
    pub fn new(input_type: InputType) -> io::Result<Box<dyn Input>> {
        match input_type {
            InputType::Stdin => Ok(Box::new(StdinInput)),
            InputType::File(path) => Ok(Box::new(FileInput::open(&path)?)),
        }
    }
}
