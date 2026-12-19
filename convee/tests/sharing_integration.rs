#![cfg(feature = "macros")]

use convee::prelude::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::SeqCst},
};

#[derive(Debug)]
struct Document {
    bytes: Vec<u8>,
    copies: Arc<AtomicUsize>,
}

impl Document {
    fn new(byte: u8) -> Self {
        Self {
            bytes: vec![byte; 65536],
            copies: Arc::default(),
        }
    }

    fn address(&self) -> usize {
        self.bytes.as_ptr() as usize
    }
}

impl Clone for Document {
    fn clone(&self) -> Self {
        self.copies.fetch_add(1, SeqCst);
        Self {
            bytes: self.bytes.clone(),
            copies: self.copies.clone(),
        }
    }
}

#[step(pass)]
fn inspect_document(doc: &Document) {
    assert_eq!(doc.bytes.len(), 65536);
}

#[step(id = "verify", pass)]
async fn verify_document(doc: &Document) -> Result<(), &'static str> {
    tokio::task::yield_now().await;
    if doc.bytes[0] == 0 {
        Err("empty")
    } else {
        Ok(())
    }
}

#[step]
fn locate(doc: &Document) -> usize {
    doc.address()
}

#[step]
fn increment_document(doc: &mut Document) {
    doc.bytes[0] += 1;
}

#[step]
fn marker(doc: &Document) -> u8 {
    doc.bytes[0]
}

#[plugin(input)]
fn observe_input(doc: &Document, c: &Context) {
    assert_eq!(
        doc.address(),
        c.current().input::<Document>().unwrap().address()
    );
}

#[plugin(output)]
fn observe_output(doc: &Document, c: &Context) {
    assert_eq!(
        doc.address(),
        c.current().output::<Document>().unwrap().address()
    );
}

#[plugin(input)]
fn validate_input(doc: &Document) -> Result<(), &'static str> {
    if doc.bytes[0] == 0 {
        Err("input")
    } else {
        Ok(())
    }
}

#[plugin(output)]
async fn validate_output(doc: &Document) -> Result<(), &'static str> {
    tokio::task::yield_now().await;
    if doc.bytes[0] == 1 {
        Err("output")
    } else {
        Ok(())
    }
}

#[pipe]
fn read_only() {
    inspect_document;
    verify_document;
    locate;
}

#[tokio::test]
async fn borrowed_nested_readers_and_gates_share_one_original_across_suspension() {
    let check = inspect_document
        .with_plugin(observe_input)
        .with_plugin(observe_output)
        .with_plugin(validate_input)
        .as_async()
        .with_plugin(validate_output);
    let flow = pipe(pipe(check)).then(read_only);
    for capture in [Capture::None, Capture::Outputs, Capture::All] {
        let ctx = Context::with_capture((), capture);
        let input = Document::new(3);
        let (address, copies) = (input.address(), input.copies.clone());
        assert_eq!(flow.run_with(&ctx, input).await.unwrap(), address);
        assert_eq!(copies.load(SeqCst), 0);
        let hook = ctx.plugin("observe_output").unwrap();
        assert_eq!(hook.input::<Document>().is_some(), capture == Capture::All);
        assert_eq!(
            hook.output::<Document>().is_some(),
            capture != Capture::None
        );
        if capture == Capture::All {
            for id in [
                flow.id(),
                inspect_document.id(),
                verify_document.id(),
                locate.id(),
            ] {
                let frame = ctx.get(&id).unwrap();
                assert_eq!(frame.input::<Document>().unwrap().address(), address);
            }
            assert!(Arc::ptr_eq(
                &ctx.output_of(&inspect_document).unwrap(),
                &ctx.output_of(&verify_document).unwrap(),
            ));
        }
    }
}

