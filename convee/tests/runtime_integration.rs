use convee::{
    prelude::*,
    runtime::{RuntimeError, Task},
};
use futures::FutureExt;
use std::{sync::Arc, time::Duration};

#[test]
fn runtime_discovery_is_optional() {
    let ctx = Context::new(());
    assert!(matches!(ctx.runtime(), Err(RuntimeError::Missing)));
    assert_eq!(step(|n: u8| n)(3).unwrap(), 3);
    let error = step(|n: u8| n)
        .supervised(&ctx, 3)
        .now_or_never()
        .unwrap()
        .unwrap_err();
    assert_eq!(error.code(), "RT_EXECUTOR");
}

struct Reject(bool);
impl Runtime for Reject {
    fn spawn(&self, _: Task) -> Result<(), RuntimeError> {
        if self.0 {
            Err(RuntimeError::Rejected("busy".into()))
        } else {
            Ok(())
        }
    }
    fn sleep(&self, _: Duration) -> Task {
        Box::pin(std::future::pending())
    }
}

#[test]
fn lost_or_rejected_tasks_do_not_hang() {
    for (reject, reason) in [
        (true, RuntimeError::Rejected("busy".into())),
        (false, RuntimeError::Shutdown),
    ] {
        let rt = Arc::new(Reject(reject));
        let ctx = Context::new(())
            .with_shared_runtime(rt)
            .with_timeout(Duration::from_secs(1));
        let failure = step(|x: u8| x)
            .supervised(&ctx, 1)
            .now_or_never()
            .unwrap()
            .unwrap_err();
        let Some(Cause::Runtime(d)) = failure.cause else {
            panic!()
        };
        assert_eq!(d.cause::<RuntimeError>(), Some(&reason));
    }
}

#[tokio::test]
async fn local_cancellation_does_not_leak_to_siblings() {
    let token = Cancellation::default();
    let a = token.child();
    let b = token.child();
    let ctx = Context::new(()).with_cancellation(a);
    ctx.cancellation().cancel();
    ctx.cancellation().cancelled().await;
    b.check().unwrap();
    tokio::join!(b.cancelled(), async {
        tokio::task::yield_now().await;
        token.cancel()
    });
    b.cancelled().await;
    assert!(b.check().is_err());
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn dropping_waiter_requests_cancellation_and_drains_cleanup() {
    let ctx = Context::new(());
    let rt = ctx.runtime().unwrap();
    rt.sleep(Duration::from_millis(1)).await;
    let start = Arc::new(tokio::sync::Notify::new());
    let finish = Arc::new(tokio::sync::Notify::new());
    let (entered, done) = (start.clone(), finish.clone());
    let unit = async_step(|v: u8| async move { Ok::<_, ()>(v) }).with_plugin(
        plugin()
            .async_input(move |v: u8, c: Context| {
                let entered = entered.clone();
                async move {
                    entered.notify_one();
                    c.cancellation().cancelled().await;
                    Ok::<_, ()>(v)
                }
            })
            .on_finally(move || done.notify_one()),
    );
    let mut waiter = unit.supervised(&ctx, 5);
    tokio::select! {
        _=start.notified()=>{},
        _=&mut waiter=>panic!("unexpected return"),
    }
    drop(waiter);
    tokio::time::timeout(Duration::from_secs(2), finish.notified())
        .await
        .unwrap();
    ctx.check_cancelled().unwrap();
    let success = step(|x: u8| x).with_plugin(plugin().on_output(|x: u8| x + 1));
    assert_eq!(success.supervised(&ctx, 3).await.unwrap(), 4);
}

#[cfg(feature = "smol")]
#[tokio::test]
async fn explicit_smol_executor_overrides_tokio() {
    let ctx = Context::new(()).with_runtime(convee::runtime::Smol);
    ctx.runtime().unwrap().sleep(Duration::from_millis(1)).await;
    let unit = step(|_: ()| std::thread::current().id());
    assert_ne!(
        unit.supervised(&ctx, ()).await.unwrap(),
        std::thread::current().id()
    );
}
