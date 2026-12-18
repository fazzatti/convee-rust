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
    pipe(trim).then(count).then(enough)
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
    pipe(reduce).then(receipt)
}

#[test]
fn derived_target_is_local_and_caller_still_gets_the_whole_pipe() {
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
    assert_eq!(configured.run_with(&ctx,6).unwrap_err().domain(),Some(&Either::Left("over limit")));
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
fn checked_cleanup()->Result<(),&'static str>{Err("cleanup")}

#[plugin(output)]
fn allow_short(length:&usize)->Result<(),&'static str>{if *length>3{Err("long")}else{Ok(())}}

#[test]
fn macro_gate_and_cleanup_are_independent(){
    let unit=byte_count.with_plugin(allow_short).with_plugin(checked_cleanup);
    let failure=unit(vec![0;4]).unwrap_err();
    assert_eq!(failure.domain(),Some(&Either::Left("long")));
    assert_eq!(failure.code(),"RT_000");
    assert_eq!(failure.cleanup[0].cause::<&str>(),Some(&"cleanup"));
    assert_eq!(unit(vec![0;2]).unwrap_err().domain(),None);
}
