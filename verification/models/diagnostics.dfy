// Error identities are static triples. Only the message and metadata vary
// between occurrences. Logging uses independent trace and cleanup limits.
module Reports {
  datatype Key = Identity(code: string, domain: string, source: string)
  datatype Failure = Occurrence(key: Key, message: string, meta: int)

  predicate Matches(actual: Key, expected: Key) {
    actual.code == expected.code && actual.domain == expected.domain && actual.source == expected.source
  }

  lemma ExactCatalog(actual: Key, expected: Key)
    ensures Matches(actual,expected) == (actual == expected)
    ensures Matches(actual,expected) == Matches(expected,actual)
    ensures Matches(actual,actual)
  {}

  lemma Override(f: Failure, expected: Key, message: string, meta: int)
    ensures Matches(f.(message := message, meta := meta).key,expected) == Matches(f.key,expected)
    ensures !Matches(f.key,expected) ==> f.key != expected
  { ExactCatalog(f.key,expected); }

  function Width(n: nat): nat { if n <= 100 then n else 100 }

  function Project<T>(items: seq<T>): seq<T> {
    items[..Width(|items|)]
  }

  lemma Bounded<T>(items: seq<T>)
    ensures |Project(items)| <= 100
    ensures |Project(items)| <= |items|
    ensures |items| <= 100 ==> Project(items) == items
    ensures |items| > 100 ==> |Project(items)| == 100
    ensures forall i :: 0 <= i < |Project(items)| ==> Project(items)[i] == items[i]
    ensures Project(Project(items)) == Project(items)
  {}

  lemma BothLists<T,U>(trace: seq<T>, cleanup: seq<U>)
    ensures var t := Project(trace);
      var c := Project(cleanup);
      var omitted := (|trace|-|t|) + (|cleanup|-|c|);
      omitted >= 0 && |t| + |c| <= 200 &&
      (omitted > 0 <==> |trace| > 100 || |cleanup| > 100)
  {
    Bounded(trace);
    Bounded(cleanup);
  }
}
