// Native worker slots use exclusive locks and a fresh one-shot reply per
// request. A token below represents the channel capability, not user input.
// Starting and orphaned requests retain the slot until they drain.
module Worker {
  datatype Phase = Empty | Starting | Replacing | Ready | Busy | Draining | Failed | Closed
  datatype Slot = State(phase: Phase, next: nat, live: nat, remaining: nat, delivered: nat)
  datatype Event = Init | Started | StartFailed | LostDeadline | Send | Reply(token: nat)
                 | Abandon | Drained | Crash | Retire
  datatype Result = Next(state: Slot, dispatched: bool, replied: bool)

  ghost predicate Safe(s: Slot) {
    s.delivered <= s.next &&
    (s.phase in {Busy,Draining} ==> s.live < s.next && s.live+1 == s.next && s.delivered < s.next)
  }

  function Transition(s: Slot, e: Event): Result {
    var skip := Next(s,false,false);
    match e
    case Init =>
      if s.phase == Empty then Next(s.(phase := Starting),false,false)
      else if s.phase == Failed && s.remaining > 0 then
        Next(s.(phase := Replacing, remaining := s.remaining-1),false,false)
      else skip
    case Started =>
      if s.phase in {Starting,Replacing} then Next(s.(phase := Ready),false,false) else skip
    case StartFailed =>
      if s.phase == Starting then Next(s.(phase := Closed),false,false)
      else if s.phase == Replacing then Next(s.(phase := Failed),false,false)
      else skip
    case LostDeadline =>
      if s.phase in {Starting,Replacing} then Next(s.(phase := Closed),false,false) else skip
    case Send =>
      if s.phase == Ready then Next(s.(phase := Busy, live := s.next, next := s.next+1),true,false)
      else skip
    case Reply(token) =>
      if s.phase == Busy && token == s.live then
        Next(s.(phase := Ready, delivered := s.delivered+1),false,true)
      else skip
    case Abandon =>
      if s.phase == Busy then Next(s.(phase := Draining),false,false) else skip
    case Drained =>
      if s.phase == Draining then Next(s.(phase := Failed),false,false) else skip
    case Crash =>
      if s.phase == Busy || s.phase == Ready then Next(s.(phase := Failed),false,false) else skip
    case Retire =>
      if s.phase in {Empty,Ready,Failed} then Next(s.(phase := Closed),false,false) else skip
  }

  lemma Step(s: Slot, e: Event)
    requires Safe(s)
    ensures var t := Transition(s,e);
      Safe(t.state) && t.state.next == s.next + (if t.dispatched then 1 else 0) &&
      t.state.delivered == s.delivered + (if t.replied then 1 else 0) &&
      t.state.remaining <= s.remaining
    ensures Transition(s,e).dispatched <==> e == Send && s.phase == Ready
    ensures Transition(s,e).replied <==> e.Reply? && s.phase == Busy && e.token == s.live
    ensures s.phase == Closed ==> Transition(s,e).state == s
    ensures s.phase == Failed && Transition(s,e).state.phase != Failed ==>
      e == Retire || (e == Init && s.remaining > 0 && Transition(s,e).state.remaining + 1 == s.remaining)
    ensures s.phase == Draining && e != Drained ==> Transition(s,e).state == s
  {
    match e {
      case Init =>
      case Started =>
      case StartFailed =>
      case LostDeadline =>
      case Send =>
      case Reply(_) =>
      case Abandon =>
      case Drained =>
      case Crash =>
      case Retire =>
    }
  }

  function Run(s: Slot, events: seq<Event>): Slot
    decreases |events|
  {
    if events == [] then s else Run(Transition(s,events[0]).state,events[1..])
  }

