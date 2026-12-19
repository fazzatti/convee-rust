// These laws compare two independently authored definitions. The TS modules
// come from the pinned production translations and composition tests. Native
// models describe decisions exercised in Rust by the Kani harnesses.
module Agreement {
  import S = Scheduling
  import A = TSScheduling
  import I = TSInvocation
  import L = Lifecycle
  import C = Context
  import X = TSContext
  import P = Composition
  import R = TSRegistrations
  import D = TSPipe
  import B = Batch
  import J = TSBatch
  import O = Ownership
  import H = TSOwnership
  import W = Worker
  import G = Guest
  import F = TSRouting
  import T = TSPluginTarget
  import E = TSLimits
  import K = TSCatalogIdentity
  import V = TSDigest
  import M = Reports

  lemma Totals(counts: seq<nat>)
    ensures A.Total(counts) == S.Sum(counts)
    decreases |counts|
  {
    if |counts| > 0 { Totals(counts[1..]); }
  }

  lemma Admission(counts: seq<nat>, limits: seq<nat>, cap: nat, total: nat, q: nat, n: nat)
    requires S.Fits(counts,limits,total,q,cap)
    requires cap <= 9007199254740991 && n <= 9007199254740991
    ensures var current := A.occupancy(q,S.Sum(counts));
      var fits := S.Fits(counts,limits,total,q+n,cap);
      A.fitsCapacity(current,n,cap) == fits &&
        A.admittedOccupancy(current,n,cap) == (if fits then S.Sum(counts)+q+n else -1)
  {
    S.Admit(counts,limits,total,q,cap,n);
    A.AdmitOrCancel(q,S.Sum(counts),n,0,cap);
  }

  lemma Start(counts: seq<nat>, limits: seq<nat>, cap: nat, total: nat, q: nat, k: nat)
    requires S.Fits(counts,limits,total,q,cap) && cap <= 9007199254740991
    requires k < |counts| && counts[k] < limits[k] && S.Sum(counts) < total && q > 0
    ensures counts[k] <= S.Sum(counts)
    ensures var nextCounts := counts[k := counts[k]+1];
      A.dispatchCounts(q,S.Sum(counts),counts[k]) == A.RunningCounts(S.Sum(nextCounts),nextCounts[k])
  {
    Totals(counts);
    S.Change(counts,k,counts[k]+1);
    S.Dispatch(counts,limits,total,q,cap,k);
    A.StartAndSettle(q,counts,k,cap,limits[k]);
  }

  lemma Release(counts: seq<nat>, limits: seq<nat>, cap: nat, total: nat, q: nat, k: nat)
    requires S.Fits(counts,limits,total,q,cap) && cap <= 9007199254740991
    requires k < |counts| && counts[k] > 0
    ensures counts[k] <= S.Sum(counts)
    ensures var nextCounts := counts[k := counts[k]-1];
      A.settleCounts(S.Sum(counts),counts[k]) == A.RunningCounts(S.Sum(nextCounts),nextCounts[k])
  {
    Totals(counts);
    S.Change(counts,k,counts[k]-1);
    S.Settle(counts,limits,total,q,cap,k);
    A.SettleAny(q,counts,k,cap);
  }

  method First(queue: seq<bool>, offset: nat) returns (ts: int, native: nat)
    requires offset <= |queue|
    ensures ts == (if native+offset == |queue| then -1 else native+offset)
  {
    ts := I.firstEligible(queue,offset,(x: bool) => x);
    native := S.Choose(queue[offset..]);
    if ts != -1 && ts < native+offset {
      assert queue[offset..][ts-offset] == queue[ts];
      assert !queue[offset..][ts-offset];
    }
    if native+offset < |queue| && (ts == -1 || native+offset < ts) {
      assert queue[offset..][native] == queue[offset+native];
      assert !queue[offset+native];
    }
  }

  function Label(level: C.Level): string {
    if level.All? then "all" else if level.Outputs? then "outputs" else "none"
  }

  lemma Projection(level: C.Level, id: nat, i: int, o: int, e: int)
    ensures var ts := X.Completed(Label(level),[i],o,e);
      var rust := C.Project(C.Scope(id,C.Saved(i),C.Saved(o),C.Saved(e)),level);
      (ts.input.Some? == rust.input.Saved?) &&
      (ts.output.Some? == rust.output.Saved?) &&
      (ts.error.Some? == rust.error.Saved?) &&
      (ts.input.Some? ==> ts.input.value == [rust.input.value]) &&
      (ts.output.Some? ==> ts.output.value == rust.output.value) &&
      (ts.error.Some? ==> ts.error.value == rust.error.value)
  {
    match level {
      case All =>
      case Outputs =>
      case None =>
    }
  }

