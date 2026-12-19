#![cfg(feature = "macros")]
use convee::prelude::*;

#[step]
fn trim(text: &str) -> String {
    text.trim().to_owned()
}

#[step(id = "words")]
fn count(text: String) -> usize {
    text.split_whitespace().count()
}

#[step]
fn enough(n: usize) -> bool {
    n > 1
}

#[pipe]
fn analyze() {
    trim;
    count;
    enough;
}

#[step]
async fn divide(a: u8, b: u8) -> Result<u8, &'static str> {
    a.checked_div(b).ok_or("zero")
}

trait HasDiscount {
    fn discount(&self) -> u32;
}
struct State(u32);
impl HasDiscount for State {
    fn discount(&self) -> u32 {
        self.0
    }
}

#[step]
fn reduce<S: HasDiscount>(price: u32, ctx: &Context<S>) -> u32 {
    price.saturating_sub(ctx.state().discount())
}

#[step]
fn receipt(value: u32, ctx: &Context<State>) -> String {
    format!("{value}, saved {}", ctx.state().0)
}

#[pipe]
fn checkout() {
    reduce;
    receipt
}

#[pipe]
fn quotient() {
    self::divide;
}

#[tokio::test]
async fn one_qualified_child_keeps_its_async_mode_and_domain_error() {
    assert_eq!(quotient.children(), vec![divide.id()]);
    assert_eq!(quotient((8, 2)).await.unwrap(), 4);
    let failed: Outcome<u8, &'static str> = quotient((8, 0)).await;
    assert_eq!(failed.unwrap_err().domain(), Some(&"zero"));
    let adjusted = quotient.steps().divide().with_plugin(adjust);
    assert_eq!(adjusted((8, 2)).await.unwrap(), 5);
    assert_eq!(quotient((8, 2)).await.unwrap(), 4);
}

#[test]
fn named_steps_pipes_and_hooks_reuse_only_their_identifiers() {
    use std::sync::Arc;

    let base = analyze.id();
    let words = count.id();
    assert_eq!(words.as_ref(), "words");
    assert!(Arc::ptr_eq(&words, &analyze.children()[1]));
    let edited = analyze.steps().count().with_plugin(extra_word);
    assert!(Arc::ptr_eq(&base, &edited.id()));

    let first = Context::new(());
    let second = Context::new(());
    assert!(edited.run_with(&first, "one".into()).unwrap());
    assert!(edited.run_with(&second, "a b".into()).unwrap());
    assert_eq!(first.output_of(&count).as_deref(), Some(&2));
    assert_eq!(second.output_of(&count).as_deref(), Some(&3));
    assert!(Arc::ptr_eq(&base, &first.previous().unwrap().frame.step));
    assert!(Arc::ptr_eq(&words, &first.get("words").unwrap().frame.step));
    let a = first.plugin("extra_word").unwrap().frame;
    let b = second.plugin("extra_word").unwrap().frame;
    assert!(Arc::ptr_eq(&a.plugin.unwrap(), &b.plugin.unwrap()));
    assert_ne!(a.invocation_id, b.invocation_id);
    assert!(!analyze("one".into()).unwrap());
}

#[plugin(output)]
fn extra_word(n: usize) -> usize {
    n + 1
}

#[test]
fn derived_target_is_local_and_caller_still_gets_the_whole_pipe() {
    assert_eq!(analyze.children(), vec![trim.id(), count.id(), enough.id()]);
    let changed = analyze
        .steps()
        .count()
        .with_plugin(plugin().on_output(|n: usize| n + 1));
    assert!(changed("one".into()).unwrap());
    assert!(!analyze("one".into()).unwrap());
    assert_eq!(count("one".into()).unwrap(), 1);
    let ctx = Context::new(());
    assert!(analyze.run_with(&ctx, " two words ".into()).unwrap());
    assert_eq!(ctx.output_of(&count).as_deref(), Some(&2));
    assert_eq!(ctx.previous().unwrap().frame.step.as_ref(), "analyze");
    assert_eq!(ctx.previous().unwrap().frame.kind, convee::FrameKind::Pipe);
}

#[test]
fn concrete_and_trait_state_requirements_compose() {
    assert_eq!(
        checkout.run_with(&Context::new(State(3)), 12).unwrap(),
        "9, saved 3"
    );
}

#[tokio::test]
async fn fallible_async_tuple_step() {
    assert_eq!(divide((10, 2)).await.unwrap(), 5);
    assert_eq!(divide((10, 0)).await.unwrap_err().domain(), Some(&"zero"));
}

