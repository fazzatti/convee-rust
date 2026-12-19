// Convee's driver runs input, body, recovery, output and all finalizers.
// The edge that failed determines whether a recovery hook is eligible.
module Lifecycle {
  datatype Exit = Success | InputError | BodyError | HookError | OutputError
  datatype Decision = Forward | Replace | Recover | Throw
  datatype Phase = Input | Body | Error | Output | Cleanup
  datatype Report = Run(events: seq<Phase>, outcome: Exit)

  function RecoverWith(lane: seq<Decision>): Report
    decreases |lane|
  {
    if lane == [] then Run([], BodyError) else
      var tail := match lane[0]
        case Forward => RecoverWith(lane[1..])
        case Replace => RecoverWith(lane[1..])
        case Recover => Run([], Success)
        case Throw => Run([], HookError);
      Run([Error] + tail.events, tail.outcome)
  }

  function Execute(inputFails: bool, bodyFails: bool, lane: seq<Decision>, outputFails: bool): Report {
    if inputFails then Run([Input], InputError) else
      var after := if bodyFails then RecoverWith(lane) else Run([], Success);
      var prefix := [Input, Body] + after.events;
      if after.outcome != Success then Run(prefix, after.outcome)
      else Run(prefix + [Output], if outputFails then OutputError else Success)
  }

  lemma ErrorLane(lane: seq<Decision>)
    ensures |RecoverWith(lane).events| <= |lane|
    ensures forall i :: 0 <= i < |RecoverWith(lane).events| ==> RecoverWith(lane).events[i] == Error
    ensures RecoverWith(lane).outcome == BodyError <==> (Recover !in lane && Throw !in lane)
    ensures RecoverWith(lane).outcome in {BodyError, HookError, Success}
    ensures |lane| > 0 && lane[0] == Throw ==> RecoverWith(lane) == Run([Error], HookError)
    ensures |lane| > 0 && lane[0] == Recover ==> RecoverWith(lane) == Run([Error], Success)
    decreases |lane|
  {
    if |lane| > 0 {
      assert lane == [lane[0]] + lane[1..];
      ErrorLane(lane[1..]);
      if lane[0] == Forward || lane[0] == Replace {
        var tail := RecoverWith(lane[1..]);
        assert RecoverWith(lane).events == [Error] + tail.events;
        forall i | 0 <= i < |RecoverWith(lane).events|
          ensures RecoverWith(lane).events[i] == Error
        {
          if i > 0 { assert RecoverWith(lane).events[i] == tail.events[i-1]; }
        }
      }
    }
  }

  lemma HookOrder(i: bool, b: bool, lane: seq<Decision>, o: bool)
    ensures Execute(i,b,lane,o).events[0] == Input
    ensures (Body in Execute(i,b,lane,o).events) == !i
    ensures (Error in Execute(i,b,lane,o).events) == (!i && b && lane != [])
    ensures (Output in Execute(i,b,lane,o).events) == (!i && (!b || RecoverWith(lane).outcome == Success))
    ensures (Execute(i,b,lane,o).outcome == Success) == (!i && (!b || RecoverWith(lane).outcome == Success) && !o)
  {
    ErrorLane(lane);
    var trace := RecoverWith(lane).events;
    assert Output !in trace;
    if lane != [] { assert trace[0] == Error; }
  }

  datatype Repair = Value(v: int) | Translation(e: int)
  datatype Resolved = Returned(value: int) | Propagated(error: int) | CleanupOnly

  function TypedRecovery(attempt: Repair, cleanup: seq<int>): Resolved {
    match attempt
      case Value(x) => if cleanup == [] then Returned(x) else CleanupOnly
      case Translation(e) => Propagated(e)
  }

  lemma PreserveCleanup(attempt: Repair, cleanup: seq<int>)
    ensures TypedRecovery(attempt,cleanup).Returned? <==> attempt.Value? && cleanup == []
    ensures attempt.Value? && cleanup != [] ==> TypedRecovery(attempt,cleanup) == CleanupOnly
    ensures attempt.Translation? ==> TypedRecovery(attempt,cleanup) == Propagated(attempt.e)
    ensures attempt.Value? && cleanup == [] ==> TypedRecovery(attempt,cleanup) == Returned(attempt.v)
  {}

  function FailedIndexes(xs: seq<bool>, offset: nat): seq<nat>
    decreases |xs|
  {
    if xs == [] then []
    else (if xs[0] then [offset] else []) + FailedIndexes(xs[1..], offset+1)
  }

  lemma FailureOrder(xs: seq<bool>, offset: nat)
    ensures (FailedIndexes(xs,offset) == []) == (true !in xs)
    ensures forall i :: 0 <= i < |xs| ==> ((offset+i in FailedIndexes(xs,offset)) == xs[i])
    ensures forall n :: n in FailedIndexes(xs,offset) ==> offset <= n < offset+|xs|
    ensures forall i,j :: 0 <= i < j < |FailedIndexes(xs,offset)| ==>
      FailedIndexes(xs,offset)[i] < FailedIndexes(xs,offset)[j]
    decreases |xs|
  {
    if |xs| > 0 {
      FailureOrder(xs[1..],offset+1);
      assert xs == [xs[0]] + xs[1..];
      var tail := FailedIndexes(xs[1..],offset+1);
      var all := FailedIndexes(xs,offset);
      assert offset !in tail;
      forall i | 0 <= i < |xs| ensures ((offset+i in all) == xs[i]) {
        if i > 0 {
          assert xs[i] == xs[1..][i-1];
          assert (offset+1+(i-1) in tail) == xs[1..][i-1];
        }
      }
      forall i,j | 0 <= i < j < |all| ensures all[i] < all[j] {
        if xs[0] {
          assert all[j] == tail[j-1];
          if i > 0 { assert all[i] == tail[i-1]; }
          else { assert tail[j-1] in tail; }
        }
      }
    }
  }

  method Finalize(primary: Exit, failures: seq<bool>) returns (log: seq<nat>, original: Exit, rejected: bool)
    ensures log == FailedIndexes(failures,0)
    ensures original == primary
    ensures rejected == (primary != Success || true in failures)
  {
    original := primary;
    var i := 0;
    log := [];
    while i < |failures|
      invariant 0 <= i <= |failures|
      invariant log + FailedIndexes(failures[i..],i) == FailedIndexes(failures,0)
    {
      assert failures[i..][1..] == failures[i+1..];
      if failures[i] { log := log + [i]; }
      i := i+1;
    }
    assert failures[i..] == [];
    FailureOrder(failures,0);
    rejected := original != Success || |log| > 0;
  }

  // A concrete recovery callback contributes one visit. Output rejection
  // changes the result without replaying output or initiating a second pass.
  lemma ExitTrace(i: bool, b: bool, r: bool, o: bool)
    ensures var lane := [if r then Throw else Recover];
      Execute(i,b,lane,o).events+[Cleanup] ==
        (if i then [Input,Cleanup]
         else if !b then [Input,Body,Output,Cleanup]
         else if r then [Input,Body,Error,Cleanup]
         else [Input,Body,Error,Output,Cleanup])
  {
    assert RecoverWith([Recover]) == Run([Error], Success);
    assert RecoverWith([Throw]) == Run([Error], HookError);
  }
}
