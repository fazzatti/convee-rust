#![cfg(feature="tokio")]
use convee::prelude::*;
use std::{sync::{Arc,atomic::{AtomicUsize,Ordering::SeqCst}},time::Duration};
use tokio::sync::{Notify,Semaphore};

#[tokio::test]
async fn fifo_skips_saturated_groups_and_keeps_slots_during_task_cleanup(){
    let released=Arc::new(Semaphore::new(0));
    let cleanup=Arc::new(Notify::new());
    let started=Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen=started.clone();
    let gate=released.clone();
    let entered=cleanup.clone();
    let slow=step(move |n:u32|{seen.lock().unwrap().push(n);n})
        .as_async()
        .with_plugin(plugin().async_finally(move|_:Context|{
            let (entered,gate)=(entered.clone(),gate.clone());
            async move{
                entered.notify_one();
                gate.acquire().await.unwrap().forget();
                Ok::<_,()>(())
            }
        }));
    let next=started.clone();
    let all_fast=Arc::new(Notify::new());
    let pending=all_fast.clone();
    let fast=step(move|n:u32|{
        next.lock().unwrap().push(n);
        if n==6 {pending.notify_one()}
        n
    });
    let batch=concurrent((task(slow).concurrency(1),fast))
        .concurrency(2).capacity_scope(CapacityScope::Shared).max_pending(6)
        .split(|(a,b),_:()|([a.job(1),a.job(2),a.job(3)],[b.job(4),b.job(5),b.job(6)]))
        .join(|(slow,fast)|[slow,fast]);
    let run=batch.start(&Context::new(()),());
    tokio::time::timeout(Duration::from_secs(5),async{
        cleanup.notified().await;
        all_fast.notified().await;
    }).await.unwrap();
    assert_eq!(*started.lock().unwrap(),[1,4,5,6]);
    assert_eq!(batch(()).await.unwrap_err().domain().unwrap().code,"CNC_CAPACITY");
    released.add_permits(3);
    assert_eq!(run.await.unwrap(),[[1,2,3],[4,5,6]]);
    assert_eq!(*started.lock().unwrap(),[1,4,5,6,2,3]);
}

#[tokio::test(flavor="multi_thread",worker_threads=4)]
async fn concurrent_batches_at_the_pending_boundary_admit_atomically(){
    let hits=Arc::new(AtomicUsize::new(0));
    let permit=Arc::new(Semaphore::new(0));
    let count=hits.clone();
    let hold=permit.clone();
    let task=async_step(move|n:u32|{
        let hold=hold.clone();
        let count=count.clone();
        async move{
            count.fetch_add(1,SeqCst);
            hold.acquire().await.unwrap().forget();
            Ok::<_,()>(n)
        }
    });
    let batch=concurrent(task).capacity_scope(CapacityScope::Shared)
        .max_pending(32).concurrency(32)
        .split(|slot, key:u32|[slot.job(key),slot.job(key+100)])
        .join(|row|row);
    let runs=(0..64).map(|i|batch.start(&Context::new(()),i)).collect::<Vec<_>>();
    let mut ready=futures::stream::FuturesUnordered::from_iter(runs);
    use futures::StreamExt;
    tokio::time::timeout(Duration::from_secs(10),async{
        for _ in 0..48 {
            assert_eq!(ready.next().await.unwrap().unwrap_err().domain().unwrap().code,"CNC_CAPACITY");
        }
        while hits.load(SeqCst)!=32 {tokio::task::yield_now().await}
    }).await.unwrap();
    assert_eq!(hits.load(SeqCst),32);
    permit.add_permits(32);
    let mut successful=std::collections::HashSet::new();
    while let Some(row)=ready.next().await{
        let [a,b]=row.unwrap();
        assert!(successful.insert(a));
        assert_eq!(b,a+100);
    }
    assert_eq!(successful.len(),16);
    assert_eq!(hits.load(SeqCst),32);
    permit.add_permits(2);
    assert_eq!(batch(7).await.unwrap(),[7,107]);
}

#[tokio::test]
async fn vector_at_default_limit_and_one_over_have_exact_execution_counts(){
    let calls=Arc::new(AtomicUsize::new(0));
    let count=calls.clone();
    let unit=async_step(move|n:u32|{
        count.fetch_add(1,SeqCst);
        async move{
            if n.is_multiple_of(3){tokio::task::yield_now().await}
            Ok::<_,()>(n*n)
        }
    });
    let total=concurrent(unit)
        .split(|g,n:u32|(0..n).map(|i|g.job(i)).collect::<Vec<_>>())
        .join(|rows|rows);
    assert_eq!(total(1025).await.unwrap_err().domain().unwrap().code,"CNC_CAPACITY");
    assert_eq!(calls.load(SeqCst),0);
    let values=total(1024).await.unwrap();
    assert_eq!(values,(0..1024).map(|n|n*n).collect::<Vec<u32>>());
    assert_eq!(calls.load(SeqCst),1024);
}