  // One recovering or throwing handler corresponds to one reference
  // error phase. Longer handler sequences are checked by Lifecycle.ErrorLane.
  function Names(phases: seq<L.Phase>): seq<string> {
    seq(|phases|, k requires 0 <= k < |phases| =>
      match phases[k] case Input => "input" case Body => "run"
        case Error => "error" case Output => "output" case Cleanup => "finally")
  }

  lemma Trace(i: bool, b: bool, r: bool, o: bool)
    ensures var lane := [if r then L.Decision.Throw else L.Decision.Recover];
      I.Trace(I.WorkPhase.input,i,b,r,o) == Names(L.Execute(i,b,lane,o).events+[L.Phase.Cleanup])
  {
    I.InvocationTrace(i,b,r,o);
    L.ExitTrace(i,b,r,o);
    assert Names([L.Phase.Input,L.Phase.Cleanup]) == ["input","finally"];
    assert Names([L.Phase.Input,L.Phase.Body,L.Phase.Output,L.Phase.Cleanup]) == ["input","run","output","finally"];
    assert Names([L.Phase.Input,L.Phase.Body,L.Phase.Error,L.Phase.Cleanup]) == ["input","run","error","finally"];
    assert Names([L.Phase.Input,L.Phase.Body,L.Phase.Error,L.Phase.Output,L.Phase.Cleanup]) == ["input","run","error","output","finally"];
  }

  method Finish(primary: L.Exit, failures: seq<bool>) returns (log: seq<nat>, rejected: bool)
    ensures rejected == !I.completionDisposition(primary != L.Exit.Success,|log|).return_?
    ensures log == L.FailedIndexes(failures,0)
    ensures var earlier := if primary.Success? then I.Option.None else I.Option.Some(0);
      I.orderedFailures(earlier,log) == (if primary.Success? then [] else [0]) + log
  {
    var original: L.Exit;
    log, original, rejected := L.Finalize(primary,failures);
    L.FailureOrder(failures,0);
    assert (log == []) == (true !in failures);
  }

  // Both logs are strictly increasing and select exactly the failed
  // occurrences. Equality must preserve repetitions of the same hook.
  lemma SamePositions(x: seq<int>, y: seq<int>)
    requires forall i, j :: 0 <= i < j < |x| ==> x[i] < x[j]
    requires forall i, j :: 0 <= i < j < |y| ==> y[i] < y[j]
    requires forall v :: (v in x) == (v in y)
    ensures x == y
    decreases |x|
  {
    if |x| == 0 {
      if |y| > 0 { assert y[0] in y; }
      assert x == [] && y == [];
    } else {
      assert x[0] in x && x[0] in y;
      var a :| 0 <= a < |y| && y[a] == x[0];
      assert y[0] in y && y[0] in x;
      var b :| 0 <= b < |x| && x[b] == y[0];
      if a > 0 { assert y[0] < y[a]; }
      if b > 0 { assert x[0] < x[b]; }
      assert x[0] == y[0];
      assert x == [x[0]] + x[1..];
      assert y == [y[0]] + y[1..];
      forall i,j | 0 <= i < j < |x[1..]| ensures x[1..][i] < x[1..][j] {
        assert x[i+1] < x[j+1];
      }
      forall i,j | 0 <= i < j < |y[1..]| ensures y[1..][i] < y[1..][j] {
        assert y[i+1] < y[j+1];
      }
      if x[0] in x[1..] {
        var i :| 0 <= i < |x[1..]| && x[1..][i] == x[0];
        assert x[0] < x[i+1];
      }
      if y[0] in y[1..] {
        var i :| 0 <= i < |y[1..]| && y[1..][i] == y[0];
        assert y[0] < y[i+1];
      }
      forall v: int ensures (v in x[1..]) == (v in y[1..]) {
        assert (v in x) == (v in y);
      }
      SamePositions(x[1..],y[1..]);
    }
  }

  method FinalizerLog(primary: L.Exit, faults: seq<bool>)
      returns (ts: seq<int>, rust: seq<nat>, rejected: bool)
    ensures ts == rust
    ensures rejected == (primary != L.Exit.Success || true in faults)
  {
    ts := I.VisitFinalizers(faults,(fails: bool) => fails);
    var original: L.Exit;
    rust, original, rejected := L.Finalize(primary,faults);
    L.FailureOrder(faults,0);
    forall v: int ensures (v in ts) == (v in rust) {
      if v in ts {
        var k :| 0 <= k < |ts| && ts[k] == v;
        assert 0 <= v < |faults| && faults[v];
      }
      if v in rust {
        assert 0 <= v < |faults| && faults[v];
      }
    }
    SamePositions(ts,rust);
  }