#[test]
fn a_mutable_step_detaches_exactly_when_an_earlier_snapshot_survives() {
    let edited = pipe(inspect_document).then(increment_document).then(marker);
    for (capture, expected) in [(Capture::None, 0), (Capture::Outputs, 1), (Capture::All, 1)] {
        let ctx = Context::with_capture((), capture);
        let input = Document::new(7);
        let copies = input.copies.clone();
        assert_eq!(edited.run_with(&ctx, input).unwrap(), 8);
        assert_eq!(copies.load(SeqCst), expected);
        if capture != Capture::None {
            let before = ctx.output_of(&inspect_document).unwrap();
            let after = ctx.output_of(&increment_document).unwrap();
            assert_ne!(before.address(), after.address());
            assert_eq!((before.bytes[0], after.bytes[0]), (7, 8));
        }
    }
    let input = Document::new(3);
    let address = input.address();
    let out = increment_document(input).unwrap();
    assert_eq!(
        (out.bytes[0], out.address(), out.copies.load(SeqCst)),
        (4, address, 0)
    );
}

#[plugin(input)]
fn edit_input(doc: &mut Document) {
    doc.bytes[0] += 1;
}

#[plugin(output)]
fn edit_output(doc: &mut Document) {
    doc.bytes[0] += 10;
}

#[test]
fn hook_history_owns_each_pre_edit_version_and_outer_return_is_independent() {
    let action = inspect_document
        .with_plugin(edit_input)
        .with_plugin(observe_input)
        .with_plugin(edit_output)
        .with_plugin(observe_output);
    let ctx = Context::with_capture((), Capture::All);
    let mut value = action.run_with(&ctx, Document::new(2)).unwrap();
    assert_eq!(value.bytes[0], 13);
    assert_eq!(value.copies.load(SeqCst), 3);
    value.bytes[0] = 99;
    let hook = |id: &str| ctx.plugin(id).unwrap();
    assert_eq!(hook("edit_input").input::<Document>().unwrap().bytes[0], 2);
    assert_eq!(
        hook("observe_input").input::<Document>().unwrap().bytes[0],
        3
    );
    assert_eq!(
        hook("edit_output").output::<Document>().unwrap().bytes[0],
        3
    );
    assert_eq!(
        hook("observe_output").output::<Document>().unwrap().bytes[0],
        13
    );
    let latest = ctx.previous().unwrap();
    assert_eq!(latest.input::<Document>().unwrap().bytes[0], 3);
    assert_eq!(latest.output::<Document>().unwrap().bytes[0], 13);
}

#[step(pass)]
async fn fail_edit(doc: &mut Document, c: &Context) -> Result<(), &'static str> {
    doc.bytes[0] = 255;
    tokio::task::yield_now().await;
    assert_ne!(c.current().input::<Document>().unwrap().bytes[0], 255);
    Err("failed")
}

#[plugin(error)]
fn repair_edit(cause: &'static str, input: &Document) -> Document {
    assert_eq!(cause, "failed");
    assert_eq!(input.bytes[0], 5);
    Document::new(input.bytes[0])
}

#[tokio::test]
async fn recovery_gets_effective_input_without_a_partial_async_edit() {
    let process = fail_edit
        .with_plugin(edit_input)
        .with_plugin(repair_edit)
        .with_plugin(edit_output);
    for capture in [Capture::None, Capture::Outputs, Capture::All] {
        let ctx = Context::with_capture((), capture);
        let result = process.run_with(&ctx, Document::new(4)).await.unwrap();
        assert_eq!(result.bytes[0], 15);
        if capture == Capture::All {
            let recovered = ctx.plugin("repair_edit").unwrap();
            assert_eq!(recovered.input::<Document>().unwrap().bytes[0], 5);
            assert!(ctx.previous().unwrap().error.is_some());
        }
    }
}

#[tokio::test]
async fn rejected_reader_stops_at_the_right_gate_and_runs_cleanup() {
    let cleanups = Arc::new(AtomicUsize::new(0));
    let count = cleanups.clone();
    let gated = inspect_document
        .as_async()
        .with_plugin(validate_input)
        .with_plugin(validate_output)
        .with_plugin(plugin().on_finally(move || {
            count.fetch_add(1, SeqCst);
        }));
    for (n, wanted) in [
        (0, Either::Right(Either::Left("input"))),
        (1, Either::Left("output")),
    ] {
        let err = gated(Document::new(n)).await.unwrap_err();
        assert_eq!(err.domain(), Some(&wanted));
    }
    assert!(gated(Document::new(3)).await.is_ok());
    assert_eq!(cleanups.load(SeqCst), 3);
}

