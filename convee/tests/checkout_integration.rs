#![cfg(feature = "macros")]
//! A consumer can exhaustively handle the remaining domain failures of a derived pipe.
use convee::prelude::*;
use std::convert::Infallible;
use std::sync::Mutex;

trait Catalog {
    fn price(&self, sku: &str) -> Option<u32>;
}
trait Payments {
    fn debit(&self, cents: u32) -> bool;
}

struct Shop(Mutex<u32>);
impl Catalog for Shop {
    fn price(&self, sku: &str) -> Option<u32> {
        match sku {
            "a" => Some(12),
            "b" => Some(50),
            _ => None,
        }
    }
}
impl Payments for Shop {
    fn debit(&self, cents: u32) -> bool {
        let mut balance = self.0.lock().unwrap();
        let Some(rest) = balance.checked_sub(cents) else {
            return false;
        };
        *balance = rest;
        true
    }
}

#[derive(Debug, PartialEq)]
struct Invalid;
#[derive(Debug, PartialEq)]
struct NoPrice;
#[derive(Debug, PartialEq)]
struct Declined;

#[step]
fn validate(sku: String) -> Result<String, Invalid> {
    let trimmed = sku.trim();
    if trimmed.is_empty() {
        Err(Invalid)
    } else {
        Ok(trimmed.to_owned())
    }
}

#[step]
fn price<S: Catalog>(sku: &str, ctx: &Context<S>) -> Result<u32, NoPrice> {
    ctx.state().price(sku).ok_or(NoPrice)
}

#[step]
async fn charge<S: Payments>(cents: u32, ctx: &Context<S>) -> Result<String, Declined> {
    tokio::task::yield_now().await;
    if ctx.state().debit(cents) {
        Ok(format!("paid {cents}"))
    } else {
        Err(Declined)
    }
}

#[pipe]
fn checkout() {
    pipe(validate).then(price).then(charge)
}

#[plugin(error)]
fn fallback(_: NoPrice) -> u32 {
    5
}

type Remaining = Either<Either<Invalid, Infallible>, Declined>;
fn explain(error: ConveeError<Remaining>) -> &'static str {
    match error.domain().unwrap() {
        Either::Left(Either::Left(Invalid)) => "no item",
        Either::Left(Either::Right(impossible)) => match *impossible {},
        Either::Right(Declined) => "declined",
    }
}

#[tokio::test]
async fn a_local_recovery_changes_only_one_of_three_error_paths() {
    let ctx = Context::with_capture(Shop(Mutex::new(20)), Capture::All);
    let resilient = checkout
        .steps()
        .price()
        .with_plugin(fallback)
        .steps()
        .price()
        .with_plugin(plugin().on_output(|n: u32| n + 1));
    assert_eq!(
        explain(resilient.run_with(&ctx, " ".into()).await.unwrap_err()),
        "no item"
    );
    assert_eq!(
        explain(resilient.run_with(&ctx, "b".into()).await.unwrap_err()),
        "declined"
    );
    assert_eq!(
        resilient.run_with(&ctx, "unknown".into()).await.unwrap(),
        "paid 6"
    );
    assert_eq!(ctx.output_of(&price).as_deref(), Some(&6));
    assert_eq!(
        checkout
            .run_with(&ctx, "unknown".into())
            .await
            .unwrap_err()
            .domain(),
        Some(&Either::Left(Either::Right(NoPrice)))
    );
    assert_eq!(
        checkout.run_with(&ctx, " a ".into()).await.unwrap(),
        "paid 12"
    );
    assert_eq!(*ctx.state().0.lock().unwrap(), 2);
    assert!(checkout.steps().price().get().plugins().is_empty());
}