  lemma Selection(regs: seq<P.Hook>, removed: set<nat>)
    ensures R.Select(regs,(h: P.Hook) => h.id !in removed) == P.Keep(regs,removed)
    decreases |regs|
  {
    if |regs| != 0 { Selection(regs[1..],removed); }
  }

  method Assemble(left: seq<P.Hook>, right: seq<P.Hook>, removed: set<nat>) returns (selected: seq<P.Hook>)
    ensures selected == P.Keep(left,removed)+P.Keep(right,removed)
  {
    selected := R.Selected(R.registrationsForRun(left,right),(h: P.Hook) => h.id !in removed);
    Selection(left+right,removed);
    P.StableConcatenation(left,right,removed);
  }

  lemma Arguments(x: int, xs: seq<int>)
    ensures I.inputAction(false,1).wrap? && D.Transport(D.Outcome.Scalar(x)) == [x]
    ensures I.inputAction(true,|xs|).spread? && D.Transport(D.Outcome.Tuple(xs)) == xs
  {}

  // Compare the complete scalar fold. Rust retains a typed error while
  // the reference method records only that the child failed.
  function Encode(outcome: P.Out): D.Outcome<int> {
    if outcome.Failed? then D.Outcome.Failure else D.Outcome.Scalar(outcome.v)
  }

  function Lift(f: int -> P.Out): seq<int> -> D.Outcome<int> {
    (args: seq<int>) => if |args| == 1 then Encode(f(args[0])) else D.Outcome.Failure
  }

  function Adapters(edges: seq<int -> P.Out>): seq<seq<int> -> D.Outcome<int>> {
    seq(|edges|, i requires 0 <= i < |edges| => Lift(edges[i]))
  }

  lemma Prefix(edges: seq<int -> P.Out>, input: int,
               calls: seq<seq<int>>, results: seq<D.Outcome<int>>)
    requires D.Chained(calls,results) && 0 < |calls| <= |edges|
    requires calls[0] == [input]
    requires forall i :: 0 <= i < |calls| ==> results[i] == Adapters(edges)[i](calls[i])
    ensures P.Chain(edges[..|calls|-1],P.Out.Value(input)).Value?
    ensures Encode(P.Chain(edges[..|calls|],P.Out.Value(input))) == results[|calls|-1]
    decreases |calls|
  {
    var k := |calls|-1;
    var initial := P.Out.Value(input);
    var prior := P.Chain(edges[..k],initial);
    if k == 0 {
      assert edges[..k] == [];
    } else {
      assert D.Chained(calls[..k],results[..k]);
      assert calls[..k][0] == calls[0];
      forall i | 0 <= i < k ensures results[..k][i] == Adapters(edges)[i](calls[..k][i]) {
        assert calls[..k][i] == calls[i] && results[..k][i] == results[i];
      }
      Prefix(edges,input,calls[..k],results[..k]);
      assert Encode(prior) == results[k-1];
      assert !results[k-1].Failure?;
      assert calls[k] == D.Transport(results[k-1]);
    }
    assert prior.Value? && calls[k] == [prior.v];
    assert edges[..k+1] == edges[..k]+[edges[k]];
    P.Append(edges[..k],[edges[k]],initial);
    assert P.Chain([edges[k]],prior) == edges[k](prior.v);
    assert results[k] == Lift(edges[k])(calls[k]);
  }

  lemma EarliestStop(edges: seq<int -> P.Out>, x: P.Out, a: nat, b: nat)
    requires a <= |edges| && 0 < b <= |edges|
    requires a < |edges| ==> P.Chain(edges[..a],x).Failed?
    requires P.Chain(edges[..b-1],x).Value?
    ensures b <= a
  {
    if a < b {
      assert edges[..b-1] == edges[..a] + edges[a..b-1];
      P.Append(edges[..a],edges[a..b-1],x);
      assert P.Chain(edges[a..b-1],P.Chain(edges[..a],x)) == P.Chain(edges[..a],x);
    }
  }

