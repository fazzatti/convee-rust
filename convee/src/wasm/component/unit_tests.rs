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

#[test]
fn asset_text_accepts_the_canonical_spelling_of_every_byte() {
    for value in 0..=u8::MAX {
        let text = format!("{value:02x}").repeat(32);
        let binding = Component::bytes(&[][..]).sha256_hex(&text).unwrap();
        assert_eq!(binding.digest, Some([value; 32]));
    }

    for high in 0..=u8::MAX {
        for low in 0..=u8::MAX {
            let bytes = [high, low];
            let expected = std::str::from_utf8(&bytes)
                .ok()
                .and_then(|s| u8::from_str_radix(s, 16).ok())
                .filter(|v| format!("{v:02x}").as_bytes() == bytes);
            assert_eq!(crate::core::hex_pair(high, low), expected);
        }
    }
}
