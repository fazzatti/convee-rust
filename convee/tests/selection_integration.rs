use convee::prelude::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[tokio::test]
async fn dynamic_removal_is_local_and_never_changes_types() {
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let boost = plugin()
        .named("boost")
        .on_output(|n: u32| n + 1)
        .on_finally(move || {
            calls.fetch_add(1, Ordering::Relaxed);
        });
    let base = step(|n: u32| n).named("number");
    let full = base
        .with_plugin(boost.clone())
        .with_plugin(plugin().named("double").on_output(|n: u32| n * 2))
        .with_plugin(boost.clone());
    let clean = full.without_plugin("boost");
    assert_eq!(clean.plugins().len(), 1);
    assert_eq!(clean.plugins()[0].id.as_ref(), "double");
    assert_eq!(clean.id(), base.id());
    assert_eq!(clean(3).unwrap(), 6);
    assert_eq!(count.load(Ordering::Relaxed), 0);
    assert_eq!(full(3).unwrap(), 9);
    assert_eq!(count.load(Ordering::Relaxed), 2);
    let both = clean.without_plugin("double").with_plugin(boost);
    assert_eq!(both(3).unwrap(), 4);
    assert_eq!(count.load(Ordering::Relaxed), 3);
    assert_eq!(full.without_last_plugin()(3).unwrap(), 8);
    assert_eq!(pipe(base.clone()).then(clean)(3).unwrap(), 6);
    assert_eq!(full.as_async().without_plugin("boost")(3).await.unwrap(), 6);
    assert_eq!(full.without_plugin("absent")(3).unwrap(), 9);
}

#[test]
fn static_removal_restores_the_original_body_error() {
    let base = try_step(|n: i32| Err::<i32, i32>(n));
    let translated = base.with_plugin(plugin().on_error(|e: i32| Err::<i32, _>(e.to_string())));
    let restored = translated.without_last_plugin();
    assert_eq!(translated(7).unwrap_err().domain(), Some(&"7".to_string()));
    assert_eq!(restored(7).unwrap_err().domain(), Some(&7));
    assert_eq!(
        restored.with_plugin(plugin().recover(|i: i32| i))(7).unwrap(),
        7
    );
    assert!(restored.plugins().is_empty());
}
