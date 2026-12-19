module Context {
  datatype Level = None | Outputs | All
  datatype Field = Empty | Saved(value: int)
  datatype View = Scope(id: nat, input: Field, output: Field, error: Field)

  function Project(s: View, level: Level): View {
    Scope(s.id,
      if level == All then s.input else Empty,
      if level == None then Empty else s.output,
      if level == All then s.error else Empty)
  }

  lemma Retention(s: View, level: Level)
    ensures Project(s,level).id == s.id
    ensures Project(Project(s,level),level) == Project(s,level)
    ensures level == None ==> Project(s,level) == Scope(s.id,Empty,Empty,Empty)
    ensures level == Outputs ==> Project(s,level) == Scope(s.id,Empty,s.output,Empty)
    ensures level == All ==> Project(s,level) == s
  {}

  function Record(s: View, level: Level, observed: bool): View {
    Scope(s.id,
      if observed || level == All then s.input else Empty,
      if observed || level != None then s.output else Empty,
      s.error)
  }

  lemma VisiblePayloads(s: View, level: Level, observed: bool)
    ensures observed ==> Record(s, level, observed) == s
    ensures Project(Record(s, level, observed), level) == Project(s, level)
  {}

  // Each successful write creates a new version. A failed gate cannot commit
  // a partial edit and a read never creates a new version.
  datatype Update = Read | Edit(next: int) | Reject(partial: int)
  datatype Versions = Versions(current: int, saved: seq<int>, copies: nat)

  function Gate(v: Versions, change: Update, keep: bool): Versions {
    var prior := if keep then v.saved + [v.current] else v.saved;
    match change
    case Read => Versions(v.current, prior, v.copies)
    case Edit(n) => Versions(n, prior, v.copies + (if keep then 1 else 0))
    case Reject(_) => Versions(v.current, prior, v.copies)
  }

  lemma EffectiveVersion(v: Versions, change: Update, keep: bool)
    ensures Gate(v,change,keep).current == (if change.Edit? then change.next else v.current)
    ensures Gate(v,change,keep).saved == v.saved + (if keep then [v.current] else [])
    ensures Gate(v,change,keep).copies == v.copies + (if change.Edit? && keep then 1 else 0)
  {
    match change
    case Read =>
    case Edit(_) =>
    case Reject(_) =>
  }

  function Walk(v: Versions, gates: seq<Update>): Versions
    decreases |gates|
  {
    if |gates| == 0 || gates[0].Reject? then v
    else Walk(Gate(v,gates[0],true),gates[1..])
  }

  lemma EarlierSnapshotsSurvive(v: Versions, gates: seq<Update>)
    ensures v.saved <= Walk(v,gates).saved
    ensures |gates| > 0 && gates[0].Reject? ==> Walk(v,gates) == v
    ensures |gates| > 0 && !gates[0].Reject? ==> v.saved + [v.current] <= Walk(v,gates).saved
    decreases |gates|
  {
    if |gates| > 0 && !gates[0].Reject? {
      EffectiveVersion(v,gates[0],true);
      EarlierSnapshotsSurvive(Gate(v,gates[0],true),gates[1..]);
      assert v.saved <= v.saved + [v.current];
    }
  }

  function SaveHook(active: View, failure: Field, level: Level): View {
    var selected := if failure == Empty then active.error else failure;
    Project(Scope(active.id, active.input, active.output, selected), level)
  }

  lemma HookHistory(active: View, failure: Field, sibling: Field, level: Level)
    ensures SaveHook(active,Empty,level) == Project(active,level)
    ensures level != All ==> SaveHook(active,failure,level).error == Empty
    ensures level == All && failure != Empty ==> SaveHook(active,failure,level).error == failure
    ensures SaveHook(active,failure,level).input == SaveHook(active,sibling,level).input
    ensures SaveHook(active,failure,level).output == SaveHook(active,sibling,level).output
  {}

  // History is keyed by definition id. Live invocations have independent
  // frames even when both executions use the same process definition.
  function Finish(history: map<nat,View>, id: nat, s: View, level: Level): map<nat,View> {
    history[id := Project(s,level)]
  }

  // A live observer can retain a context. A child can retain shared history
  // without seeing its parent's live data. Either can outlive a direct call.
  function Complete(h: map<nat,View>, id: nat, s: View, level: Level,
                    privateCall: bool, observed: bool, child: bool): map<nat,View> {
    if observed || child || !privateCall
    then Finish(h, id, Record(s, level, observed), level)
    else h
  }

  lemma ReachableHistory(h: map<nat,View>, id: nat, s: View, level: Level,
                         privateCall: bool, observed: bool, child: bool)
    ensures !privateCall ==> Complete(h,id,s,level,privateCall,observed,child) == Finish(h,id,s,level)
    ensures observed ==> Complete(h,id,s,level,privateCall,observed,child) == Finish(h,id,s,level)
    ensures child ==> Complete(h,id,s,level,privateCall,observed,child) == Finish(h,id,s,level)
    ensures privateCall && !observed && !child ==> Complete(h,id,s,level,privateCall,observed,child) == h
  {
    VisiblePayloads(s, level, observed);
  }

  lemma HistoryKey(h: map<nat,View>, id: nat, x: View, level: Level)
    ensures Finish(h,id,x,level).Keys == h.Keys + {id}
  {}

  lemma IndependentCompletions(h: map<nat,View>, a: nat, b: nat, x: View, y: View, level: Level)
    requires a != b
    ensures Finish(Finish(h,a,x,level),b,y,level) == Finish(Finish(h,b,y,level),a,x,level)
    ensures Finish(Finish(h,a,x,level),b,y,level)[a] == Project(x,level)
    ensures Finish(Finish(h,a,x,level),b,y,level)[b] == Project(y,level)
  {}

  lemma LatestCompletionWins(h: map<nat,View>, id: nat, x: View, y: View, level: Level)
    ensures Finish(Finish(h,id,x,level),id,y,level) == Finish(h,id,y,level)
    ensures |Finish(Finish(h,id,x,level),id,y,level)| <= |h|+1
  {}

  lemma CloseFrame(parents: seq<View>, live: View, h: map<nat,View>, other: nat, level: Level)
    requires other != live.id
    ensures var stack := parents+[live];
      stack[..|stack|-1] == parents && stack[|stack|-1] == live
    ensures var completed := Finish(h,live.id,live,level);
      completed[live.id] == Project(live,level) &&
      (other in completed <==> other in h) && (other in h ==> completed[other] == h[other])
  {}
}
