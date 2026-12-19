// One event models one setup attempt or one invocation of an export.
// Outstanding invocations are serialized by the session mutex.
module Guest {
  function Hex(n: nat): string
    requires n < 256
  {
    var digits := "0123456789abcdef";
    [digits[n/16],digits[n%16]]
  }

  lemma AssetByte(n: nat)
    requires n < 256
    ensures |Hex(n)| == 2
    ensures Hex(n)[0] == "0123456789abcdef"[n/16]
    ensures Hex(n)[1] == "0123456789abcdef"[n%16]
    ensures (n/16)*16+n%16 == n
  {}

  datatype Check = Oversize | Mismatch | Accepted

  function CheckSource(size: nat, bound: nat, configured: bool, agrees: bool): Check {
    if size > bound then Oversize else if configured && !agrees then Mismatch else Accepted
  }

  lemma LoadPolicy(size: nat, bound: nat, configured: bool, agrees: bool)
    ensures CheckSource(size,bound,configured,agrees) == Accepted <==>
      size <= bound && (!configured || agrees)
    ensures size > bound ==> CheckSource(size,bound,configured,agrees) == Oversize
    ensures size <= bound && configured && !agrees ==> CheckSource(size,bound,configured,agrees) == Mismatch
  {}

  datatype Status = Cold | Live | Retired | Unavailable
  datatype Event = Prepare(ok: bool, rollbackOk: bool) | Invoke(trap: bool, declared: bool, releaseOk: bool)
  datatype Result = Ready | Returned | ApplicationError | Fault | CleanupError | Rejected | InitError
  datatype State = Session(status: Status, restarts: nat, calls: nat, disposals: nat, poisoned: bool)
  datatype Transition = Move(state: State, result: Result)

  predicate Safe(s: State, limit: nat) {
    s.restarts <= limit && s.disposals <= s.calls &&
    (s.poisoned ==> s.status == Unavailable) &&
    (s.status == Cold ==> s.calls == 0 && s.restarts == 0)
  }

  function Start(s: State, limit: nat, ok: bool, rollbackOk: bool): Transition {
    if s.status == Live then Move(s,Ready)
    else if s.status == Unavailable || (s.status == Retired && s.restarts >= limit)
      then Move(s.(status := Unavailable),Rejected)
    else
      var used := if s.status == Cold then s.restarts else s.restarts+1;
      if ok then Move(s.(status := Live, restarts := used),Ready)
      else if !rollbackOk then Move(s.(status := Unavailable, restarts := used, poisoned := true),CleanupError)
      else Move(s.(status := if s.status == Cold || used >= limit then Unavailable else Retired,
                    restarts := used),InitError)
  }

  function Call(s: State, trap: bool, declared: bool, releaseOk: bool): Transition {
    if s.status != Live then Move(s,Rejected)
    else if !trap then Move(s.(calls := s.calls+1),if declared then ApplicationError else Returned)
    else Move(s.(status := if releaseOk then Retired else Unavailable, calls := s.calls+1,
                 disposals := s.disposals+1, poisoned := !releaseOk),
              if releaseOk then Fault else CleanupError)
  }

  function Step(s: State, e: Event, limit: nat): Transition {
    match e
    case Prepare(ok, rollbackOk) => Start(s,limit,ok,rollbackOk)
    case Invoke(trap, declared, releaseOk) => Call(s,trap,declared,releaseOk)
  }

  lemma Invariant(s: State, e: Event, limit: nat)
    requires Safe(s,limit)
    ensures Safe(Step(s,e,limit).state,limit)
    ensures s.calls <= Step(s,e,limit).state.calls <= s.calls + (if e.Invoke? then 1 else 0)
    ensures s.restarts <= Step(s,e,limit).state.restarts <= s.restarts + (if e.Prepare? then 1 else 0)
    ensures s.status == Unavailable ==> Step(s,e,limit) == Move(s,Rejected)
    ensures e.Invoke? && s.status == Live && !e.trap ==>
      Step(s,e,limit).state == s.(calls := s.calls + 1) &&
      Step(s,e,limit).result == (if e.declared then ApplicationError else Returned)
    ensures e.Invoke? && s.status == Live && e.trap ==>
      Step(s,e,limit).state.disposals == s.disposals+1 && Step(s,e,limit).state.status != Live
    ensures Step(s,e,limit).result == CleanupError ==> Step(s,e,limit).state.poisoned
    ensures e.Prepare? && s.status == Cold && !e.ok ==> Step(s,e,limit).state.status == Unavailable
    ensures e.Prepare? && s.status == Retired && s.restarts < limit ==>
      Step(s,e,limit).state.restarts == s.restarts+1
  {}

  function Run(s: State, es: seq<Event>, limit: nat): State
    decreases |es|
  {
    if es == [] then s else Run(Step(s,es[0],limit).state,es[1..],limit)
  }

  function Attempts(es: seq<Event>): nat
    decreases |es|
  {
    if es == [] then 0 else (if es[0].Invoke? then 1 else 0) + Attempts(es[1..])
  }

  lemma BoundedNoReplay(s: State, es: seq<Event>, limit: nat)
    requires Safe(s,limit)
    ensures Safe(Run(s,es,limit),limit)
    ensures s.restarts <= Run(s,es,limit).restarts <= limit
    ensures s.calls <= Run(s,es,limit).calls <= s.calls + Attempts(es)
    ensures s.status == Unavailable ==> Run(s,es,limit) == s
    decreases |es|
  {
    if |es| > 0 {
      Invariant(s,es[0],limit);
      BoundedNoReplay(Step(s,es[0],limit).state, es[1..],limit);
    }
  }

  lemma CleanupFailureIsTerminal(s: State, e: Event, later: seq<Event>, limit: nat)
    requires Safe(s,limit)
    requires Step(s,e,limit).result == CleanupError
    ensures Run(Step(s,e,limit).state,later,limit) == Step(s,e,limit).state
  {
    Invariant(s,e,limit);
    BoundedNoReplay(Step(s,e,limit).state,later,limit);
  }
}
