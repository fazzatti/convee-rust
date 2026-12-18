use super::*;

#[kani::proof]
fn only_fresh_occurrences_fit_in_the_plan(){
    let (owner,other,index,limit)=kani::any();
    match occurrence(owner,other,index,limit){
        Admission::Stale=>assert_ne!(owner,other),
        Admission::Full=>{assert_eq!(owner,other);assert!(index>=limit)},
        Admission::Accepted=>{
            assert_eq!(owner,other);
            assert!(index+1<=limit);
            assert_eq!(release(index+1),index);
        }
    }
}

#[kani::proof]
#[kani::unwind(6)]
fn dispatch_is_fifo_among_eligible_jobs(){
    let eligible:[bool;5]=kani::any();
    let index=select(eligible,|b|b);
    for pos in 0..5{
        if eligible[pos]{assert!(index.is_some_and(|n|n<=pos))}
    }
    if let Some(i)=index{
        assert!(i<5);
        assert!(eligible[i]);
    }
}

#[kani::proof]
fn moving_from_queue_to_running_and_settling_conserves_occupancy(){
    let (queued,running,local,pending,global,limit):(usize,usize,usize,usize,usize,usize)=kani::any();
    kani::assume(queued>0 && local<=running && fits(running,queued,pending));
    if eligible(running,global,local,limit){
        let next_running=running+1;
        let next_local=local+1;
        let next_queued=release(queued);
        assert_eq!(next_running+next_queued,queued+running);
        assert!(next_local<=next_running && next_local<=limit);
        assert!(next_running<=global && next_running+next_queued<=pending);
        assert_eq!(release(next_local),local);
        assert_eq!(release(next_running),running);
        assert_eq!(release(next_running)+next_queued+1,running+queued);
    }
}

#[kani::proof]
fn cancellation_never_frees_running_capacity_twice(){
    let (queued,running,pending):(usize,usize,usize)=kani::any();
    kani::assume(queued>0 && fits(queued,running,pending));
    let remaining=release(queued);
    assert!(remaining+running<pending);
    assert_eq!(running+remaining+1,running+queued);
    assert!(fits(remaining+running,1,pending));
}
