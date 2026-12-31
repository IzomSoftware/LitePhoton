pub fn create_line_buf() -> Vec<u8> {
    Vec::with_capacity(4 * 1024)
}
pub fn create_read_buf() -> [u8; 256 * 1024] {
    [0u8; 256 * 1024]
}
