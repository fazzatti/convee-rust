use super::*;

#[test]
fn file_reads_are_bounded_even_when_size_is_unknown() {
    let bytes = read_source(&mut std::io::repeat(7), 30).unwrap();
    assert_eq!(bytes.as_ref(), [7; 31]);
    assert_eq!(
        read_source(&mut &b"ok"[..], usize::MAX).unwrap().as_ref(),
        b"ok"
    );
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("I/O failure"))
        }
    }
    assert_eq!(read_source(&mut Broken, 10).unwrap_err().code, "WASM_LOAD");
}
