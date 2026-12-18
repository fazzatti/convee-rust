// A pipeline is a nonempty left fold of typed edges in Rust. Erasing the
// types leaves just value forwarding and early termination to prove.
module Composition {
  datatype Out = Value(v: int) | Failed(error: int)

  function Chain(edges: seq<int -> Out>, first: Out): Out
    decreases |edges|
  {
    if edges == [] || first.Failed? then first
    else Chain(edges[1..], edges[0](first.v))
  }

  lemma Append(edges: seq<int -> Out>, rest: seq<int -> Out>, input: Out)
    ensures Chain(edges+rest,input) == Chain(rest,Chain(edges,input))
    decreases |edges|
  {
    if edges != [] && input.Value? {
      assert (edges+rest)[1..] == edges[1..]+rest;
      Append(edges[1..],rest,edges[0](input.v));
    }
  }

  lemma FirstFailureWins(left: seq<int -> Out>, right: seq<int -> Out>, input: Out, error: int)
    requires Chain(left,input) == Failed(error)
    ensures Chain(left+right,input) == Failed(error)
  {
    Append(left,right,input);
  }

  method Run(edges: seq<int -> Out>, input: int) returns (last: Out, visited: nat)
    ensures visited <= |edges|
    ensures last == Chain(edges, Value(input))
    ensures last.Value? ==> visited == |edges|
    ensures last.Failed? ==> visited > 0 && Chain(edges[..visited-1],Value(input)).Value?
  {
    last := Value(input);
    visited := 0;
    while visited < |edges| && last.Value?
      invariant visited <= |edges|
      invariant last == Chain(edges[..visited], Value(input))
      invariant last.Failed? ==> visited > 0 && Chain(edges[..visited-1],Value(input)).Value?
    {
      Append(edges[..visited], [edges[visited]],Value(input));
      assert edges[..visited+1] == edges[..visited]+[edges[visited]];
      last := edges[visited](last.v);
      visited := visited + 1;
    }
    Append(edges[..visited],edges[visited..],Value(input));
    assert edges == edges[..visited]+edges[visited..];
  }

  datatype Hook = Registration(id: nat, occurrence: nat)

  function Keep(regs: seq<Hook>, removed: set<nat>): seq<Hook>
    decreases |regs|
  {
    if regs == [] then []
    else (if regs[0].id in removed then [] else [regs[0]]) + Keep(regs[1..],removed)
  }

  lemma ComposedFilters(regs: seq<Hook>, first: set<nat>, second: set<nat>)
    ensures Keep(Keep(regs,first),second) == Keep(regs,first+second)
    ensures |Keep(regs,first)| <= |regs|
    ensures forall r :: r in regs ==> ((r in Keep(regs,first)) == (r.id !in first))
    decreases |regs|
  {
    if |regs| != 0 {
      assert regs == [regs[0]]+regs[1..];
      var tail := Keep(regs[1..],first);
      assert ([regs[0]]+tail)[1..] == tail;
      ComposedFilters(regs[1..],first,second);
    }
  }

  lemma StableConcatenation(left: seq<Hook>, right: seq<Hook>, mask: set<nat>)
    ensures Keep(left+right,mask) == Keep(left,mask)+Keep(right,mask)
    decreases |left|
  {
    if left != [] {
      assert (left+right)[1..] == left[1..]+right;
      StableConcatenation(left[1..],right,mask);
    }
  }

  lemma Derivation(regs: seq<Hook>, mask: set<nat>, later: Hook)
    ensures (Keep(regs,mask)+[later])[..|Keep(regs,mask)|] == Keep(regs,mask)
    ensures (Keep(regs,mask)+[later])[|Keep(regs,mask)|] == later
    ensures Keep(regs,{}) == regs
    decreases |regs|
  {
    if regs != [] {
      assert regs == [regs[0]]+regs[1..];
      Derivation(regs[1..],mask,later);
    }
  }
}
