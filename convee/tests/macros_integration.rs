#![cfg(feature="macros")]
use convee::prelude::*;

#[step]
fn trim(text: &str) -> String {text.trim().to_owned()}

#[step(id="words")]
fn count(text: String)->usize {text.split_whitespace().count()}

#[step]
fn enough(n:usize)->bool { n>1 }

#[pipe]
fn analyze(){ pipe(trim).then(count).then(enough) }

#[step]
async fn divide(a:u8,b:u8)->Result<u8,&'static str>{a.checked_div(b).ok_or("zero")}

trait HasDiscount {fn discount(&self)->u32;}
struct State(u32);
impl HasDiscount for State {fn discount(&self)->u32{self.0}}

#[step]
fn reduce<S:HasDiscount>(price:u32,ctx:&Context<S>)->u32{
    price.saturating_sub(ctx.state().discount())
}

#[step]
fn receipt(value:u32,ctx:&Context<State>)->String {
    format!("{value}, saved {}",ctx.state().0)
}

#[pipe]
fn checkout(){pipe(reduce).then(receipt)}

#[test]
fn derived_target_is_local_and_caller_still_gets_the_whole_pipe() {
    let changed=analyze.steps().count().with_plugin(plugin().on_output(|n:usize|n+1));
    assert!(changed("one".into()).unwrap());
    assert!(!analyze("one".into()).unwrap());
    assert_eq!(count("one".into()).unwrap(),1);
    let ctx=Context::new(());
    assert!(analyze.run_with(&ctx," two words ".into()).unwrap());
    assert_eq!(ctx.output_of(&count).as_deref(),Some(&2));
    assert_eq!(ctx.previous().unwrap().frame.step.as_ref(),"analyze");
}

#[test]
fn concrete_and_trait_state_requirements_compose() {
    assert_eq!(checkout.run_with(&Context::new(State(3)),12).unwrap(),"9, saved 3");
}

#[tokio::test]
async fn fallible_async_tuple_step() {
    assert_eq!(divide((10,2)).await.unwrap(),5);
    assert_eq!(divide((10,0)).await.unwrap_err().domain(),Some(&"zero"));
}
