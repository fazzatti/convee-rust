// The outermost supervised caller owns one draining executor task.
// Parent signals flow toward descendants. Completing a running operation
// releases capacity even when a cancellation becomes the visible outcome.
module Supervision {
  datatype Phase = Pending | Running | Draining | Settled
  datatype Outcome = Value | JobFailure | CallbackFailure | Aborted | Expired | TimerFailure
  datatype Event = Start | Signal(reason: Outcome) | Finish(result: Outcome)
  datatype State = Frame(phase: Phase, outcome: Outcome, starts: nat, finishes: nat)

  predicate Stop(reason: Outcome) {
    reason in {Aborted, Expired, TimerFailure}
  }

  predicate Safe(s: State) {
    s.starts <= 1 && s.finishes <= s.starts &&
    (s.phase == Pending ==> s.starts == 0) &&
    (s.phase in {Running, Draining} ==> s.starts == 1 && s.finishes == 0) &&
    (s.phase == Draining ==> Stop(s.outcome)) &&
    (s.phase == Settled ==> s.starts == s.finishes)
  }

  function Resolve(reason: Outcome, result: Outcome): Outcome {
    if result == CallbackFailure then result else reason
  }

  function Step(s: State, e: Event): State {
    if s.phase == Settled then s else
    match e
    case Start =>
      if s.phase == Pending then Frame(Running, Value, 1, 0) else s
    case Signal(reason) =>
      if !Stop(reason) || s.phase == Draining then s
      else if s.phase == Pending then Frame(Settled, reason, 0, 0)
      else Frame(Draining, reason, s.starts, 0)
    case Finish(result) =>
      if s.phase == Pending then s
      else Frame(Settled, if s.phase == Draining then Resolve(s.outcome, result) else result, s.starts, 1)
  }

  lemma Preserve(s: State, e: Event)
    requires Safe(s)
    ensures Safe(Step(s,e))
    ensures s.phase == Settled ==> Step(s,e) == s
    ensures Step(s,e).starts >= s.starts && Step(s,e).finishes >= s.finishes
    ensures s.phase == Draining && !e.Finish? ==> Step(s,e) == s
    ensures s.phase == Draining && e.Finish? ==>
      Step(s,e).phase == Settled && Step(s,e).finishes == 1 &&
      Step(s,e).outcome == (if e.result == CallbackFailure then CallbackFailure else s.outcome)
    ensures s.phase == Running && e.Signal? && Stop(e.reason) ==>
      Step(s,e).phase == Draining && Step(s,e).finishes == 0
  {}

  function Play(s: State, es: seq<Event>): State
    decreases |es|
  {
    if |es| == 0 then s else Play(Step(s, es[0]), es[1..])
  }

  lemma AllSchedules(s: State, es: seq<Event>)
    requires Safe(s)
    ensures Safe(Play(s,es))
    ensures Play(s,es).starts >= s.starts && Play(s,es).finishes >= s.finishes
    ensures s.phase == Settled ==> Play(s,es) == s
    ensures s.phase == Draining ==>
      (Play(s,es) == s ||
       (Play(s,es).phase == Settled && Play(s,es).finishes == 1 &&
        Play(s,es).outcome in {s.outcome,CallbackFailure}))
    decreases |es|
  {
    if |es| != 0 {
      Preserve(s, es[0]);
      AllSchedules(Step(s, es[0]), es[1..]);
    }
  }

  function Tasks(requests: seq<bool>, existing: bool): nat
    decreases |requests|
  {
    if |requests| == 0 then 0
    else (if requests[0] && !existing then 1 else 0) +
         Tasks(requests[1..], existing || requests[0])
  }

  lemma SingleTask(requests: seq<bool>, existing: bool)
    ensures Tasks(requests,existing) == (if existing || true !in requests then 0 else 1)
    decreases |requests|
  {
    if |requests| > 0 {
      assert requests == [requests[0]] + requests[1..];
      TasksHead(requests[0], requests[1..]);
      SingleTask(requests[1..], existing || requests[0]);
    }
  }

  lemma TasksHead(first: bool, rest: seq<bool>)
    ensures true in ([first]+rest) <==> first || true in rest
  {}

  // A callback may start an independent invocation with the same context.
  // Its caller can abandon that future while the previous task remains alive.
  lemma DrainOwnership(requests: seq<bool>, linked: bool, parent: bool)
    ensures !linked ==> Tasks(requests,linked && parent) == Tasks(requests,false)
    ensures linked && parent ==> Tasks(requests,linked && parent) == 0
    ensures true in requests && (!linked || !parent) ==> Tasks(requests,linked && parent) == 1
  {
    SingleTask(requests,linked && parent);
    SingleTask(requests,false);
  }

  lemma DescendantOnly(ancestors: seq<bool>, path: seq<bool>, sibling: seq<bool>)
    requires true !in ancestors && true !in sibling
    ensures true in (ancestors + [true] + path)
    ensures true !in (ancestors + sibling)
  {}
}
