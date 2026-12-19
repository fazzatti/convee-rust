use super::*;

#[tokio::test]
async fn a_missed_cache_hit_is_rechecked_before_another_preparation() {
    use futures::FutureExt;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let gate = barrier.clone();
    let module = crate::wasm(Component::loader(move || {
        match count.fetch_add(1, Ordering::SeqCst) {
            0 => return Err(Fault::new("WASM_LOAD", "retry")),
            1 => {
                gate.wait();
                gate.wait();
            }
            _ => panic!("prepared code was discarded"),
        }
        Ok(b"(component)".to_vec())
    }));
    assert_eq!(module.preload().await.unwrap_err().code, "WASM_LOAD");
    let delayed = module.code.prepare_shared();
    let other = module.clone();
    let first = std::thread::spawn(move || other.preload().now_or_never().unwrap());
    barrier.wait();
    let mut overlapping = Box::pin(module.preload());
    let shared = futures::poll!(&mut overlapping);
    barrier.wait();
    first.join().unwrap().unwrap();
    assert!(shared.is_pending());
    overlapping.await.unwrap();
    // A caller delayed before acquiring the mutex observes the published module.
    delayed.await.unwrap();
    module.preload().await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn preparation_borrows_static_bytes_and_moves_loaded_buffers() {
    let shared: Arc<[u8]> = Arc::from([3u8; 32]);
    let component = Component::bytes(shared.clone());
    let read = component.source.read(32).unwrap();
    assert!(matches!(read, Cow::Borrowed(_)));
    assert_eq!(read.as_ptr(), shared.as_ptr());

    let bytes = vec![4u8; 65536];
    let ptr = bytes.as_ptr();
    let once = std::sync::Mutex::new(Some(bytes));
    let component = Component::loader(move || Ok(once.lock().unwrap().take().unwrap()));
    let read = component.source.read(65536).unwrap();
    assert!(matches!(read, Cow::Owned(_)));
    assert_eq!(read.as_ptr(), ptr);
}

#[test]
fn file_reads_are_bounded_even_when_size_is_unknown() {
    let bytes = read_source(&mut std::io::repeat(7), 30).unwrap();
    assert_eq!(bytes, [7; 31]);
    assert_eq!(read_source(&mut &b"ok"[..], usize::MAX).unwrap(), b"ok");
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
