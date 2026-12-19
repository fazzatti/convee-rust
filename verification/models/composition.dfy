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
    if |edges| == 0 {
      assert edges == [] && edges+rest == rest;
      assert Chain(edges,input) == input;
    } else if input.Value? {
      assert edges+rest != [];
      assert (edges+rest)[0] == edges[0];
      assert (edges+rest)[1..] == edges[1..]+rest;
      assert Chain(edges+rest,input) == Chain(edges[1..]+rest,edges[0](input.v));
      Append(edges[1..],rest,edges[0](input.v));
      assert Chain(edges,input) == Chain(edges[1..],edges[0](input.v));
    } else {
      assert Chain(edges+rest,input) == input;
      assert Chain(edges,input) == input;
      assert Chain(rest,input) == input;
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

  // The name table contains exactly the identities in the accepted prefix.
  // Repeated occurrences of one definition are legal even with distinct hooks.
  datatype Child = Definition(name: nat, key: nat)

  ghost predicate Conflict(parent: nat, children: seq<Child>, i: nat)
    requires i < |children|
  {
    parent == children[i].name ||
      exists j :: 0 <= j < i && children[j].name == children[i].name &&
        children[j].key != children[i].key
  }

  ghost predicate Matches(children: seq<Child>, n: nat, seen: map<nat,nat>)
    requires n <= |children|
  {
    (forall j :: 0 <= j < n ==>
      (children[j].name in seen && seen[children[j].name] == children[j].key)) &&
    (forall k :: k in seen ==> exists j :: 0 <= j < n && children[j].name == k)
  }

  lemma LookupConflict(parent: nat, children: seq<Child>, i: nat, seen: map<nat,nat>)
    requires i < |children| && Matches(children,i,seen)
    ensures Conflict(parent,children,i) <==>
      (parent == children[i].name ||
        (children[i].name in seen && seen[children[i].name] != children[i].key))
  {
    var c := children[i];
    if Conflict(parent,children,i) && parent != c.name {
      var j :| 0 <= j < i && children[j].name == c.name && children[j].key != c.key;
      assert seen[c.name] == children[j].key;
    } else if c.name in seen && seen[c.name] != c.key {
      var j :| 0 <= j < i && children[j].name == c.name;
      assert children[j].key != c.key;
      assert Conflict(parent,children,i);
    }
  }

  method CheckChildren(parent: nat, children: seq<Child>) returns (position: nat)
    ensures position <= |children|
    ensures forall j :: 0 <= j < position ==> !Conflict(parent,children,j)
    ensures position < |children| ==> Conflict(parent,children,position)
  {
    position := 0;
    var seen: map<nat,nat> := map[];
    while position < |children|
      invariant position <= |children|
      invariant Matches(children,position,seen)
      invariant forall j :: 0 <= j < position ==> !Conflict(parent,children,j)
    {
      var c := children[position];
      LookupConflict(parent,children,position,seen);
      if parent == c.name || (c.name in seen && seen[c.name] != c.key) {
        return;
      }
      var updated := seen[c.name := c.key];
      forall j | 0 <= j <= position
        ensures children[j].name in updated && updated[children[j].name] == children[j].key
      {
        if j < position {
          assert children[j].name in seen && seen[children[j].name] == children[j].key;
        }
      }
      forall k | k in updated
        ensures exists j :: 0 <= j <= position && children[j].name == k
      {
        if k == c.name { assert children[position].name == k; }
        else {
          assert k in seen;
          var j :| 0 <= j < position && children[j].name == k;
          assert j <= position;
        }
      }
      seen := updated;
      position := position + 1;
    }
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
    ensures forall r :: (r in Keep(regs,first)) == (r in regs && r.id !in first)
    decreases |regs|
  {
    if |regs| != 0 {
      assert regs == [regs[0]]+regs[1..];
      var tail := Keep(regs[1..],first);
      assert ([regs[0]]+tail)[1..] == tail;
      ComposedFilters(regs[1..],first,second);
      var r := regs[0];
      var remainder := regs[1..];
      assert Keep(tail,second) == Keep(remainder,first+second);
      assert r.id in first+second <==> r.id in first || r.id in second;
      if r.id in first {
        assert Keep(regs,first) == tail;
        assert Keep(regs,first+second) == Keep(remainder,first+second);
      } else {
        assert Keep(regs,first) == [r]+tail;
        assert ([r]+tail)[0] == r;
        assert [r]+tail != [];
        assert Keep([r]+tail,second) ==
          (if r.id in second then [] else [r]) + Keep(tail,second);
      }
      forall item | true
        ensures (item in Keep(regs,first)) == (item in regs && item.id !in first)
      {
        assert (item in tail) == (item in remainder && item.id !in first);
        assert (item in regs) == (item == r || item in remainder);
        assert (item in Keep(regs,first)) == ((item == r && r.id !in first) || item in tail);
      }
    }
  }

  lemma StableConcatenation(left: seq<Hook>, right: seq<Hook>, mask: set<nat>)
    ensures Keep(left+right,mask) == Keep(left,mask)+Keep(right,mask)
    decreases |left|
  {
    if |left| == 0 {
      assert left == [] && left+right == right;
      assert Keep(left,mask) == [];
    } else {
      assert left+right != [] && left != [];
      assert (left+right)[0] == left[0];
      assert (left+right)[1..] == left[1..]+right;
      var head := if left[0].id in mask then [] else [left[0]];
      assert Keep(left+right,mask) == head + Keep(left[1..]+right,mask);
      assert Keep(left,mask) == head + Keep(left[1..],mask);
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

  // Characterize retained positions even when the same ID occurs several times.
  function Ordinals(regs: seq<Hook>, removed: set<nat>, start: nat): seq<nat>
    decreases |regs|
  {
    if regs == [] then []
    else (if regs[0].id in removed then [] else [start]) +
      Ordinals(regs[1..],removed,start+1)
  }

  lemma ExactSelection(regs: seq<Hook>, removed: set<nat>, start: nat)
    ensures var positions := Ordinals(regs,removed,start);
      |positions| == |Keep(regs,removed)| &&
      (forall i :: 0 <= i < |positions| ==>
        start <= positions[i] < start+|regs| &&
        Keep(regs,removed)[i] == regs[positions[i]-start]) &&
      (forall i,j :: 0 <= i < j < |positions| ==> positions[i] < positions[j]) &&
      (forall i :: 0 <= i < |regs| ==> (start+i in positions <==> regs[i].id !in removed))
    decreases |regs|
  {
    if |regs| > 0 {
      var r := regs[1..];
      var suffix := Ordinals(r,removed,start+1);
      var pos := Ordinals(regs,removed,start);
      var kept := Keep(regs,removed);
      var skip := if regs[0].id in removed then 0 else 1;
      ExactSelection(r,removed,start+1);
      assert |pos| == skip+|suffix|;
      assert |kept| == skip+|Keep(r,removed)|;
      assert start !in suffix;
      forall i | 0 <= i < |pos|
        ensures start <= pos[i] < start+|regs| && kept[i] == regs[pos[i]-start]
      {
        if i >= skip {
          assert pos[i] == suffix[i-skip];
          assert kept[i] == Keep(r,removed)[i-skip];
          assert r[pos[i]-start-1] == regs[pos[i]-start];
        }
      }
      forall i,j | 0 <= i < j < |pos| ensures pos[i] < pos[j] {
        assert pos[j] == suffix[j-skip];
        if i >= skip { assert pos[i] == suffix[i-skip]; }
        else { assert pos[i] == start; }
      }
      forall i | 0 <= i < |regs|
        ensures (start+i in pos <==> regs[i].id !in removed)
      {
        if i > 0 {
          assert r[i-1] == regs[i];
          assert (start+1+(i-1) in suffix <==> r[i-1].id !in removed);
        }
      }
    }
  }
}
