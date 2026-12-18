#![cfg(feature="wasm")]

use convee::{prelude::*,wasm::{Bindings,Fault,Session}};
use std::sync::{Arc,atomic::{AtomicBool,AtomicUsize,Ordering::SeqCst}};
use futures::FutureExt;

#[derive(Clone,Default)]
struct Counts{
    loads:Arc<AtomicUsize>,
    starts:Arc<AtomicUsize>,
    disposals:Arc<AtomicUsize>,
    fail_load:Arc<AtomicBool>,
    fail_start:Arc<AtomicBool>,
    fail_release:Arc<AtomicBool>,
}

struct Instance{
    counts:Counts,
    value:u8,
}

impl Bindings for Counts{
    type Prepared=();
    type Guest=Instance;
    fn prepare(&self)->Result<(),Fault>{
        self.loads.fetch_add(1,SeqCst);
        if self.fail_load.swap(false,SeqCst){return Err(Fault::new("WASM_LOAD","transient"))}
        Ok(())
    }
    fn instantiate(&self,_:&())->Result<Instance,Fault>{
        self.starts.fetch_add(1,SeqCst);
        if self.fail_start.swap(false,SeqCst){return Err(Fault::new("WASM_STARTUP","setup"))}
        Ok(Instance{counts:self.clone(),value:0})
    }
}
impl Session for Instance{
    fn dispose(self)->Result<(),Fault>{
        self.counts.disposals.fetch_add(1,SeqCst);
        if self.counts.fail_release.load(SeqCst){return Err(Fault::new("WASM_CLEANUP","dispose"))}
        Ok(())
    }
}

fn add(s:&mut Instance,delta:u8)->Result<u8,WasmError<u8>>{
    match delta{
        0=>Err(WasmError::Application(0)),
        254=>panic!("unexpected exception"),
        255=>Err(Fault::new("WASM_TRAP","invalid memory").into()),
        _=>{s.value+=delta;Ok(s.value)}
    }
}

#[tokio::test]
async fn code_preparation_is_shared_but_fresh_guests_are_not(){
    let c=Counts::default();
    let module=wasm(c.clone());
    assert_eq!(c.loads.load(SeqCst),0);
    c.fail_load.store(true,SeqCst);
    let failure=module.clone().eager().await.err().unwrap();
    assert_eq!(failure.to_string(),"WASM_LOAD transient");
    let a=module.fresh();
    let b=module.clone().fresh();
    let (one,two)=tokio::join!(a.preload(),b.preload());
    one.unwrap();two.unwrap();
    assert_eq!(c.starts.load(SeqCst),0);
    assert_eq!(c.loads.load(SeqCst),2);
    let increment=a.step("increment",add);
    let observed=c.clone();
    let version=increment.with_plugin(plugin().on_finally(move||{
        assert!(observed.disposals.load(SeqCst)<observed.starts.load(SeqCst))
    }));
    for n in 1..=5{
        assert_eq!(version(n).await.unwrap(),n);
        assert_eq!(c.disposals.load(SeqCst),usize::from(n));
    }
    let trap=b.step("trap",add);
    assert_eq!(trap(255).await.unwrap_err().domain().unwrap().code(),"WASM_TRAP");
    assert_eq!(c.disposals.load(SeqCst),6);
    assert_eq!(c.loads.load(SeqCst),2);
}

#[tokio::test]
async fn persistent_guest_uses_typed_application_errors_and_finite_restart_budget(){
    let c=Counts::default();
    let owner=wasm(c.clone()).max_restarts(2).persistent(Policy::default().reopen_on_use(true));
    owner.ready().await.unwrap();
    let inc=owner.step("add",add);
    let second=owner.step("second",add);
    assert_eq!(inc(2).await.unwrap(),2);
    assert_eq!(second(1).await.unwrap(),3);
    assert_eq!(inc(0).await.unwrap_err().domain(),Some(&WasmError::Application(0)));
    assert_eq!(inc(0).await.unwrap_err().domain().unwrap().code(),"WASM_APPLICATION");
    assert_eq!(inc(1).await.unwrap(),4);
    let recovered=inc.with_plugin(plugin().recover(|_:WasmError<u8>|42));
    assert_eq!(recovered(254).await.unwrap(),42);
    assert_eq!(c.disposals.load(SeqCst),1);
    c.fail_start.store(true,SeqCst);
    assert_eq!(inc(1).await.unwrap_err().domain().unwrap().code(),"WASM_STARTUP");
    assert_eq!(inc(1).await.unwrap(),1);
    assert_eq!(c.starts.load(SeqCst),3);
    assert_eq!(inc(255).await.unwrap_err().domain().unwrap().code(),"WASM_TRAP");
    assert_eq!(inc(1).await.unwrap_err().domain().unwrap().code(),"WASM_UNAVAILABLE");
    assert_eq!(inc(1).await.unwrap_err().domain().unwrap().code(),"WASM_UNAVAILABLE");
    owner.close().await.unwrap();
    assert_eq!(inc(1).await.unwrap(),1);
    assert_eq!(owner.status().generation,2);
    owner.dispose().await.unwrap();
    assert_eq!(inc(1).await.unwrap_err().domain().unwrap().code(),"WASM_CLOSED");
    assert_eq!(owner.preload().await.unwrap_err().code,"WASM_CLOSED");
    assert_eq!(owner.ready().await.unwrap_err().code,"WASM_CLOSED");
}