  method Pipeline(edges: seq<int -> P.Out>, input: int)
      returns (calls: seq<seq<int>>, results: seq<D.Outcome<int>>, last: P.Out, visited: nat)
    requires |edges| > 0
    ensures |calls| == |results| == visited && 0 < visited <= |edges|
    ensures results[visited-1] == Encode(last)
    ensures D.Chained(calls,results)
    ensures forall i :: 0 <= i < visited ==>
      (|calls[i]| == 1 && results[i] == Encode(edges[i](calls[i][0])))
  {
    calls, results := D.RunChildren(Adapters(edges),[input]);
    last, visited := P.Run(edges,input);
    assert |calls| > 0;
    Prefix(edges,input,calls,results);
    var initial := P.Out.Value(input);
    var n := |calls|;
    if n < |edges| {
      assert results[n-1].Failure?;
      assert P.Chain(edges[..n],initial).Failed?;
    }
    if visited < n {
      assert last.Failed?;
      assert edges == edges[..visited]+edges[visited..];
      P.Append(edges[..visited],edges[visited..],initial);
      // The native driver exposes its exact stopping prefix.
      assert last == P.Chain(edges[..visited],initial);
      EarliestStop(edges,initial,visited,n);
    }
    if n < visited {
      if last.Value? {
        P.Append(edges[..n],edges[n..],initial);
        assert edges == edges[..n]+edges[n..];
        assert P.Chain(edges[n..],P.Chain(edges[..n],initial)).Failed?;
      } else {
        EarliestStop(edges,initial,n,visited);
      }
    }
    forall i | 0 <= i < n
      ensures |calls[i]| == 1 && results[i] == Encode(edges[i](calls[i][0]))
    {
      if i > 0 {
        ChainedAt(calls,results,i);
        assert results[i-1] == Lift(edges[i-1])(calls[i-1]);
        assert results[i-1].Scalar?;
      }
      assert results[i] == Lift(edges[i])(calls[i]);
    }
  }

  lemma ChainedAt(calls: seq<seq<int>>, results: seq<D.Outcome<int>>, i: nat)
    requires D.Chained(calls,results) && 0 < i < |calls|
    ensures !results[i-1].Failure? && calls[i] == D.Transport(results[i-1])
    decreases |calls|
  {
    if i+1 < |calls| {
      ChainedAt(calls[..|calls|-1],results[..|results|-1],i);
    }
  }

  lemma Target(addressed: bool, target: string, id: string, owner: bool)
    ensures var direct := T.matchesPluginTarget(if addressed then T.Some(target) else T.None,id);
      var parent := F.includesRegistration(if addressed then F.Some(target) else F.None,id,owner);
      direct == (!addressed || target == id) && parent == (direct && (addressed || owner))
  {}

  lemma Collision(parent: string, child: string, present: bool, repeated: bool)
    ensures F.childConflicts(parent,child,present,repeated) == (parent == child || (present && !repeated))
  {}

  function Tree(shape: B.Shape): J.Tree<int> {
    match shape
    case Empty => J.Tree.Empty
    case Job(x) => J.Tree.Leaf(x)
    case Pair(l,r) => J.Tree.Cons(Tree(l),Tree(r))
  }

  lemma Layout(shape: B.Shape)
    ensures B.Width(shape) == J.Size(Tree(shape))
    ensures B.Order(shape) == J.Flatten(Tree(shape))
  {
    match shape {
      case Empty =>
      case Job(_) =>
      case Pair(l,r) => Layout(l); Layout(r);
    }
  }

  lemma Join(shape: B.Shape, offset: nat, tape: seq<int>)
    requires offset + B.Width(shape) <= |tape| <= 4294967295
    ensures offset + J.Size(Tree(shape)) <= |tape|
    ensures J.InBounds(J.NumberLeaves(Tree(shape),offset),|tape|)
    ensures J.Flatten(J.Join(J.NumberLeaves(Tree(shape),offset),tape)) ==
      B.Order(B.Rebuild(shape,tape[offset..offset+B.Width(shape)]))
  {
    Layout(shape);
    J.RoundTrip(Tree(shape),tape,offset);
    B.RoundTripAt(shape,offset,tape);
  }
  function Phase(phase: O.Phase): H.OwnerPhase {
    match phase case Open => H.OwnerPhase.open case Closing => H.OwnerPhase.closing
      case Dormant => H.OwnerPhase.dormant case Closed => H.OwnerPhase.closed
  }

  lemma Lease(s: O.State, terminal: bool)
    requires 0 < s.active <= 9007199254740991
    ensures O.Apply(s,terminal,O.Event.Enter).accepted == H.ownerAccepts(Phase(s.phase),terminal)
    ensures O.Apply(s,terminal,O.Event.Leave).state.active == H.afterRelease(s.active)
  { match s.phase { case Open => case Closing => case Dormant => case Closed => } }

