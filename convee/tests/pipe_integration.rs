use convee::prelude::*;

#[test]
fn extension_chains_default_to_preserving_live_values() {
    use convee::pipe::{Chain, Execute, Pipe};
    use std::{convert::Infallible, sync::Arc};

    #[derive(Clone)]
    struct Custom;

    impl Chain for Custom {
        type Input = u8;
        type Output = u8;
        type Error = Infallible;
        type Mode = convee::Immediate;

        fn children(&self, _: &mut Vec<(Arc<str>, String)>) {}
        fn supervises(&self) -> bool {
            false
        }
    }

    impl Execute<()> for Custom {
        fn sequence(
            &self,
            ctx: Context,
            input: u8,
        ) -> futures::future::BoxFuture<'static, Outcome<u8, Infallible>> {
            Box::pin(async move {
                assert_eq!(ctx.current().input::<u8>(), Some(&input));
                Ok(input + 1)
            })
        }
    }

    let custom = Step::new(Pipe::from_chain("extension", Custom));
    let ctx = Context::with_capture((), Capture::None);
    assert_eq!(custom.run_with(&ctx, 5).unwrap(), 6);
    assert_eq!(custom(6).unwrap(), 7);
}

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

#[test]
fn each_position_rebuilds_the_chain_and_preserves_outer_configuration() {
    let a = step(|n: u32| n + 1).named("a");
    let b = step(|n: u32| n * 2).named("b");
    let c = step(|n: u32| n.to_string()).named("c");
    let version = pipe(a)
        .then(b)
        .then(c)
        .named("flow")
        .with_plugin(plugin().on_input(|n: u32| n + 1))
        .with_plugin(plugin().on_output(|s: String| format!("amount {s}")));
    assert_eq!(version.steps().last().get().id().as_ref(), "c");
    assert_eq!(version.steps().last().previous().get().id().as_ref(), "b");
    assert_eq!(
        version
            .steps()
            .last()
            .previous()
            .previous()
            .get()
            .id()
            .as_ref(),
        "a"
    );
    let edited = version
        .steps()
        .last()
        .previous()
        .previous()
        .with_plugin(plugin().on_output(|n: u32| n + 2))
        .steps()
        .last()
        .previous()
        .with_plugin(plugin().on_output(|n: u32| n + 3))
        .steps()
        .last()
        .with_plugin(plugin().on_output(|s: String| s + "!"));
    assert_eq!(version(1).unwrap(), "amount 6");
    assert_eq!(edited(1).unwrap(), "amount 13!");
    assert_eq!(edited.id().as_ref(), "flow");
    assert_eq!(edited.plugins().len(), 2);
    assert_eq!(edited.steps().last().previous().get()(3).unwrap(), 9);
}

#[tokio::test]
async fn filtered_and_promoted_pipes_retain_both_layers_around_a_child_edit() {
    let base = pipe(step(|s: String| s))
        .with_plugin(plugin().named("omit").on_input(|s: String| s + " no"))
        .without_plugin("omit")
        .as_async();
    let edited = base
        .steps()
        .last()
        .with_plugin(plugin().on_output(|s: String| s + " yes"));
    assert_eq!(base("ok".into()).await.unwrap(), "ok");
    assert_eq!(edited("ok".into()).await.unwrap(), "ok yes");
    assert!(edited.plugins().is_empty());
    assert!(!edited.is_sync());
}

#[tokio::test]
async fn inspect_and_filter_specific_children_under_outer_layers() {
    let first = step(|x: u8| x + 1).named("first");
    let last = step(|x: u8| x * 2).named("last");
    let plus = plugin().named("plus").on_output(|x: u8| x + 1);
    let original = pipe(first.with_plugin(plus.clone()))
        .then(last.with_plugin(plus.clone()))
        .with_plugin(plus)
        .without_plugin("absent")
        .as_async();
    let clean = original
        .steps()
        .last()
        .previous()
        .without_plugin("plus")
        .steps()
        .last()
        .without_plugin("plus");
    assert_eq!(original.children(), vec![first.id(), last.id()]);
    assert_eq!(clean.children(), original.children());
    assert_eq!(clean.validate(), Ok(()));
    assert_eq!(original(1).await.unwrap(), 8);
    assert_eq!(clean(1).await.unwrap(), 5);
    assert_eq!(clean.plugins().len(), 1);
    let replaced = clean
        .steps()
        .last()
        .edit(|_| step(|n: u8| n).named("first"));
    assert_eq!(replaced.validate().unwrap_err().0, first.id());
    assert_eq!(replaced(1).await.unwrap_err().code(), "PIP_DUPLICATE");
}

#[test]
fn a_late_identity_conflict_precedes_the_next_conflicting_name() {
    let shared = step(|n: u16| n * 2).named("shared");
    let other = step(|n: u16| n / 2).named("other");
    let flow = pipe(shared.clone())
        .named("owner")
        .then(other)
        .then(shared.with_plugin(plugin().on_input(|n: u16| n + 1)))
        .then(step(|n: u16| n + 10).named("shared"))
        .then(step(|n: u16| n + 20).named("owner"));
    assert_eq!(&*flow.validate().unwrap_err().0, "shared");
    assert_eq!(flow(2).unwrap_err().code(), "PIP_DUPLICATE");
}