#[step]
fn byte_count(data: &[u8]) -> usize {
    data.len()
}

#[plugin(input)]
fn clamp(v: &mut u8) {
    *v = (*v).min(10)
}

#[plugin(output)]
fn double(v: u8) -> u8 {
    v * 2
}

#[plugin(error)]
fn fallback(e: u8) -> u8 {
    e + 1
}

#[derive(Clone)]
struct Policy(u8);

#[plugin]
impl Policy {
    fn threshold(&self) -> u8 {
        self.0
    }

    #[input]
    fn restrict(&self, v: u8) -> Result<u8, &'static str> {
        if v > self.threshold() {
            Err("over limit")
        } else {
            Ok(v)
        }
    }

    #[error]
    fn repair(&self, e: u8, input: &u8) -> Recovery<u8, u16> {
        if *input == 0 {
            Err(u16::from(e))
        } else {
            Ok(self.0)
        }
    }

    #[output]
    fn check(&self, v: &u8) {
        assert!(*v <= self.0);
    }

    #[finally]
    fn count(&self, ctx: &Context<std::sync::atomic::AtomicUsize>) {
        ctx.state()
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[test]
fn typed_plugin_attributes_transform_recover_and_finalize() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    assert_eq!(byte_count(vec![1, 2]).unwrap(), 2);
    let base = try_step(|x: u8| Err::<u8, _>(x));
    let flow = base
        .with_plugin(clamp)
        .with_plugin(fallback)
        .with_plugin(double);
    assert_eq!(flow(99).unwrap(), 22);
    let ctx = Context::new(AtomicUsize::new(0));
    let configured = base.with_plugin(Policy(5));
    assert_eq!(configured.plugins()[0].phases.len(), 4);
    assert_eq!(configured.run_with(&ctx, 2).unwrap(), 5);
    assert_eq!(
        configured.run_with(&ctx, 0).unwrap_err().domain(),
        Some(&Either::Right(0u16))
    );
    assert_eq!(
        configured.run_with(&ctx, 6).unwrap_err().domain(),
        Some(&Either::Left("over limit"))
    );
    assert_eq!(ctx.state().load(Ordering::SeqCst), 3);
}

#[plugin(output)]
async fn adjust(v: u8, ctx: &Context) -> u8 {
    assert_eq!(ctx.current().frame.phase, Phase::Output);
    tokio::task::yield_now().await;
    v + 1
}

#[tokio::test]
async fn async_hooks_on_typed_steps() {
    assert_eq!(divide.with_plugin(adjust)((8, 2)).await.unwrap(), 5);
}

#[plugin(finally)]
fn checked_cleanup() -> Result<(), &'static str> {
    Err("cleanup")
}

#[plugin(output)]
fn allow_short(length: &usize) -> Result<(), &'static str> {
    if *length > 3 { Err("long") } else { Ok(()) }
}

#[test]
fn macro_gate_and_cleanup_are_independent() {
    let unit = byte_count
        .with_plugin(allow_short)
        .with_plugin(checked_cleanup);
    let failure = unit(vec![0; 4]).unwrap_err();
    assert_eq!(failure.domain(), Some(&Either::Left("long")));
    assert_eq!(failure.code(), "RT_000");
    assert_eq!(failure.cleanup[0].cause::<&str>(), Some(&"cleanup"));
    assert_eq!(unit(vec![0; 2]).unwrap_err().domain(), None);
}

#[pipe]
fn twice() {
    trim;
    trim;
}

#[pipe]
fn nested() {
    twice;
    count;
}

#[test]
fn multiple_selections_compose_without_mutating_the_named_original() {
    let version = analyze.steps().trim().with_plugin(
        plugin()
            .named("extend")
            .on_output(|s: String| s + " second"),
    );
    assert!(version("one".into()).unwrap());
    let edited = version
        .steps()
        .count()
        .with_plugin(plugin().on_input(|s: String| s.replace(' ', "")));
    assert!(!edited("one".into()).unwrap());
    assert_eq!(
        edited.steps().trim().get().plugins()[0].id.as_ref(),
        "extend"
    );
    assert_eq!(edited.steps().count().get()("a b".into()).unwrap(), 1);
    assert!(!analyze("one".into()).unwrap());
    let wrapping = edited
        .steps()
        .enough()
        .with_plugin(plugin().on_output(|ok: bool| !ok))
        .with_plugin(plugin().on_input(|s: String| s.to_uppercase()));
    assert!(wrapping("one".into()).unwrap());
    let repeated = twice
        .steps()
        .trim_2()
        .with_plugin(plugin().on_output(|s: String| s + "!"));
    assert_eq!(repeated(" one ".into()).unwrap(), "one!");
    assert_eq!(
        repeated.steps().trim().get()(" two ".into()).unwrap(),
        "two"
    );
    let local = nested
        .steps()
        .twice()
        .with_plugin(plugin().on_output(|s: String| s + " extra"));
    assert_eq!(local("one".into()).unwrap(), 2);
    assert_eq!(nested("one".into()).unwrap(), 1);
    let inside = pipe(twice).then(repeated);
    assert_eq!(inside("one".into()).unwrap(), "one!");
}