  // Each next dispatch receives a distinct token even across a replacement.
  lemma Progress(s: Slot, events: seq<Event>)
    requires Safe(s)
    ensures Safe(Run(s,events))
    ensures Run(s,events).remaining <= s.remaining
    ensures Run(s,events).delivered >= s.delivered && Run(s,events).next >= s.next
    ensures s.phase == Closed ==> Run(s,events) == s
    ensures s.phase !in {Busy,Draining} && Run(s,events).phase in {Busy,Draining}
      ==> Run(s,events).live >= s.next
    decreases |events|
  {
    if events != [] {
      Step(s,events[0]);
      var t := Transition(s,events[0]).state;
      Progress(t,events[1..]);
      if t.phase in {Busy,Draining} && s.phase !in {Busy,Draining} {
        assert events[0] == Send;
        assert t.next > s.next;
      }
    }
  }

  lemma NoReplay(s: Slot, later: seq<Event>)
    requires Safe(s) && s.phase == Busy
    ensures var delivered := Transition(s,Reply(s.live));
      delivered.replied && !Transition(Run(delivered.state,later),Reply(s.live)).replied
    ensures var abandoned := Transition(s,Abandon).state;
      !Transition(abandoned,Reply(s.live)).replied &&
      !Transition(Run(Transition(abandoned,Drained).state,later),Reply(s.live)).replied
  {
    Step(s,Reply(s.live));
    var accepted := Transition(s,Reply(s.live)).state;
    Progress(accepted,later);
    Step(Run(accepted,later),Reply(s.live));
    Step(s,Abandon);
    var retired := Transition(s,Abandon).state;
    Step(retired,Drained);
    var drained := Transition(retired,Drained).state;
    Progress(drained,later);
    Step(Run(drained,later),Reply(s.live));
  }

  // A failed first boot is never retried. Only a confirmed failure to
  // replace a previously live slot may spend another replacement attempt.
  lemma Startup(s: Slot, later: seq<Event>)
    requires Safe(s) && s.phase in {Starting,Replacing}
    ensures var lost := Transition(s,LostDeadline).state;
      lost.phase == Closed && Run(lost,later) == lost
    ensures s.phase == Starting ==>
      (var failed := Transition(s,StartFailed).state;
       failed.phase == Closed && Run(failed,later) == failed)
    ensures s.phase == Replacing ==>
      (var retry := Transition(Transition(s,StartFailed).state,Init).state;
       (retry.phase == Replacing) == (s.remaining > 0) &&
       (s.remaining > 0 ==> retry.remaining+1 == s.remaining))
  {
    Step(s,LostDeadline);
    Progress(Transition(s,LostDeadline).state,later);
    if s.phase == Starting {
      Step(s,StartFailed);
      Progress(Transition(s,StartFailed).state,later);
    }
  }

  lemma Reachable()
    ensures var start := State(Empty,0,0,1,0);
      Run(start,[Init,Started,Send]) == State(Busy,1,0,1,0)
    ensures var busy := State(Busy,1,0,1,0);
      Run(busy,[Abandon,Drained,Init]) == State(Replacing,1,0,0,0)
    ensures var retry := State(Replacing,1,0,0,0);
      Run(retry,[Started,Send,Reply(0)]) == State(Busy,2,1,0,0)
    ensures var again := State(Busy,2,1,0,0);
      Run(again,[Reply(1),Retire]) == State(Closed,2,1,0,1)
  {
    assert Run(State(Busy,1,0,1,0),[]) == State(Busy,1,0,1,0);
    assert Run(State(Ready,0,0,1,0),[Send]) == State(Busy,1,0,1,0);
    assert Run(State(Starting,0,0,1,0),[Started,Send]) == State(Busy,1,0,1,0);
    assert Run(State(Failed,1,0,1,0),[Init]) == State(Replacing,1,0,0,0);
    assert Run(State(Draining,1,0,1,0),[Drained,Init]) == State(Replacing,1,0,0,0);
    assert Run(State(Busy,2,1,0,0),[Reply(0)]) == State(Busy,2,1,0,0);
    assert Run(State(Ready,1,0,0,0),[Send,Reply(0)]) == State(Busy,2,1,0,0);
    assert Run(State(Ready,2,1,0,1),[Retire]) == State(Closed,2,1,0,1);
  }
}
