// Lists, arrays and tuples all contribute a finite ordered tree of jobs.
// Values may repeat. An occurrence is identified by its position.
module Batch {
  datatype Shape = Empty | Job(value: int) | Pair(left: Shape, right: Shape)
  function Width(t: Shape): nat {
    match t
    case Empty => 0
    case Job(_) => 1
    case Pair(l,r) => Width(l)+Width(r)
  }

  function Order(t: Shape): seq<int> {
    match t
    case Empty => []
    case Job(x) => [x]
    case Pair(l,r) => Order(l)+Order(r)
  }

  function Rebuild(t: Shape, results: seq<int>): Shape
    requires |results| == Width(t)
  {
    match t
    case Empty => Empty
    case Job(_) => Job(results[0])
    case Pair(l,r) => Pair(Rebuild(l,results[..Width(l)]),Rebuild(r,results[Width(l)..]))
  }

  function Outline(t: Shape): Shape {
    match t
    case Empty => Empty
    case Job(_) => Job(0)
    case Pair(l,r) => Pair(Outline(l),Outline(r))
  }

  lemma Positions(t: Shape)
    ensures |Order(t)| == Width(t)
    ensures Rebuild(t,Order(t)) == t
  {
    match t
    case Empty =>
    case Job(_) =>
    case Pair(l,r) =>
      Positions(l);
      Positions(r);
      assert Order(t)[..Width(l)] == Order(l);
      assert Order(t)[Width(l)..] == Order(r);
  }

  lemma ExactJoin(t: Shape, results: seq<int>)
    requires |results| == Width(t)
    ensures Order(Rebuild(t,results)) == results
    ensures Outline(Rebuild(t,results)) == Outline(t)
  {
    match t
    case Empty => assert results == [];
    case Job(_) => assert results == [results[0]];
    case Pair(l,r) =>
      ExactJoin(l,results[..Width(l)]);
      ExactJoin(r,results[Width(l)..]);
      assert results == results[..Width(l)]+results[Width(l)..];
  }

  lemma IndependentCompletions(results: seq<int>, a:nat, b:nat, x:int, y:int)
    requires a < |results| && b < |results| && a != b
    ensures results[a := x][b := y] == results[b := y][a := x]
    ensures results[a := x][b := y][a] == x && results[a := x][b := y][b] == y
  {}

  // A nested branch can start in the middle of the validated ticket queue.
  lemma RoundTripAt(t: Shape, offset: nat, tape: seq<int>)
    requires offset+Width(t) <= |tape|
    ensures var result := Rebuild(t,tape[offset..offset+Width(t)]);
      Outline(result) == Outline(t) && Order(result) == tape[offset..offset+Width(t)]
    ensures forall i :: 0 <= i < Width(t) ==>
      Order(Rebuild(t,tape[offset..offset+Width(t)]))[i] == tape[offset+i]
  {
    var chosen := tape[offset..offset+Width(t)];
    ExactJoin(t,chosen);
    forall i | 0 <= i < Width(t)
      ensures Order(Rebuild(t,chosen))[i] == tape[offset+i]
    {
      assert chosen[i] == tape[offset+i];
    }
  }
}