#[step]
fn fallible(value: u8) -> Result<u8, u16> {
    if value == 0 { Err(1) } else { Ok(value) }
}
#[step]
fn negative(value: u8) -> Result<u8, i16> {
    if value == 1 { Err(-1) } else { Ok(value) }
}
#[pipe]
fn prices() {
    pipe(fallible).then(negative)
}

#[test]
fn targeted_recovery_removes_just_one_domain_alternative() {
    use std::convert::Infallible;
    let original: Outcome<u8, Either<u16, i16>> = prices(0);
    assert_eq!(original.unwrap_err().domain(), Some(&Either::Left(1)));
    let recovered = prices
        .steps()
        .fallible()
        .with_plugin(plugin().recover(|_: u16| 7));
    let narrowed: Outcome<u8, Either<Infallible, i16>> = recovered(0);
    assert_eq!(narrowed.unwrap(), 7);
    assert_eq!(recovered(1).unwrap_err().domain(), Some(&Either::Right(-1)));
    let both = recovered
        .steps()
        .negative()
        .with_plugin(plugin().recover(|_: i16| 8));
    let final_result: Outcome<u8, Either<Infallible, Infallible>> = both(1);
    assert_eq!(final_result.unwrap(), 8);
}

#[tokio::test]
async fn explicitly_lifting_the_call_mode_keeps_its_identity_and_hooks() {
    let local = fallible.with_plugin(plugin().named("inc").on_output(|i: u8| i + 1));
    assert!(local.is_sync());
    let lifted = local.as_async();
    assert!(!lifted.is_sync());
    assert_eq!(lifted.id(), local.id());
    assert_eq!(lifted.plugins().len(), 1);
    let doubled = pipe(local).then(lifted.with_plugin(adjust));
    assert_eq!(doubled(2).await.unwrap(), 5);
}

#[test]
fn named_and_owned_callables_keep_the_same_definition() {
    static CALL: std::sync::OnceLock<std::sync::Arc<convee::step::Callable<trim>>> =
        std::sync::OnceLock::new();
    let shared = Step::shared(*trim.definition(), || &CALL);
    let owned = shared.clone();
    assert_eq!(shared(" a ".into()).unwrap(), "a");
    assert_eq!(owned(" b ".into()).unwrap(), "b");
}

#[step]
fn sort_and_sum(values: &mut [i32], ctx: Context) -> i32 {
    values.sort();
    ctx.local().set("first", values[0]);
    values.iter().sum()
}

#[plugin(input)]
fn add_discount<S: HasDiscount>(amount: &mut u32, ctx: &Context<S>) {
    *amount += ctx.state().discount();
}

#[derive(Clone)]
struct Audit;

#[plugin]
impl Audit {
    #[input]
    fn enter<S: HasDiscount>(&self, amount: u32, ctx: Context<S>) -> u32 {
        amount + ctx.state().discount()
    }
    #[output]
    fn leave<App>(&self, total: &mut u32, ctx: &Context<App>)
    where
        App: HasDiscount,
    {
        *total -= ctx.state().discount();
    }
}

#[test]
fn state_capabilities_flow_through_single_and_multi_hook_macros() {
    let ctx = Context::new(State(2));
    let version = reduce.with_plugin(add_discount).with_plugin(Audit);
    assert_eq!(version.run_with(&ctx, 8).unwrap(), 8);
    let ctx = Context::new(());
    assert_eq!(sort_and_sum.run_with(&ctx, vec![4, 2, 3]).unwrap(), 9);
    assert_eq!(
        ctx.step_state("sort_and_sum")
            .get::<i32>("first")
            .as_deref(),
        Some(&2)
    );
}

