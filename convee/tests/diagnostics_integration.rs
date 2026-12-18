use convee::prelude::*;
use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};

struct Hostile;
impl std::fmt::Debug for Hostile{
    fn fmt(&self,_:&mut std::fmt::Formatter<'_>)->std::fmt::Result{panic!("formatter bug")}
}

#[test]
fn display_panics_never_prevent_cleanup_or_lose_typed_errors(){
    let called=Arc::new(AtomicUsize::new(0));
    let counter=called.clone();
    let failing=try_step(|_:()|Err::<u8,_>(Hostile))
        .with_plugin(plugin().try_finally(move|_:Context|{
            counter.fetch_add(1,Ordering::Relaxed);
            Err(Hostile)
        }));
    let error=failing(()).unwrap_err();
    assert!(error.domain().is_some());
    assert!(error.cleanup[0].cause::<Hostile>().is_some());
    let report=error.report();
    assert_eq!(report.primary.as_deref(),Some("diagnostic unavailable"));
    assert_eq!(report.cleanup[0].message,"diagnostic unavailable");
    assert_eq!(called.load(Ordering::Relaxed),1);
    let panic=try_step(|_:()|->Result<u8,Hostile>{panic!("intentional")});
    assert!(panic(()).unwrap_err().report().primary.unwrap().contains("RT_PANIC"));
}

#[test]
fn the_logging_projection_is_bounded_and_keeps_utf8_intact() {
    let long="🌍".repeat(4000);
    let basic=try_step(|v:String|Err::<String,_>(v)).named(long.clone());
    let mut failure=basic.with_plugin(plugin().named(long.clone()).try_finally(|_:Context|Err("fail")))(long).unwrap_err();
    failure.trace.resize(130,failure.trace[0].clone());
    failure.cleanup.resize(120,failure.cleanup[0].clone());
    let report=failure.report();
    assert_eq!(report.code,"RT_000");
    assert_eq!(report.omitted,50);
    assert_eq!(report.trace.len(),100);
    assert_eq!(report.cleanup.len(),100);
    assert_eq!(report.primary.as_ref().unwrap().chars().count(),1024);
    assert_eq!(report.trace[0].step.chars().count(),1024);
    assert_eq!(report.cleanup[0].frame.plugin.as_ref().unwrap().chars().count(),1024);
    assert_eq!(failure.cleanup.len(),120);
    #[cfg(feature="serde")]
    {
        let encoded=serde_json::to_value(&report).unwrap();
        assert_eq!(encoded["omitted"],50);
        assert_eq!(encoded["cleanup"][0]["frame"]["phase"],"Finally");
    }
}

#[test]
fn failed_formatter_without_overflow_produces_a_safe_placeholder(){
    struct Unprintable;
    impl std::fmt::Debug for Unprintable{
        fn fmt(&self,_:&mut std::fmt::Formatter<'_>)->std::fmt::Result {Err(std::fmt::Error)}
    }
    let bad=try_step(|_:()| Err::<(),_>(Unprintable));
    assert_eq!(bad(()).unwrap_err().report().primary.as_deref(),Some("diagnostic unavailable"));
}
