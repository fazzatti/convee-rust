#![cfg(all(feature="parallel",feature="tokio"))]

use convee::prelude::*;
use std::{sync::{Arc,atomic::{AtomicUsize,Ordering}},time::Duration,thread};

#[tokio::test]
async fn worker_state_is_private_and_fresh_per_invocation(){
    let caller=thread::current().id();
    let start=Arc::new(AtomicUsize::new(0));
    let count=start.clone();
    let counter=worker_with(move ||{
        count.fetch_add(1,Ordering::SeqCst);
        let private=std::rc::Rc::new(std::cell::Cell::new(0));
        Ok::<_,()>(move |n:i32,c:&Context|{
            assert_ne!(caller,thread::current().id());
            assert_eq!(c.capture(),Capture::None);
            private.set(private.get()+n);
            Ok::<_,()>(private.get())
        })
    }).count(1);
    let flow=parallel(counter).split(|w,nums:Vec<i32>|nums.into_iter().map(|n|w.job(n)).collect::<Vec<_>>())
        .join(|out|out);
    assert!(flow(vec![]).await.unwrap().is_empty());
    assert_eq!(start.load(Ordering::SeqCst),0);
    for expected in 1..=2{
        assert_eq!(flow(vec![1,2,3]).await.unwrap(),vec![1,3,6]);
        assert_eq!(start.load(Ordering::SeqCst),expected);
    }
}

#[tokio::test]
async fn groups_preserve_order_and_apply_three_separate_plugin_layers(){
    let caller=thread::current().id();
    let inner=step(|s:String|s.len()).with_plugin(plugin().on_output(move|n:usize|{
        assert_ne!(caller,thread::current().id());
        n*2
    }));
    let words=worker(inner).count(3).named("length").with_plugin(plugin().on_input(move|s:String|{
        assert_eq!(caller,thread::current().id());
        s.trim().to_owned()
    }).on_output(|n:usize|n+1));
    let titles=worker(pipe(step(|s:String|s.to_uppercase()))).count(2);
    let flow=parallel((words,titles))
        .split(|(w,t),s:String|(w.job(s.clone()),t.job(s)))
        .join(|(n,title)|format!("{n}/{title}"))
        .with_plugin(plugin().on_output(move|s:String|{
            assert_eq!(thread::current().id(),caller);s+"!"
        }));
    assert_eq!(flow(" ab ".into()).await.unwrap(),"5/ AB !");
}

#[tokio::test]
async fn typed_domain_failure_is_recoverable_without_restarting(){
    let w=worker(try_step(|v:i32|if v==0{Err(5i32)}else{Ok(v)}))
        .max_restarts(0)
        .with_plugin(plugin().recover(|e:WorkerError<i32>|{
            assert_eq!(e.code(),"WRK_TASK");
            let WorkerError::Task(e)=e else{panic!()};
            *e.domain().unwrap()
        }));
    let owner=parallel(w).split(|w,i:i32|w.job(i)).join(|n|n).persistent(Policy::default());
    owner.ready().await.unwrap();
    let run=owner.step();
    assert_eq!(run(0).await.unwrap(),5);
    assert_eq!(run(2).await.unwrap(),2);
    owner.close().await.unwrap();
    assert_eq!(run(3).await.unwrap_err().domain().unwrap().code,"WRK_CLOSED");
}

#[tokio::test]
async fn failed_initialization_disables_only_its_group(){
    let w=worker_with(||Err::<fn(u8,&Context)->Result<u8,()>,_>("setup"));
    let owner=parallel((w,worker(step(|x:u8|x)))).collect()
        .split(|(a,b),i:u8|(if i==0{vec![]}else{vec![a.job(i)]},b.job(i)))
        .join(|(a,b)|(a,b)).persistent(Policy::default());
    assert_eq!(owner.ready().await.unwrap_err().code,"WRK_STARTUP");
    assert_eq!(owner.step()(1).await.unwrap_err().domain().unwrap().code,"WRK_UNAVAILABLE");
    assert_eq!(owner.step()(0).await.unwrap().1.unwrap(),0);
    owner.dispose().await.unwrap();
}

#[tokio::test]
async fn recovery_never_replays_work_and_close_can_reopen(){
    let w=worker(step(|x:i32|{assert!(x>=0);x})).max_restarts(1);
    let owner=parallel(w).collect().split(|w,v:i32|[w.job(v),w.job(5)]).join(|r|r)
        .persistent(Policy::default().reopen_on_use(true));
    let run=owner.step();
    let [failed,completed]=run(-1).await.unwrap();
    assert_eq!(failed.unwrap_err().error.domain().unwrap().code(),"WRK_CRASH");
    assert_eq!(completed.unwrap(),5);
    let [_,failed]=run(-1).await.unwrap();
    assert_eq!(failed.unwrap_err().error.domain().unwrap().code(),"WRK_UNAVAILABLE");
    owner.close().await.unwrap();
    assert_eq!(owner.status().phase,convee::ownership::Phase::Dormant);
    assert_eq!(run(2).await.unwrap()[0].as_ref().unwrap(),&2);
    assert_eq!(owner.status().generation,2);
    owner.dispose().await.unwrap();
    assert!(run(2).await.is_err());
}

#[tokio::test]
async fn deadline_retires_worker_after_drain(){
    let w=worker_with(||Ok::<_,()>(|_:(),c:&Context|{
        while c.check_cancelled().is_ok(){thread::yield_now()}
        Ok::<_,()>(4)
    })).timeout(Duration::from_millis(20)).startup_timeout(Duration::from_secs(2));
    let flow=parallel(w).collect().split(|w,_:()|w.job(())).join(|r|r);
    let err=flow(()).await.unwrap().unwrap_err();
    assert_eq!(err.error.domain().unwrap().code(),"WRK_TIMEOUT");
}
