module Scheduling {
  predicate ValidPlan(total: nat, pending: nat, groups: seq<nat>, timed: bool, timeout: nat) {
    total > 0 && pending > 0 && 0 !in groups && (!timed || timeout > 0)
  }

  lemma WarmupPreflight(total: nat, pending: nat, groups: seq<nat>, timed: bool, timeout: nat)
    ensures ValidPlan(total,pending,groups,timed,timeout) ==>
      forall i :: 0 <= i < |groups| ==> groups[i] > 0
    ensures 0 in groups || total == 0 || pending == 0 || (timed && timeout == 0) ==>
      !ValidPlan(total,pending,groups,timed,timeout)
  {}

  function Sum(counts: seq<nat>): nat
    decreases |counts|
  {
    if counts == [] then 0 else counts[0] + Sum(counts[1..])
  }

  lemma Change(counts: seq<nat>, i: nat, n: nat)
    requires i < |counts|
    ensures Sum(counts[i := n])+counts[i] == Sum(counts)+n
    ensures counts[i] <= Sum(counts)
    decreases i
  {
    if i > 0 {
      Change(counts[1..],i-1,n);
      assert counts[i := n][1..] == counts[1..][i-1 := n];
      assert counts[1..][i-1] == counts[i];
    } else { assert counts[i := n][1..] == counts[1..]; }
  }

  ghost predicate Fits(counts: seq<nat>, limits: seq<nat>, global: nat, queued: nat, cap: nat) {
    |limits| == |counts| && (forall i :: 0 <= i < |counts| ==> counts[i] <= limits[i])
    && Sum(counts) <= global && Sum(counts)+queued <= cap
  }

  lemma Dispatch(counts: seq<nat>, limits: seq<nat>, global: nat, queued: nat, cap: nat, i: nat)
    requires Fits(counts,limits,global,queued,cap)
    requires i < |counts| && counts[i] < limits[i] && Sum(counts) < global && queued > 0
    ensures Fits(counts[i := counts[i]+1],limits,global,queued-1,cap)
    ensures Sum(counts[i := counts[i]+1])+queued-1 == Sum(counts)+queued
  {
    Change(counts,i,counts[i]+1);
  }

  lemma Settle(counts: seq<nat>, limits: seq<nat>, global: nat, queued: nat, cap: nat, i: nat)
    requires Fits(counts,limits,global,queued,cap)
    requires i < |counts| && counts[i] > 0
    ensures Fits(counts[i := counts[i]-1],limits,global,queued,cap)
    ensures Sum(counts[i := counts[i]-1])+queued+1 == Sum(counts)+queued
  {
    Change(counts,i,counts[i]-1);
  }

  lemma Admit(counts: seq<nat>, limits: seq<nat>, global: nat, queued: nat, cap: nat, size: nat)
    requires Fits(counts,limits,global,queued,cap)
    ensures Fits(counts,limits,global,queued+size,cap) == (size <= cap - (Sum(counts)+queued))
  {}

  lemma CancelQueued(counts:seq<nat>,limits:seq<nat>,global:nat,queued:nat,cap:nat,n:nat)
    requires Fits(counts,limits,global,queued,cap) && n <= queued
    ensures Fits(counts,limits,global,queued-n,cap)
  {}

  method Choose(queue: seq<bool>) returns (selected: nat)
    ensures selected <= |queue|
    ensures selected < |queue| ==> queue[selected]
    ensures forall k :: 0 <= k < selected ==> !queue[k]
    ensures selected == |queue| <==> true !in queue
  {
    selected := 0;
    while selected < |queue| && !queue[selected]
      invariant selected <= |queue|
      invariant forall k :: 0 <= k < selected ==> !queue[k]
    { selected := selected + 1; }
    if selected < |queue| {assert queue[selected] in queue;}
  }
}