#[step]
fn edit_slice(bytes: &mut [u8]) {
    bytes.reverse();
}

#[step]
#[allow(clippy::unused_unit)]
fn discard_edit(bytes: &mut [u8]) -> () {
    bytes.reverse();
}

#[step]
fn borrowed_tuple(text: &str, bytes: &[u8]) -> usize {
    text.len() + bytes.len()
}

#[step]
fn mixed_tuple(text: &str, mut bytes: Vec<u8>) -> Vec<u8> {
    bytes.extend_from_slice(text.as_bytes());
    bytes
}

#[step(pass)]
fn edit_tuple(bytes: &mut [u8], text: &str) {
    bytes[0] = text.as_bytes()[0];
}

#[test]
fn references_preserve_slice_tuple_context_and_explicit_unit_types() {
    assert_eq!(edit_slice(vec![1, 2]).unwrap(), [2, 1]);
    let _: () = discard_edit(vec![1, 2]).unwrap();
    assert_eq!(borrowed_tuple(("abc".into(), vec![1])).unwrap(), 4);
    assert_eq!(mixed_tuple(("A".into(), vec![1])).unwrap(), [1, 65]);
    let tuple = edit_tuple((vec![0], "X".into())).unwrap();
    assert_eq!(tuple, (vec![88], "X".to_string()));
}

