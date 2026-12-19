module Ownership {
  datatype Phase = Open | Closing | Dormant | Closed
  datatype State = Pool(phase: Phase, active: nat, epoch: nat, generation: nat)
  datatype Event = Enter | Leave | Close | Dispose | Idle(stamp: nat) | Finish(reopen: bool, failed: bool)
  datatype Next = Transition(state: State, terminal: bool, accepted: bool)

  ghost predicate Safe(s: State, terminal: bool) {
    (s.phase in {Dormant,Closed} ==> s.active == 0) &&
    (terminal ==> s.phase in {Closing,Closed}) &&
    (s.active > 0 ==> s.generation > 0)
  }

  function Apply(s: State, terminal: bool, e: Event): Next {
    var noChange := Transition(s,terminal,false);
    match e
    case Enter =>
      if terminal || s.phase !in {Open,Dormant} then noChange
      else Transition(Pool(Open,s.active+1,s.epoch+1,
              if s.generation == 0 || s.phase == Dormant then s.generation+1 else s.generation),false,true)
    case Leave =>
      if s.active == 0 then noChange else Transition(s.(active := s.active-1),terminal,true)
    case Close => if s.phase == Closed then noChange else Transition(s.(phase := Closing),terminal,true)
    case Idle(stamp) =>
      if stamp != s.epoch || s.active != 0 || s.phase == Closed then noChange
      else Transition(s.(phase := Closing),terminal,true)
    case Dispose =>
      Transition(s.(phase := if s.phase == Closed then Closed else Closing),true,true)
    case Finish(reopen,failed) =>
      if s.phase != Closing || s.active > 0 then noChange
      else Transition(s.(phase := if !terminal && reopen && !failed then Dormant else Closed),terminal,true)
  }

  lemma Invariant(s: State, terminal: bool, e: Event)
    requires Safe(s,terminal)
    ensures Safe(Apply(s,terminal,e).state,Apply(s,terminal,e).terminal)
    ensures s.phase == Closed ==> Apply(s,terminal,e).state.phase == Closed
    ensures terminal ==> Apply(s,terminal,e).terminal
    ensures s.active > 0 && e.Finish? ==> !Apply(s,terminal,e).accepted
    ensures e.Enter? && Apply(s,terminal,e).accepted ==> !terminal && s.phase in {Open,Dormant}
    ensures e.Finish? && Apply(s,terminal,e).accepted ==> (Apply(s,terminal,e).state.phase == Dormant
      <==> e.reopen && !terminal && !e.failed)
    ensures Apply(s,terminal,e).state.epoch >= s.epoch
    ensures Apply(s,terminal,e).state.generation >= s.generation
  {}

  function Play(s: State, terminal: bool, events: seq<Event>): Next
    decreases |events|
  {
    if |events| == 0 then Transition(s,terminal,false) else
      var step := Apply(s,terminal,events[0]);
      Play(step.state,step.terminal,events[1..])
  }

  lemma AnySchedule(s: State, terminal: bool, events: seq<Event>)
    requires Safe(s,terminal)
    ensures Safe(Play(s,terminal,events).state,Play(s,terminal,events).terminal)
    ensures terminal ==> Play(s,terminal,events).terminal
    ensures s.phase == Closed ==> Play(s,terminal,events).state.phase == Closed
    ensures Play(s,terminal,events).state.epoch >= s.epoch
    decreases |events|
  {
    if |events| != 0 {
      Invariant(s,terminal,events[0]);
      var step := Apply(s,terminal,events[0]);
      AnySchedule(step.state,step.terminal,events[1..]);
    }
  }

  // An outer lease may span a suspended split. Until this invocation
  // releases it, shutdown cannot finish and a new reservation must fail.
  lemma CloseBeforeReservation(s: State, terminal: bool, shutdown: Event, reopen: bool, failed: bool)
    requires Safe(s,terminal) && s.active > 0
    requires shutdown == Close || shutdown == Dispose
    ensures var stop := Apply(s,terminal,shutdown);
      stop.state.phase == Closing && stop.state.active == s.active &&
      !Apply(stop.state,stop.terminal,Enter).accepted &&
      !Apply(stop.state,stop.terminal,Finish(reopen,failed)).accepted &&
      Apply(stop.state,stop.terminal,Leave).state.active == s.active - 1
  {}

  lemma TimerCannotCrossAdmission(s: State, later: seq<Event>)
    requires Safe(s,false) && s.phase in {Open,Dormant}
    ensures !Apply(Play(Apply(s,false,Enter).state,false,later).state,false,Idle(s.epoch)).accepted
  {
    Invariant(s,false,Enter);
    AnySchedule(Apply(s,false,Enter).state,false,later);
  }

  function Restarts(remaining: nat, failures: seq<bool>): nat
    decreases |failures|
  {
    if failures == [] || remaining == 0 then 0
    else if failures[0] then 1+Restarts(remaining-1,failures[1..])
    else Restarts(remaining,failures[1..])
  }

  lemma ReplacementBudget(limit: nat, failures: seq<bool>)
    ensures Restarts(limit,failures) <= limit
    ensures Restarts(limit,failures) <= |failures|
    decreases |failures|
  {
    if limit > 0 && |failures| != 0 {
      ReplacementBudget(if failures[0] then limit-1 else limit,failures[1..]);
    }
  }
}
