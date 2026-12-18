use convee::prelude::*;

#[test]
fn typed_chain_and_enclosing_recovery() {
    let decode = try_step(|s: String| s.parse::<u16>());
    let double = step(|x: u16| u32::from(x) * 2);
    let prepare = chain![decode, double];
    let label = pipe(prepare).then(step(|n: u32| n.to_string()));
    let fallback = label.with_plugin(plugin().recover(|_| "invalid".to_owned()));
    assert_eq!(label("2".into()).unwrap(), "4");
    assert_eq!(fallback("bad".into()).unwrap(), "invalid");
    assert!(matches!(
        label("bad".into()).unwrap_err().domain(),
        Some(Either::Left(Either::Left(_)))
    ));
}

#[test]
fn duplicate_child_and_parent_names_reject_before_plugins() {
    let inc = step(|n: i32| n + 1).named("inc");
    let twice = chain![inc.clone(), inc.clone()];
    assert_eq!(twice(1).unwrap(), 3);
    assert_eq!(twice.children().len(), 2);
    assert!(twice.named("inc").validate().is_err());
    let broken = chain![inc, step(|n: i32| n).named("inc")];
    let flow = broken.with_plugin(plugin().on_finally(|| panic!("never")));
    assert_eq!(flow(0).unwrap_err().code(), "PIP_DUPLICATE");
}

#[tokio::test]
async fn mixed_mode_chain() {
    let fetch = async_step(|n: u32| async move { Ok::<_, ()>(n * 3) });
    let bill = chain![step(|n: u32| n + 1), fetch, step(|n: u32| n * 2)];
    assert_eq!(bill.run(2).await.unwrap(), 18);
}