  lemma CloseBeforeReservation(s: O.State, terminal: bool, dispose: bool)
    requires O.Safe(s,terminal) && s.active > 0
    ensures var e := if dispose then O.Event.Dispose else O.Event.Close;
      var stop := O.Apply(s,terminal,e);
      !H.ownerAccepts(Phase(stop.state.phase),stop.terminal) &&
      !O.Apply(stop.state,stop.terminal,O.Event.Enter).accepted
  {
    O.CloseBeforeReservation(s,terminal,if dispose then O.Event.Dispose else O.Event.Close,false,false);
  }

  lemma Close(s: O.State, terminal: bool, reopen: bool, failed: bool)
    requires s.phase.Closing? && s.active == 0
    ensures Phase(O.Apply(s,terminal,O.Event.Finish(reopen,failed)).state.phase) ==
      H.phaseAfterClose(terminal || failed,reopen)
  {}

  lemma Budget(used: nat, limit: nat, faults: seq<bool>)
    requires used <= limit <= 9007199254740991
    requires false !in faults
    ensures H.ChargeFaults(used,limit,|faults|) == used+O.Restarts(limit-used,faults)
    decreases |faults|
  {
    if |faults| > 0 {
      assert faults[0] in faults;
      assert false !in faults[1..];
      Budget(H.nextRestart(used,limit),limit,faults[1..]);
    }
  }

  lemma GuestFailure(s: G.State, trap: bool, clean: bool)
    ensures (G.Call(s,trap,true,clean).result == G.Result.ApplicationError) ==
      H.canClassifyGuestFailure(s.status.Live?,trap)
  {}

  function Host(p: W.Phase): H.HostPhase {
    match p
      case Empty => H.HostPhase.empty
      case Starting => H.HostPhase.loading
      case Replacing => H.HostPhase.loading
      case Ready => H.HostPhase.ready
      case Busy => H.HostPhase.busy
      case Draining => H.HostPhase.busy
      case Failed => H.HostPhase.failed
      case Closed => H.HostPhase.failed
  }

  lemma Dispatch(s: W.Slot, queued: nat)
    ensures W.Transition(s,W.Event.Send).dispatched ==
      H.acceptsRequest(Host(s.phase),H.RequestKind.run)
    ensures (s.phase != W.Phase.Failed ==>
      (W.Transition(s,W.Event.Init).state.phase.Starting? && !s.phase.Starting?) ==
      H.acceptsRequest(Host(s.phase),H.RequestKind.init))
    ensures (W.Transition(s,W.Event.Send).dispatched && queued > 0) ==
      H.mayDispatch(Host(s.phase).failed?,Host(s.phase).ready?,Host(s.phase).busy?,queued)
  {
    match s.phase {
      case Empty => case Starting => case Replacing => case Ready => case Busy =>
      case Draining => case Failed => case Closed =>
    }
  }

  lemma Reply(s: W.Slot, token: nat, active: string, response: string)
    requires (active == response) == (token == s.live)
    ensures W.Transition(s,W.Event.Reply(token)).replied ==
      H.replyBelongs(s.phase.Busy?,H.Option.Some(H.JobId(active)),H.JobId(response))
    ensures s.phase.Busy? && token == s.live ==>
      Host(W.Transition(s,W.Event.Reply(token)).state.phase) == H.afterHostWork(Host(s.phase))
    ensures s.phase.Failed? ==>
      Host(W.Transition(s,W.Event.Reply(token)).state.phase) == H.afterHostWork(Host(s.phase))
  {}

  lemma AssetByte(n: nat)
    requires n < 256
    ensures V.hexByte(n) == G.Hex(n)
  {
    G.AssetByte(n);
    V.hexByte_ensures(n);
    assert V.JSFloorDiv(n,16) == n/16;
    assert V.JSRem(n,16) == n%16;
    var text := V.hexByte(n);
    assert text[0] == G.Hex(n)[0];
    assert text[1] == G.Hex(n)[1];
    assert text == [text[0],text[1]];
  }

  lemma Catalog(a: M.Key, b: M.Key)
    ensures M.Matches(a,b) == K.sameCatalog(
      K.Identity(a.code,a.domain,K.Some(a.source)),
      K.Identity(b.code,b.domain,K.Some(b.source)))
  {}

  lemma Diagnostics(n: nat)
    requires n <= 4294967295
    ensures E.diagnosticWidth(n) == M.Width(n) == (if n < 100 then n else 100)
    ensures E.diagnosticWidth(n) + (if n > 100 then n-100 else 0) == n
    ensures n > 0 ==> E.remainingVisits(n)+1 == n
  {}
}