#[tokio::test]
async fn startup_failure_cleanup_and_terminal_disposal(){
    let c=Counts::default();
    let module=wasm(c.clone());
    c.fail_start.store(true,SeqCst);
    let owner=module.persistent(Policy::default().reopen_on_use(true));
    assert_eq!(owner.ready().await.unwrap_err().code,"WASM_STARTUP");
    assert_eq!(owner.ready().await.unwrap_err().code,"WASM_UNAVAILABLE");
    owner.close().await.unwrap();
    let call=owner.step("increment",add);
    assert_eq!(call(1).await.unwrap(),1);
    c.fail_release.store(true,SeqCst);
    assert_eq!(call(255).await.unwrap_err().domain().unwrap().code(),"WASM_CLEANUP");
    assert_eq!(owner.close().await.unwrap_err().code,"WASM_CLEANUP");
    assert_eq!(call(1).await.unwrap_err().domain().unwrap().code(),"WASM_CLEANUP");
    let fresh=module.fresh().step("increment",add);
    assert_eq!(fresh(1).await.unwrap_err().code(),"RT_000");
    assert_eq!(fresh(255).await.unwrap_err().code(),"RT_000");
    let invalid=module.max_pending(0).persistent(Policy::default());
    assert_eq!(invalid.ready().await.unwrap_err().code,"WASM_CONFIG");
}

#[tokio::test]
async fn own_host_callbacks_cannot_reenter_guest(){
    let owner=Arc::new(wasm(Counts::default()).persistent(Policy::default()));
    let other=owner.clone();
    let nested=owner.step("nested",add);
    let outer=owner.step("reentry",move|_:&mut Instance,_:()|{
        let fail=nested(1).now_or_never().unwrap().unwrap_err();
        assert_eq!(fail.domain().unwrap().code(),"WASM_REENTRANT");
        assert_eq!(other.ready().now_or_never().unwrap().unwrap_err().code,"WASM_REENTRANT");
        assert_eq!(other.close().now_or_never().unwrap().unwrap_err().code,"WASM_REENTRANT");
        assert_eq!(other.dispose().now_or_never().unwrap().unwrap_err().code,"WASM_REENTRANT");
        assert_eq!(other.preload().now_or_never().unwrap().unwrap_err().code,"WASM_REENTRANT");
        Ok::<_,WasmError<u8>>(1)
    });
    assert_eq!(outer(()).await.unwrap(),1);
    owner.dispose().await.unwrap();
}

#[tokio::test]
async fn shared_capacity_spans_outer_hooks_and_close_waits_for_finalizers(){
    let owner=wasm(Counts::default()).max_pending(1).persistent(Policy::default());
    let ready=Arc::new(tokio::sync::Notify::new());
    let gate=Arc::new(tokio::sync::Notify::new());
    let (entered,proceed)=(ready.clone(),gate.clone());
    let other=owner.step("other",add);
    let blocked=owner.step("blocked",add).with_plugin(plugin().async_finally(move |_:Context|{
        let (a,b)=(entered.clone(),proceed.clone());
        async move{a.notify_one();b.notified().await;Ok::<_,()>(())}
    }));
    let running=tokio::spawn(blocked(1));
    ready.notified().await;
    assert_eq!(other(2).await.unwrap_err().domain().unwrap().code(),"WASM_CAPACITY");
    let mut close=Box::pin(owner.close());
    assert!(futures::poll!(&mut close).is_pending());
    assert_eq!(other(1).await.unwrap_err().domain().unwrap().code(),"WASM_CLOSED");
    gate.notify_one();
    assert_eq!(running.await.unwrap().unwrap(),1);
    close.await.unwrap();
    assert_eq!(owner.status().active,0);
}

#[test]
fn retained_step_observes_drop_without_reopening(){
    let retained={
        let owner=wasm(Counts::default()).persistent(Policy::default().reopen_on_use(true));
        owner.step("run",add)
    };
    let e=retained(1).now_or_never().unwrap().unwrap_err();
    assert_eq!(e.domain().unwrap().code(),"WASM_CLOSED");
}