#[test]
fn a_named_step_can_be_edited_after_wrapping_its_parent() {
    let original = prices
        .with_plugin(plugin().on_input(|n: u8| n - 1))
        .with_plugin(plugin().on_output(|n: u8| n + 2));
    let derived = original
        .steps()
        .fallible()
        .with_plugin(plugin().recover(|_: u16| 9));
    let outcome: Outcome<u8, Either<std::convert::Infallible, i16>> = derived(1);
    assert_eq!(outcome.unwrap(), 11);
    assert_eq!(derived.plugins().len(), 2);
    assert_eq!(original(1).unwrap_err().domain(), Some(&Either::Left(1)));
    assert_eq!(derived.steps().negative().get()(2).unwrap(), 2);
    let edited = derived
        .steps()
        .negative()
        .with_plugin(plugin().recover(|_: i16| 5));
    assert_eq!(edited(2).unwrap(), 7);
}

#[test]
fn named_child_edits_preserve_nested_boundaries_and_repeat_positions() {
    let label = plugin().named("extra").on_output(|s: String| s + " word");
    let derived = nested
        .steps()
        .twice()
        .edit(|inner| inner.steps().trim_2().with_plugin(label))
        .with_plugin(plugin().on_output(|n: usize| n * 10));
    assert_eq!(derived.children(), vec![twice.id(), count.id()]);
    assert_eq!(twice.children(), vec![trim.id(), trim.id()]);
    assert_eq!(twice.validate(), Ok(()));
    assert_eq!(derived.validate(), Ok(()));
    assert_eq!(derived(" one ".into()).unwrap(), 20);
    let cleaned = derived
        .steps()
        .twice()
        .edit(|inner| inner.steps().trim_2().without_plugin("extra"));
    assert_eq!(cleaned("one".into()).unwrap(), 10);
    assert_eq!(nested("one".into()).unwrap(), 1);

    let recovered = prices
        .steps()
        .fallible()
        .with_plugin(plugin().recover(|_: u16| 9));
    let restored = recovered
        .steps()
        .fallible()
        .edit(|child| child.without_last_plugin());
    assert_eq!(restored(0).unwrap_err().domain(), Some(&Either::Left(1)));
    assert_eq!(recovered(0).unwrap(), 9);
}

const STATUS_ID: &str = "status";

#[step(id = STATUS_ID)]
fn status(tag: &'static str) -> Result<String, &'static str> {
    Err(tag)
}

#[plugin(error)]
fn explain_status(error: &'static str, tag: &&'static str) -> String {
    assert_eq!(error, *tag);
    format!("status {error}")
}

#[plugin(input)]
fn log_owned(text: String, ctx: &Context) {
    ctx.invocation().set("before", text);
}

#[plugin(output)]
fn check_owned(text: String, ctx: &Context) -> Result<(), &'static str> {
    let before = ctx.invocation().get::<String>("before").unwrap();
    if text == *before {
        Ok(())
    } else {
        Err("changed")
    }
}

#[plugin(error)]
fn name_problem(error: &mut String, input: &str) -> String {
    error.push_str(input);
    error.clone()
}

#[test]
fn owned_observers_and_explicit_static_values_remain_usable_after_hooks() {
    assert_eq!(status.id().as_ref(), STATUS_ID);
    assert_eq!(
        status.with_plugin(explain_status)("busy").unwrap(),
        "status busy"
    );
    let echo = step(|s: String| s).with_plugin(log_owned);
    let monitored = echo.with_plugin(check_owned);
    let original = String::from("kept");
    assert_eq!(monitored(original.clone()).unwrap(), original);
    let changed = echo
        .with_plugin(plugin().on_output(|s: String| s + "!"))
        .with_plugin(check_owned);
    assert_eq!(
        changed(original).unwrap_err().domain(),
        Some(&Either::Left("changed"))
    );
    let named =
        try_step(|_: String| Err::<String, _>("invalid ".to_string())).with_plugin(name_problem);
    assert_eq!(named("entry".into()).unwrap(), "invalid entry");
}

#[tokio::test]
async fn macro_and_builder_cleanup_failures_share_diagnostic_codes() {
    let plain = Context::new(());
    assert_eq!(plain.failure("other hook").code, "PLG_HOOK");
    let unit = step(|(): ()| ())
        .as_async()
        .with_plugin(checked_cleanup)
        .with_plugin(plugin().try_finally(|_: Context| Err(12u8)))
        .with_plugin(plugin().async_finally(|_: Context| async { Err(13u8) }));
    let failure = unit(()).await.unwrap_err();
    assert_eq!(failure.cleanup.len(), 3);
    for diagnostic in failure.cleanup {
        assert_eq!(diagnostic.code, "PLG_FINALLY");
        assert_eq!(diagnostic.frame.phase, Phase::Finally);
    }
}