#[cfg(feature="parallel")]
#[tokio::test(flavor="multi_thread",worker_threads=2)]
async fn seven_slots_execute_twenty_rows_without_a_pairing_barrier(){
    use std::sync::{Condvar,Mutex};
    use std::thread;
    struct Progress {
        a:usize,
        b:usize,
        finished_b:usize,
        release_a:bool,
        a_threads:std::collections::HashSet<thread::ThreadId>,
        b_threads:std::collections::HashSet<thread::ThreadId>,
    }
    let progress=Arc::new((Mutex::new(Progress{
        a:0,b:0,finished_b:0,release_a:false,a_threads:Default::default(),b_threads:Default::default()
    }),Condvar::new()));
    let left=progress.clone();
    let first=worker(step(move|n:u16|{
        let (lock,gate)=&*left;
        let mut counts=lock.lock().unwrap();
        counts.a+=1;
        counts.a_threads.insert(thread::current().id());
        gate.notify_all();
        let (_counts,timeout)=gate.wait_timeout_while(counts,Duration::from_secs(10),|p|!p.release_a).unwrap();
        assert!(!timeout.timed_out());
        n*2
    })).count(3);
    let right=progress.clone();
    let second=worker(step(move|n:u16|{
        let (lock,gate)=&*right;
        let mut counts=lock.lock().unwrap();
        counts.b+=1;
        counts.b_threads.insert(thread::current().id());
        gate.notify_all();
        let (mut counts,timeout)=gate.wait_timeout_while(counts,Duration::from_secs(10),|p|p.a<3||p.b<4).unwrap();
        assert!(!timeout.timed_out());
        counts.finished_b+=1;
        if counts.finished_b==20{
            // All titles finished while the first three counts remained occupied.
            assert_eq!(counts.a,3);
            counts.release_a=true;
            gate.notify_all();
        }
        format!("document-{n}")
    })).count(4);
    let labels=parallel((first,second))
        .split(|(a,b),n:u16|(0..n).map(|i|(a.job(i),b.job(i))).collect::<Vec<_>>())
        .join(|rows|rows);
    let rows=labels(20).await.unwrap();
    let expected=(0u16..20).map(|i|(2*i,format!("document-{i}"))).collect::<Vec<_>>();
    assert_eq!(rows,expected);
    let counts=progress.0.lock().unwrap();
    assert_eq!((counts.a,counts.b),(20,20));
    assert_eq!((counts.a_threads.len(),counts.b_threads.len()),(3,4));
    assert!(counts.a_threads.is_disjoint(&counts.b_threads));
}

#[cfg(feature="parallel")]
#[tokio::test]
async fn shared_generation_stays_open_until_the_last_overlapping_invocation_leaves(){
    use convee::ownership::Phase as Lifecycle;
    let start=Arc::new([Notify::new(),Notify::new()]);
    let release=Arc::new([Notify::new(),Notify::new()]);
    let (starts,gates)=(start.clone(),release.clone());
    let unit=async_step(move |index:usize|{
        let (starts,gates)=(starts.clone(),gates.clone());
        async move{
            starts[index].notify_one();
            gates[index].notified().await;
            Ok::<_,()>(index)
        }
    });
    let owner=parallel(worker(unit).count(2))
        .split(|g,index:usize|g.job(index))
        .join(|value|value)
        .persistent(Policy::default().reopen_on_use(true));
    let run=owner.step();
    let first=tokio::spawn(run(0));
    let second=tokio::spawn(run(1));
    tokio::time::timeout(Duration::from_secs(10),async{
        start[0].notified().await;
        start[1].notified().await;
    }).await.unwrap();
    assert_eq!(owner.status().generation,1);
    assert_eq!(owner.status().active,2);
    release[1].notify_one();
    assert_eq!(second.await.unwrap().unwrap(),1);
    assert_eq!(owner.status().active,1);
    assert_eq!(owner.status().phase,Lifecycle::Open);
    let mut close=Box::pin(owner.close());
    assert!(futures::poll!(&mut close).is_pending());
    assert_eq!(owner.status().phase,Lifecycle::Closing);
    assert!(run(1).await.is_err());
    release[0].notify_one();
    assert_eq!(first.await.unwrap().unwrap(),0);
    close.await.unwrap();
    assert_eq!(owner.status().active,0);
    owner.ready().await.unwrap();
    assert_eq!(owner.status().generation,2);
    owner.dispose().await.unwrap();
    assert_eq!(owner.status().phase,Lifecycle::Closed);
}