#[tokio::test]
async fn owned_custom_sequence_entry_points_still_deliver_plain_results() {
    use convee::pipe::Execute;
    let ctx = Context::with_capture((), Capture::All);
    let single = pipe(inspect_document);
    let value = single
        .definition()
        .chain
        .sequence(ctx.clone(), Document::new(9))
        .await
        .unwrap();
    let chain = single.then(marker);
    assert_eq!(
        chain.definition().chain.sequence(ctx, value).await.unwrap(),
        9
    );
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn shared_fanout_clones_handles_and_isolates_mutating_siblings() {
    let editor = pipe(increment_document).then(marker);
    let batch = concurrent((task(locate), task(editor)))
        .split_shared(|(reader, writer), doc| {
            let job = reader.job_shared(doc);
            (job.clone(), writer.job_shared(doc), job)
        })
        .join_values();
    let ctx = Context::with_capture((), Capture::All);
    let original = Document::new(2);
    let (address, copies) = (original.address(), original.copies.clone());
    assert_eq!(
        batch.run_with(&ctx, original).await.unwrap(),
        (address, 3, address)
    );
    assert_eq!(copies.load(SeqCst), 1);
    let saved = ctx.previous().unwrap();
    assert_eq!(saved.input::<Document>().unwrap().bytes[0], 2);
}

#[cfg(all(feature = "tokio", feature = "parallel"))]
#[tokio::test]
async fn shared_native_workers_receive_one_buffer_through_both_plugin_layers() {
    let readers = worker(locate.with_plugin(observe_input))
        .count(2)
        .with_plugin(observe_input);
    let batch = parallel(readers)
        .split_shared(|w, doc| [w.job_shared(doc), w.job_shared(doc)])
        .join_values()
        .persistent(Policy::default());
    let ctx = Context::with_capture((), Capture::All);
    for n in 1..=2 {
        let original = Document::new(n);
        let (address, copies) = (original.address(), original.copies.clone());
        let result = batch.step().run_with(&ctx, original).await.unwrap();
        assert_eq!(result, [address; 2]);
        assert_eq!(copies.load(SeqCst), 0);
    }
    batch.close().await.unwrap();
}

#[tokio::test]
async fn shared_entry_handles_survive_await_and_are_reclaimed_after_the_last_reader() {
    let value = Arc::new(Document::new(7));
    let weak = Arc::downgrade(&value);
    let ctx = Context::with_capture((), Capture::All);
    let flow = pipe(inspect_document).then(verify_document);
    let shared = flow.run_shared_with(&ctx, value.clone()).await.unwrap();
    assert!(Arc::ptr_eq(&shared, &value));
    assert!(Arc::ptr_eq(&shared, &ctx.output_of(&flow).unwrap()));
    assert_eq!(shared.copies.load(SeqCst), 0);
    drop((ctx, value, shared));
    assert!(weak.upgrade().is_none());
    let err = verify_document
        .run_shared(Document::new(0))
        .await
        .unwrap_err();
    assert_eq!(err.domain(), Some(&"empty"));
}

#[test]
fn pure_edit_gates_mutate_in_place_until_a_version_is_observable() {
    let reader = marker.with_plugin(edit_input).with_plugin(edit_input);
    for (capture, expected) in [(Capture::None, 0), (Capture::Outputs, 0), (Capture::All, 2)] {
        let value = Document::new(1);
        let copies = value.copies.clone();
        let ctx = Context::with_capture((), capture);
        assert_eq!(reader.run_with(&ctx, value).unwrap(), 3);
        assert_eq!(copies.load(SeqCst), expected);
        if capture == Capture::All {
            let before = ctx.plugin("edit_input").unwrap();
            assert_eq!(before.input::<Document>().unwrap().bytes[0], 2);
        }
    }
}

#[test]
fn failed_materialization_preserves_cleanup_and_error_attribution() {
    #[derive(Debug)]
    struct Fragile;
    impl Clone for Fragile {
        fn clone(&self) -> Self {
            panic!("cannot duplicate")
        }
    }
    #[step(pass)]
    fn check_fragile(_: &Fragile) {}
    let done = Arc::new(AtomicUsize::new(0));
    let finished = done.clone();
    let process = check_fragile.with_plugin(plugin().on_finally(move || {
        finished.fetch_add(1, SeqCst);
    }));
    let ctx = Context::with_capture((), Capture::Outputs);
    let err = process.run_with(&ctx, Fragile).unwrap_err();
    assert_eq!(err.code(), "RT_PANIC");
    assert_eq!(err.runtime_cause().unwrap().frame.step, process.id());
    let value = Arc::new(Fragile);
    let shared = process.run_shared(value.clone()).unwrap();
    assert!(Arc::ptr_eq(&shared, &value));
    assert_eq!(done.load(SeqCst), 2);
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn a_single_shared_job_can_reclaim_ownership_without_cloning() {
    let batch = concurrent(step(std::convert::identity::<Document>))
        .split_shared(|group, doc| group.job_shared(doc))
        .join_values();
    let input = Document::new(1);
    let ptr = input.address();
    let ctx = Context::with_capture((), Capture::None);
    let value = batch.run_with(&ctx, input).await.unwrap();
    assert_eq!(value.address(), ptr);
    assert_eq!(value.copies.load(SeqCst), 0);
}

#[plugin(input)]
fn cloned_replacement(doc: &Document) -> Document {
    Document::new(doc.bytes[0] + 1)
}

#[plugin(output)]
async fn delayed_editor(doc: &mut Document) {
    tokio::task::yield_now().await;
    doc.bytes[0] += 1;
}

#[plugin(input)]
fn reject_after_write(doc: &mut Document) -> Result<(), u8> {
    doc.bytes[0] += 1;
    Err(11)
}

#[tokio::test]
async fn inline_and_deferred_gates_widen_without_changing_order_or_leaking_failed_edits() {
    let config = inspect_document
        .as_async()
        .with_plugin(cloned_replacement)
        .with_plugin(delayed_editor)
        .with_plugin(validate_input);
    let ctx = Context::with_capture((), Capture::All);
    let result = config
        .run_shared_with(&ctx, Document::new(6))
        .await
        .unwrap();
    assert_eq!(result.bytes[0], 8);
    let saved = ctx.plugin("delayed_editor").unwrap();
    assert_eq!(saved.output::<Document>().unwrap().bytes[0], 7);
    let bad = config.with_plugin(reject_after_write);
    let source = Arc::new(Document::new(3));
    let err = bad.run_shared_with(&ctx, source.clone()).await.unwrap_err();
    assert_eq!(err.domain(), Some(&Either::Left(11)));
    assert_eq!(source.bytes[0], 3);
    let previous = ctx.previous().unwrap();
    assert_eq!(previous.input::<Document>().unwrap().bytes[0], 4);
    let failed = ctx.plugin("reject_after_write").unwrap();
    assert_eq!(failed.input::<Document>().unwrap().bytes[0], 4);
    assert!(failed.error.is_some());
}

#[test]
fn context_free_hooks_still_capture_their_frames_and_type_panics() {
    let gate = plugin().named("read").inspect_input(|_: &Document| {
        panic!("read rejected");
    });
    let action = marker.with_plugin(gate);
    let ctx = Context::with_capture((), Capture::All);
    let failure = action.run_with(&ctx, Document::new(1)).unwrap_err();
    let frame = &failure.runtime_cause().unwrap().frame;
    assert_eq!(frame.plugin.as_deref(), Some("read"));
    assert_eq!(frame.phase, Phase::Input);
    let hook = ctx.plugin("read").unwrap();
    assert_eq!(hook.input::<Document>().unwrap().bytes[0], 1);
}

#[step(pass)]
async fn wait_document(doc: &Document) {
    std::future::pending::<()>().await;
    std::hint::black_box(doc.address());
}

#[tokio::test]
async fn dropping_a_pending_reader_releases_an_uncaptured_input() {
    let input = Arc::new(Document::new(7));
    let weak = Arc::downgrade(&input);
    let ctx = Context::with_capture((), Capture::None);
    let mut call = wait_document.run_shared_with(&ctx, input);
    assert!(futures::poll!(&mut call).is_pending());
    assert!(weak.upgrade().is_some());
    drop(call);
    assert!(weak.upgrade().is_none());
}

#[test]
fn old_shared_results_outlive_history_replacement_and_release_independently() {
    let ctx = Context::with_capture((), Capture::Outputs);
    let first = inspect_document
        .run_shared_with(&ctx, Document::new(1))
        .unwrap();
    let weak = Arc::downgrade(&first);
    let second = inspect_document
        .run_shared_with(&ctx, Document::new(2))
        .unwrap();
    assert_eq!(first.bytes[0], 1);
    assert_eq!(second.bytes[0], 2);
    assert!(Arc::ptr_eq(
        &second,
        &ctx.output_of(&inspect_document).unwrap()
    ));
    drop(first);
    assert!(weak.upgrade().is_none());
}

#[test]
fn a_weak_observer_cannot_recover_an_in_place_edit() {
    let original = Arc::new(Document::new(5));
    let weak = Arc::downgrade(&original);
    let address = original.address();
    let edited = increment_document.run_shared(original).unwrap();
    assert!(weak.upgrade().is_none());
    assert_eq!(edited.address(), address);
    assert_eq!(edited.bytes[0], 6);
    assert_eq!(edited.copies.load(SeqCst), 0);
}

#[plugin(input)]
fn inspect_owned(mut doc: Document) {
    doc.bytes[0] = 99;
}

#[plugin(output)]
fn check_owned(mut doc: Document) -> Result<(), u16> {
    doc.bytes[0] += 1;
    if doc.bytes[0] == 10 { Err(10) } else { Ok(()) }
}

#[test]
fn by_value_observers_keep_one_private_copy_and_forward_the_shared_version() {
    let flow = inspect_document
        .with_plugin(inspect_owned)
        .with_plugin(check_owned);
    let ctx = Context::with_capture((), Capture::All);
    let source = Arc::new(Document::new(2));
    let out = flow.run_shared_with(&ctx, source.clone()).unwrap();
    assert!(Arc::ptr_eq(&out, &source));
    assert_eq!(out.bytes[0], 2);
    assert_eq!(out.copies.load(SeqCst), 2);
    let error = flow.run_with(&ctx, Document::new(9)).unwrap_err();
    assert_eq!(error.domain(), Some(&Either::Left(10)));
    let last = ctx.plugin("check_owned").unwrap();
    assert_eq!(last.output::<Document>().unwrap().bytes[0], 9);
    assert!(last.error.is_some());
}

#[plugin(input)]
async fn check_current(doc: &Document, ctx: &Context) -> Result<(), u16> {
    tokio::task::yield_now().await;
    assert_eq!(
        doc.address(),
        ctx.current().input::<Document>().unwrap().address()
    );
    Ok(())
}

#[plugin(output)]
fn checked_replace(doc: Document) -> Result<Document, u8> {
    if doc.bytes[0] == 4 { Err(4) } else { Ok(doc) }
}

#[tokio::test]
async fn inline_rejections_stay_typed_when_followed_by_awaiting_hooks() {
    let flow = inspect_document
        .as_async()
        .with_plugin(validate_input)
        .with_plugin(checked_replace)
        .with_plugin(check_current)
        .with_plugin(validate_output);
    let ctx = Context::with_capture((), Capture::None);
    for n in [0, 1, 4] {
        let err = flow.run_with(&ctx, Document::new(n)).await.unwrap_err();
        let frame = err.trace.first().unwrap();
        let id = match n {
            0 => "validate_input",
            1 => "validate_output",
            _ => "checked_replace",
        };
        assert_eq!(frame.plugin.as_deref(), Some(id));
        assert_eq!(
            frame.phase,
            if n == 0 { Phase::Input } else { Phase::Output }
        );
    }
    let accepted = flow.run_with(&ctx, Document::new(5)).await.unwrap();
    assert_eq!(accepted.bytes[0], 5);
}

#[test]
fn fallible_owned_transforms_skip_unreachable_live_snapshots() {
    let read = marker
        .with_plugin(plugin().try_input(Ok::<Document, u8>))
        .with_plugin(plugin().try_output(Ok::<u8, u16>));
    for (policy, expected) in [(Capture::None, 0), (Capture::Outputs, 0), (Capture::All, 1)] {
        let ctx = Context::with_capture((), policy);
        let doc = Document::new(5);
        let copies = doc.copies.clone();
        assert_eq!(read.run_with(&ctx, doc).unwrap(), 5);
        assert_eq!(copies.load(SeqCst), expected);
    }
}

#[cfg(all(feature = "tokio", feature = "parallel"))]
#[tokio::test]
async fn worker_dispatch_borrows_owned_jobs_without_a_redundant_snapshot() {
    let consume = worker(step(|doc: Document| doc.address()));
    let transfer = parallel(consume).split(|w, doc| w.job(doc)).join_values();
    let original = Document::new(3);
    let copies = original.copies.clone();
    let address = original.address();
    let ctx = Context::with_capture((), Capture::None);
    assert_eq!(transfer.run_with(&ctx, original).await.unwrap(), address);
    assert_eq!(copies.load(SeqCst), 0);

    let group = worker(locate);
    let batch = parallel(group)
        .split(|w, doc| w.job(doc))
        .join_values()
        .persistent(Policy::default());
    for policy in [Capture::None, Capture::Outputs, Capture::All] {
        let ctx = Context::with_capture((), policy);
        let original = Document::new(7);
        let address = original.address();
        let copies = original.copies.clone();
        let result = batch.step().run_with(&ctx, original).await.unwrap();
        assert_eq!(address, result);
        // Only the outer, consuming split may need its own saved input.
        assert_eq!(copies.load(SeqCst), usize::from(policy == Capture::All));
        let remote = ctx.get("@worker/locate").unwrap();
        assert_eq!(
            remote.input::<Document>().map(Document::address),
            (policy == Capture::All).then_some(address)
        );
        assert_eq!(
            remote.output::<usize>().copied(),
            (policy != Capture::None).then_some(address)
        );
    }
    batch.close().await.unwrap();
}

#[tokio::test]
async fn custom_chain_materializes_inside_the_last_child_cleanup_boundary() {
    use convee::pipe::Execute;

    #[derive(Debug)]
    struct Fragile;

    impl Clone for Fragile {
        fn clone(&self) -> Self {
            panic!("materialization failed");
        }
    }

    #[step(pass)]
    fn inspect_fragile(_: &Fragile) {}

    let cleanups = Arc::new(AtomicUsize::new(0));
    let counter = cleanups.clone();
    let last = inspect_fragile.with_plugin(plugin().on_finally(move || {
        counter.fetch_add(1, SeqCst);
    }));
    let flow = pipe(step(|()| Fragile)).then(last.clone());
    let error = flow
        .definition()
        .chain
        .sequence(Context::new(()), ())
        .await
        .unwrap_err();
    assert_eq!(error.code(), "RT_PANIC");
    assert_eq!(error.runtime_cause().unwrap().frame.step, last.id());
    assert_eq!(cleanups.load(SeqCst), 1);
}

#[tokio::test]
async fn owned_chain_entry_preserves_typed_prefix_errors_and_skips_the_tail() {
    use convee::pipe::Execute;

    let count = Arc::new(AtomicUsize::new(0));
    let runs = count.clone();
    let tail = step_ref(move |doc: &Document| {
        runs.fetch_add(1, SeqCst);
        doc.bytes[0]
    });
    let ctx = Context::with_capture((), Capture::All);
    let chain = pipe(verify_document).then(tail.clone());
    let denied = chain
        .definition()
        .chain
        .sequence(ctx.clone(), Document::new(0))
        .await
        .unwrap_err();
    assert_eq!(denied.domain(), Some(&Either::Left("empty")));
    assert_eq!(count.load(SeqCst), 0);
    assert!(ctx.get(&tail.id()).is_none());
    let accepted = chain
        .definition()
        .chain
        .sequence(ctx, Document::new(3))
        .await
        .unwrap();
    assert_eq!(accepted, 3);
    assert_eq!(count.load(SeqCst), 1);
}

#[step(pass)]
fn checked_edit(doc: &mut Document) -> Result<(), &'static str> {
    doc.bytes[0] += 1;
    if doc.bytes[0] == 1 {
        Err("rejected")
    } else {
        Ok(())
    }
}

#[plugin(error)]
fn recover_only(error: &'static str) -> Document {
    assert_eq!(error, "rejected");
    Document::new(9)
}

#[plugin(finally)]
fn finish_only() {}

#[test]
fn error_only_and_cleanup_only_handlers_leave_unobserved_edits_in_place() {
    let macros = checked_edit
        .with_plugin(recover_only)
        .with_plugin(finish_only);
    let builders = checked_edit
        .with_plugin(plugin().recover(|_: &str| Document::new(9)))
        .with_plugin(plugin().on_finally(|| {}));
    for byte in [0, 1] {
        for policy in [Capture::None, Capture::Outputs, Capture::All] {
            let ctx = Context::with_capture((), policy);
            for use_macro in [true, false] {
                let doc = Document::new(byte);
                let copies = doc.copies.clone();
                let result = if use_macro {
                    macros.run_shared_with(&ctx, doc).unwrap()
                } else {
                    builders.run_shared_with(&ctx, doc).unwrap()
                };
                assert_eq!(result.bytes[0], if byte == 0 { 9 } else { 2 });
                assert_eq!(copies.load(SeqCst), usize::from(policy == Capture::All));
                let last = ctx.previous().unwrap();
                assert_eq!(
                    last.input::<Document>().map(|v| v.bytes[0]),
                    (policy == Capture::All).then_some(byte)
                );
            }
        }
    }
}

#[test]
fn later_recovery_cannot_erase_an_earlier_input_requirement() {
    let first = plugin().on_error_with_input(|_: &str, input: &Document| {
        assert_eq!(input.bytes[0], 0);
        Err::<Document, u8>(42)
    });
    let second = plugin().on_error(|n: u8| Ok::<_, ()>(Document::new(n)));
    let flow = checked_edit.with_plugin(first).with_plugin(second);
    let ctx = Context::with_capture((), Capture::None);
    let doc = Document::new(0);
    let copies = doc.copies.clone();
    assert_eq!(flow.run_with(&ctx, doc).unwrap().bytes[0], 42);
    assert_eq!(copies.load(SeqCst), 1);
}

#[test]
fn a_private_rejection_keeps_the_plugin_frame_without_saving_history() {
    let reader = marker.with_plugin(validate_input);
    let denied = reader(Document::new(0)).unwrap_err();
    assert_eq!(denied.domain(), Some(&Either::Left("input")));
    let origin = denied.trace.first().unwrap();
    assert_eq!(origin.plugin.as_deref(), Some("validate_input"));
    assert_eq!(origin.phase, Phase::Input);
    assert_eq!(reader(Document::new(3)).unwrap(), 3);
}
