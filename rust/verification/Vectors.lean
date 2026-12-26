import VocaraVerify

/-!
Writes the test vectors the Rust tests replay (`vectors/*.json`), computed by
the very definitions the theorems are about. `lake exe vectors <dir>`.
-/

open Vocara

/-- A deterministic pseudo-random stream (64-bit LCG). -/
def lcg (s : Nat) : Nat := (s * 6364136223846793005 + 1442695040888963407) % 2 ^ 64

def nums (seed count : Nat) : List Nat :=
  (List.range count).foldl (fun (acc : List Nat × Nat) _ =>
    let s := lcg acc.2; (acc.1 ++ [s], s)) ([], seed) |>.1

def jstr (s : String) : String := "\"" ++ s ++ "\""
def jarr (xs : List String) : String := "[" ++ ", ".intercalate xs ++ "]"
def jobj (kvs : List (String × String)) : String :=
  "{" ++ ", ".intercalate (kvs.map fun (k, v) => jstr k ++ ": " ++ v) ++ "}"

def codesToString (l : List Nat) : String := String.mk (l.map Char.ofNat)
def nodeOf (s : String) : List Nat := s.toList.map Char.toNat

/-! ## ULID -/

def ulidCases : List Nat :=
  [0, 1, 31, 32, 2 ^ 80 - 1, 2 ^ 80, 2 ^ 128 - 1, 2 ^ 127, 1700000000000 * 2 ^ 80 + 12345] ++
  (nums 1 40).map (fun x => (x * x * x) % 2 ^ 128)

def ulidJson : String :=
  jarr (ulidCases.map fun v =>
    jobj [("value", jstr (toString v)), ("encoded", jstr (codesToString (encodeUlid v)))])

/-! ## HLC -/

def hlcJson (h : Hlc) : String :=
  jobj [("wall", toString h.wall), ("ctr", toString h.ctr), ("node", jstr (codesToString h.node))]

def ordStr : Ordering → String
  | .lt => "-1" | .eq => "0" | .gt => "1"

def nodes : List String := ["A", "B", "N1", "01HZY0000000000000000000AB", "zz", "A!B"]

def hlcSample (x : Nat) : Hlc :=
  let wall := [0, 1, 999, 1700000000000, 1700000000001, 9999999999999].getD (x % 6) 0
  let ctr := [0, 1, 7, 999998, 999999].getD ((x / 7) % 5) 0
  ⟨wall, ctr, nodeOf (nodes.getD ((x / 37) % 6) "A")⟩

def hlcPackedJson : String :=
  jarr ((nums 2 60).map fun x =>
    let h := hlcSample x
    jobj [("hlc", hlcJson h), ("packed", jstr (codesToString (packed h)))])

def hlcOrderJson : String :=
  jarr ((nums 3 80).map fun x =>
    let a := hlcSample x
    let b := hlcSample (lcg x)
    jobj [("a", hlcJson a), ("b", hlcJson b), ("cmp", ordStr (hlcCmp a b))])

def nowSample (x : Nat) : Nat :=
  [0, 998, 999, 1000, 1700000000000, 1700000000002, 9999999999999].getD (x % 7) 0

def hlcTickJson : String :=
  jarr ((nums 4 60).map fun x =>
    let last := hlcSample x
    let node := nodeOf (nodes.getD ((x / 11) % 6) "A")
    let now := nowSample (x / 3)
    jobj [("last", hlcJson last), ("node", jstr (codesToString node)), ("now", toString now),
      ("result", hlcJson (tick last node now))])

def hlcAdvanceJson : String :=
  jarr ((nums 5 80).map fun x =>
    let last := hlcSample x
    let remote := hlcSample (lcg x)
    let node := nodeOf (nodes.getD ((x / 13) % 6) "A")
    let now := nowSample (x / 5)
    jobj [("last", hlcJson last), ("remote", hlcJson remote), ("node", jstr (codesToString node)),
      ("now", toString now), ("result", hlcJson (advance last remote node now))])

/-! ## LWW -/

def lwwJson : String :=
  jarr ((nums 6 40).map fun x =>
    let mk (y : Nat) : Version String := ⟨hlcSample y, "w" ++ toString (y % 1000)⟩
    let held := mk x
    let ds := (nums (x % 1000) ((x % 6) + 1)).map mk
    let vj (v : Version String) := jobj [("stamp", hlcJson v.stamp), ("payload", jstr v.payload)]
    jobj [("held", vj held), ("deliveries", jarr (ds.map vj)), ("result", vj (applyAll held ds))])

/-! ## Version comparison -/

def verStr (l : List Nat) : String := ".".intercalate (l.map toString)

def versions : List (List Nat) :=
  [[0], [0, 1], [1], [1, 0], [1, 0, 0], [1, 0, 1], [1, 2], [1, 2, 0], [1, 10], [1, 9, 9],
   [2], [2, 0, 0, 0], [10, 0], [0, 0, 1], [1, 1, 0]]

def versionJson : String :=
  let cases := versions.flatMap fun a => versions.flatMap fun b =>
    [false, true].map fun pre =>
      let cur := verStr b ++ (if pre then "-rc.1" else "")
      jobj [("candidate", jstr (verStr a)), ("current", jstr cur),
        ("newer", if isNewerStr (verStr a).toList cur.toList then "true" else "false")]
  -- Other spellings, run through the modelled string parser.
  let extra := [("v1.2.0", "1.1"), ("V2", "1.9.9"), ("1.2.0+42", "1.1.9"), ("1.3", "1.2.0+7"),
    ("1.2.0-rc.1", "1.0"), ("1.x", "1.0"), ("", "1.0"), ("1..2", "1.0"), (" 2", "1.0"),
    ("0x2", "1.0"), ("2 ", "1.0"), ("v", "1.0"), ("1.0.1", "v1.0.0-rc.1+3"), ("1.0.0", "1.0.0+build-7"),
    ("1.0.0", "1.0.0-rc.1"), ("0.9.9", "1.0.0-rc.1"), ("1.0.0-rc.2", "1.0.0-rc.1"), ("1.0.1", "garbage"),
    ("1. 2", "1.0"), ("+5", "1.0"), ("1.0.10", "1.0.9")]
  let extraJson := extra.map fun (c, cur) =>
    jobj [("candidate", jstr c), ("current", jstr cur),
      ("newer", if isNewerStr c.toList cur.toList then "true" else "false")]
  jarr (cases ++ extraJson)

/-! ## Ring -/

/-- Runs pushes (`some v`) and pops (`none`) on the model. -/
def ringRun (cap : Nat) (ops : List (Option Nat)) : List String :=
  let init : Ring Nat := ⟨cap, 0, 0, fun _ => 0⟩
  (ops.foldl (fun (acc : Ring Nat × List String) op =>
    let (r, out) := acc
    match op with
    | some v =>
      match push r v with
      | some r' => (r', out ++ [jobj [("push", toString v), ("ok", "true")]])
      | none => (r, out ++ [jobj [("push", toString v), ("ok", "false")]])
    | none =>
      match pop r with
      | some (v, r') => (r', out ++ [jobj [("pop", toString v)]])
      | none => (r, out ++ [jobj [("pop", "null")]])) (init, [])).2

def ringJson : String :=
  jarr ([2, 4, 8].map fun cap =>
    let ops := (nums cap 200).map fun x => if x % 5 < 3 then some (x % 1000) else none
    jobj [("capacity", toString cap), ("ops", jarr (ringRun cap ops))])

/-! ## Canonical JSON -/

/-- Key atoms as UTF-16 code units (what Dart's `String.compareTo` orders by):
ASCII, Latin-1, a BMP character above the surrogates (U+FF61) and two astral
characters as surrogate pairs (U+1F600, U+10000), where code-unit order and
Unicode scalar order disagree. -/
def keyAtoms : List (List Nat) :=
  [[0x61], [0x62], [0x41], [0x7A], [0x30], [0x5F], [0x20], [0xE9], [0xFF61],
   [0xD83D, 0xDE00], [0xD800, 0xDC00]]

def keyOf (x : Nat) : List Nat :=
  (nums x (x % 3 + 1)).flatMap fun y => keyAtoms.getD (y % keyAtoms.length) []

/-- Distinct keys, as a Dart map has (the last of equal keys kept). -/
def dedupKeys : List (List Nat) → List (List Nat)
  | [] => []
  | k :: ks => if ks.contains k then dedupKeys ks else k :: dedupKeys ks

def entriesJson (es : List (Entry Nat)) : String :=
  jarr (es.map fun (k, v) => jarr [jarr (k.map toString), toString v])

def canonicalJson : String :=
  jarr ((nums 9 60).map fun x =>
    let keys := dedupKeys ((nums x (x % 12 + 1)).map keyOf)
    let es : List (Entry Nat) := (List.range keys.length).zip keys |>.map fun (i, k) => (k, i)
    jobj [("input", entriesJson es), ("canon", entriesJson (canon es))])

/-! ## Reconcile -/

def optJson : Option Nat → String
  | none => "null"
  | some n => toString n

def opName : Option Op → String
  | some .insert => jstr "insert"
  | some .update => jstr "update"
  | some .skip => jstr "skip"
  | some .unchanged => jstr "unchanged"
  | some .tombstone => jstr "tombstone"
  | some .keep => jstr "keep"
  | none => "null"

/-- A side drawn from a small hash domain so equal hashes are common (from
the generator's high bits: an LCG's low bits cycle with a short period). -/
def sideOf (x : Nat) : Option Nat :=
  let h := x / 2 ^ 40
  if h % 4 = 0 then none else some (h / 4 % 3)

def reconcileJson : String :=
  jarr ((nums 11 80).map fun x =>
    let rows := (nums x (x % 9 + 1)).map fun y =>
      let v := nums y 3
      ({ mine := sideOf (v.getD 0 0), db := sideOf (v.getD 1 0), base := sideOf (v.getD 2 0) } : Row)
    jarr ((List.range rows.length).zip rows |>.map fun (i, r) =>
      jobj [("id", jstr ("R" ++ toString i)), ("mine", optJson r.mine), ("db", optJson r.db),
        ("base", optJson r.base), ("op", opName (classify r)), ("after", optJson (after r))]))

/-! ## LRU trim -/

/-- `cache[k] = bytes`: replace any entry under k, append it as the newest,
then trim keeping k. -/
def lruPut (max k b : Nat) (l : List CacheEntry) : List CacheEntry :=
  trim (fun e => e.1 == k) max (l.filter (fun e => e.1 != k) ++ [(k, b)])

/-- `cache[k]`: a read refreshes the entry's recency. -/
def lruGet (k : Nat) (l : List CacheEntry) : List CacheEntry :=
  match l.find? (fun e => e.1 == k) with
  | some e => l.filter (fun e => e.1 != k) ++ [e]
  | none => l

def lruJson : String :=
  jarr ((nums 13 40).map fun x =>
    let max := x / 2 ^ 40 % 60 + 1
    let ops := (nums x 30).map fun y =>
      let h := y / 2 ^ 33
      (h % 3 == 0, h / 3 % 6, h / 18 % 26)
    let step := fun (acc : List CacheEntry × List String) (op : Bool × Nat × Nat) =>
      let (isGet, k, b) := op
      let l := if isGet then lruGet k acc.1 else lruPut max k b acc.1
      let opJson := if isGet then jobj [("get", toString k)]
        else jobj [("put", toString k), ("bytes", toString b)]
      (l, acc.2 ++ [jobj [("op", opJson), ("keys", jarr (l.map fun e => toString e.1))]])
    let (_, steps) := ops.foldl step ([], [])
    jobj [("max", toString max), ("steps", jarr steps)])

/-! ## Oplog asset gate -/

/-- One ledger entry of a multi-row ledger: its sequence, its row, and the
row's entry. -/
structure LEntry where
  seq : Nat
  key : Nat
  e : OpEntry

/-- The carry over a whole ledger: each row's entries through [carry]'s step
(rows never interact). [st] is each row's resolved dependency so far. -/
def carryLedger (st : List (Nat × Option Nat)) : List LEntry → List LEntry
  | [] => []
  | x :: xs =>
    let d := (st.lookup x.key).getD none
    let d' := opStep d x.e
    { x with e := { x.e with dep := if x.e.tomb then x.e.dep else d' } } ::
      carryLedger ((x.key, d') :: st.filter (fun p => p.1 != x.key)) xs

/-- The entries no later entry of the same row follows, each with what its
row resolves to through it (`read_pending`'s collapse: seq-ascending). -/
def collapseLedger (w : List LEntry) : List (LEntry × Option Nat) :=
  (List.range w.length).filterMap fun i =>
    match w[i]? with
    | none => none
    | some x =>
      if (w.drop (i + 1)).any (fun y => y.key == x.key) then none
      else some (x, resolve none (((w.take (i + 1)).filter (fun y => y.key == x.key)).map (·.e)))

def ackLedger (l : List LEntry) (w : Nat) : List LEntry :=
  (carryLedger [] l).filter (fun x => x.seq > w)

def compactLedger (l : List LEntry) : List LEntry :=
  (collapseLedger (carryLedger [] l)).map (·.1)

def lentryJson (x : LEntry) (dep : Option Nat) : String :=
  jobj [("seq", toString x.seq), ("row", toString x.key),
    ("tomb", if x.e.tomb then "true" else "false"), ("dep", optJson dep)]

def ledgerJson (l : List LEntry) : String := jarr (l.map fun x => lentryJson x x.e.dep)

def oplogJson : String :=
  jarr ((nums 17 60).map fun x =>
    let ops := nums x 40
    let step := fun (acc : List LEntry × Nat × List String) (y : Nat) =>
      let (l, next, out) := acc
      let h := y / 2 ^ 33
      let kind := h % 20
      if kind < 11 then
        let ent : OpEntry := ⟨h / 20 % 4 == 0, if h / 80 % 3 == 0 then some (h / 240 % 4 + 1) else none⟩
        let x : LEntry := ⟨next, h / 960 % 3, ent⟩
        (l ++ [x], next + 1, out ++ [jobj [("append", lentryJson x ent.dep)]])
      else if kind < 15 then
        let m := h / 20 % 8 + 1
        let read := collapseLedger (l.take m)
        (l, next, out ++ [jobj [("read", toString m),
          ("expect", jarr (read.map fun p => lentryJson p.1 p.2))]])
      else if kind < 19 then
        let w := match l with
          | [] => next - 1
          | f :: _ => if h / 20 % 5 == 0 then f.seq - 1 else
              (l[h / 100 % l.length]?.map (·.seq)).getD (next - 1)
        let l' := ackLedger l w
        (l', next, out ++ [jobj [("ack", toString w), ("ledger", ledgerJson l')]])
      else
        let l' := compactLedger l
        (l', next, out ++ [jobj [("compact", "true"), ("ledger", ledgerJson l')]])
    let (_, _, steps) := ops.foldl step ([], 1, [])
    jarr steps)

/-! ## Lyrics: LRC -/

def hex4 (n : Nat) : String :=
  let h := "0123456789abcdef".toList
  String.mk [h.getD (n / 4096 % 16) '0', h.getD (n / 256 % 16) '0', h.getD (n / 16 % 16) '0',
    h.getD (n % 16) '0']

/-- A JSON string of any text (`\u` escapes outside printable ASCII, astral
characters as surrogate pairs). -/
def jtext (s : List Char) : String :=
  let esc (c : Char) : String :=
    let n := c.toNat
    if c = '"' then "\\\"" else if c = '\\' then "\\\\"
    else if 0x20 ≤ n ∧ n < 0x7F then c.toString
    else if n < 0x10000 then "\\u" ++ hex4 n
    else "\\u" ++ hex4 (0xD800 + (n - 0x10000) / 1024) ++ "\\u" ++ hex4 (0xDC00 + (n - 0x10000) % 1024)
  "\"" ++ String.join (s.map esc) ++ "\""

def lyricJson (l : LyricLine) : String :=
  jobj [("text", jtext l.text), ("time", match l.time with | some t => toString t | none => "null")]

def linesJson (ls : List LyricLine) : String := jarr (ls.map lyricJson)

/-- Text pieces: plain words, Dart white space (U+3000, U+FEFF, U+0085, U+00A0,
a tab), non-ASCII and astral characters, and bits of tag syntax. -/
def safeAtoms : List String :=
  ["la", "oh oh", "Hello world", " ", "  ", "\t", "é", "日本語", "😀", "　", "﻿",
   "\u0085", " ", "[", "]", ":", ".", "7", "07", "-", "[ti:x]", "[1:2]", "[10:00", "a]b"]

/-- Pieces that break the round trip: line breaks, time tags, an offset. -/
def badAtoms : List String :=
  ["\r", "\n", "\r\n", "[00:05]", "[01:02.345]", "x[00:01]y", "[offset:+500]", "[OFFSET: -20 ]"]

def textOf (x : Nat) : List Char :=
  (nums x (x / 2 ^ 40 % 4)).foldl (fun acc y =>
    let h := y / 2 ^ 33
    let atom := if h % 23 = 0 then badAtoms.getD (h / 23 % badAtoms.length) ""
      else safeAtoms.getD (h / 23 % safeAtoms.length) ""
    acc ++ atom.toList) []

/-- Times: untimed, edges (minute and 100- and 1000-minute boundaries),
negative, anywhere below 1000 minutes, and a few close ones (ties once
rounded, for the stable sort). -/
def timeOf (x : Nat) : Option Int :=
  let h := x / 2 ^ 33
  match h % 10 with
  | 0 | 1 => none
  | 2 => some ([0, 9, 10, 999, 1000, 59999, 60000, 5999999, 6000000, 59999990, 59999999, 60000000,
      61234567, 123456789].getD (h / 10 % 14) 0 : Nat)
  | 3 => some (-(([1, 9, 10, 1500, 59999, 60000, 61000, 123456].getD (h / 10 % 8) 1 : Nat) : Int))
  | 4 => some (h / 10 % 60000000 : Nat)
  | 5 | 6 => some ((h / 10 % 3) * 1000 + h / 30 % 12 : Nat)
  | _ => some (h / 10 % 600000 : Nat)

def writableB (l : LyricLine) : Bool :=
  l.text.all (fun c => c != '\r' && c != '\n') && (scan (dartTrim l.text)).1.isEmpty &&
    match l.time with
    | some t => decide (0 ≤ t)
    | none => (offsetOf (dartTrim l.text)).isNone

def parsedJson : Option (List LyricLine) → String
  | some ls => linesJson ls
  | none => "null"

/-- Many lines at a few times, each its own text: the order of equal times
after rounding is the stable sort's (an unstable one keeps short lists in
order, so these are long). -/
def tieLines (x : Nat) : List LyricLine :=
  (nums x (30 + x / 2 ^ 40 % 30)).zipIdx.map fun (y, k) =>
    let h := y / 2 ^ 33
    { text := ("line " ++ toString k).toList, time := some (h % 3 * 1000 + h / 3 % 10 : Nat) }

def lrcRoundtripJson : String :=
  let cases := ((nums 19 150).map fun x =>
    (nums x (x / 2 ^ 37 % 13)).map fun y =>
      ({ text := textOf y, time := timeOf (lcg y) } : LyricLine)) ++
    (nums 31 10).map tieLines
  jarr (cases.map fun ls =>
    let doc := toLrc ls
    jobj [("lines", linesJson ls), ("doc", jtext doc), ("parsed", parsedJson (parseLrc doc)),
      ("writable", if ls.all writableB then "true" else "false")])

/-- A digit from the generator's high bits. -/
def dig (h k : Nat) : String := toString (h / k % 10)

/-- Time tags in every syntax the parser takes, and some it does not. -/
def tagOf (h : Nat) : String :=
  let d := dig h
  match h % 16 with
  | 0 => "[" ++ d 7 ++ ":" ++ d 11 ++ d 13 ++ "]"
  | 1 => "[" ++ d 7 ++ d 17 ++ ":" ++ d 11 ++ d 13 ++ "." ++ d 19 ++ "]"
  | 2 => "[" ++ d 7 ++ d 17 ++ ":" ++ d 11 ++ d 13 ++ "." ++ d 19 ++ d 23 ++ "]"
  | 3 => "[" ++ d 7 ++ d 17 ++ ":" ++ d 11 ++ d 13 ++ "." ++ d 19 ++ d 23 ++ d 29 ++ "]"
  | 4 => "[" ++ d 31 ++ d 7 ++ d 17 ++ ":" ++ d 11 ++ d 13 ++ "." ++ d 19 ++ d 23 ++ "]"
  | 5 => "[" ++ d 7 ++ d 17 ++ ":" ++ d 11 ++ d 13 ++ ":" ++ d 19 ++ d 23 ++ "]"
  | 6 => "[" ++ d 31 ++ d 7 ++ d 17 ++ d 37 ++ ":" ++ d 11 ++ d 13 ++ "]"
  | 7 => "[" ++ d 7 ++ ":" ++ d 11 ++ "]"
  | 8 => "[" ++ d 7 ++ d 17 ++ ":" ++ d 11 ++ d 13 ++ "." ++ d 19 ++ d 23 ++ d 29 ++ d 41 ++ "]"
  | 9 => "[" ++ d 7 ++ d 17 ++ ":" ++ d 11 ++ d 13 ++ ".]"
  | 10 => "[" ++ d 7 ++ d 17 ++ ":" ++ d 11 ++ d 13
  | 11 => "[:" ++ d 11 ++ d 13 ++ "]"
  | 12 => "[" ++ d 7 ++ d 17 ++ ":" ++ d 11 ++ d 13 ++ d 19 ++ "]"
  | _ => "[" ++ d 7 ++ d 17 ++ ":" ++ d 11 ++ d 13 ++ "]"

def offsetLines : List String :=
  ["[offset:+500]", "[OFFSET: -250 ]", "[Offset:\t1200　]", "[offset:abc]", "[offset:]",
   "[offset:+99999999999]", "[offset:-9223372036854775808]", "[offset:9223372036854775808]",
   "[offset: 5 ] x", "[offset:0]", "[offset:-86400001]", "[offsét:5]"]

def ends : List String := ["\n", "\r\n", "\r"]
def pads : List String := ["", "", "", " ", "\t", "　", "﻿", "  "]

def docLine (y : Nat) : String :=
  let h := y / 2 ^ 30
  let text := String.mk (textOf (lcg y))
  let body := match h % 12 with
    | 0 => offsetLines.getD (h / 12 % offsetLines.length) ""
    | 1 => "[ar:Someone]"
    | 2 => ""
    | 3 => "just words " ++ text
    | 4 => text ++ " " ++ tagOf (h / 12) ++ " more"
    | 5 | 6 => tagOf (h / 12) ++ tagOf (h / 7919) ++ text
    | 7 => tagOf (h / 12) ++ tagOf (h / 7919) ++ tagOf (h / 104729) ++ text ++ tagOf (h / 13)
    | _ => tagOf (h / 12) ++ text
  pads.getD (h / 2 ^ 20 % pads.length) "" ++ body ++ pads.getD (h / 2 ^ 23 % pads.length) ""

def lrcParseJson : String :=
  jarr ((nums 23 150).map fun x =>
    let ys := nums x (x / 2 ^ 37 % 12)
    let doc := ys.foldl (fun acc y =>
      acc ++ docLine y ++ ends.getD (y / 2 ^ 50 % ends.length) "\n") ""
    let doc := if x / 2 ^ 45 % 3 = 0 then doc ++ String.mk (textOf (lcg x)) else doc
    jobj [("doc", jtext doc.toList), ("parsed", parsedJson (parseLrc doc.toList))])

/-- At the size limit (2^20 characters of text): `tags` tags `[00:00]` on
one line of `text` times `char` (an astral one counts twice, as in UTF-16). -/
def lrcBudgetJson : String :=
  jarr ([(1024, 1023, 'x'), (1024, 1024, 'x'), (1024, 511, '😀'), (1024, 512, '😀'),
      (3, 100, 'x')].map fun (k, t, c) =>
    let doc := (List.replicate k "[00:00]".toList).flatten ++ List.replicate t c
    let r := parseLrc doc
    jobj [("tags", toString k), ("text", toString t), ("char", jtext [c]),
      ("ok", if r.isSome then "true" else "false"),
      ("count", toString ((r.getD []).length))])

/-! ## Lyrics: line alignment -/

def lineAtoms : List String :=
  ["", "la", "la la", "oh", "chorus", "verse one", "verse two", "bridge", "na na", "hey"]

def lineOf (h : Nat) : String :=
  -- Skewed, so repeats (a chorus) are common.
  lineAtoms.getD (if h % 3 = 0 then h / 3 % 3 else h / 3 % lineAtoms.length) ""

/-- Edits a text: inserts, deletes and changes at random places. -/
def editLines (l : List String) (y : Nat) : List String :=
  let h := y / 2 ^ 30
  let i := if l.length = 0 then 0 else h / 3 % (l.length + 1)
  match h % 3 with
  | 0 => l.take i ++ [lineOf (h / 97)] ++ l.drop i
  | 1 => l.take i ++ l.drop (i + 1)
  | _ => l.take i ++ (if i < l.length then [lineOf (h / 97)] else []) ++ l.drop (i + 1)

def strsJson (l : List String) : String := jarr (l.map fun s => jtext s.toList)

def alignJson : String :=
  jarr ((nums 29 200).map fun x =>
    let h := x / 2 ^ 30
    let n := if h % 10 = 0 then 40 + h / 10 % 80 else h / 10 % 25
    let prev := (nums x n).map fun y => lineOf (y / 2 ^ 31)
    let next := (nums (lcg x) (h / 7 % 7)).foldl editLines prev
    -- Small limits, and the limit exactly at the middle's cells and one
    -- below.
    let cells := (middle prev next).a.length * (middle prev next).b.length
    let limit := match h % 6 with
      | 0 => h / 6 % 40
      | 1 => cells
      | 2 => cells - 1
      | _ => 25000000
    let out := alignLines prev next limit
    jobj [("prev", strsJson prev), ("next", strsJson next), ("cell_limit", toString limit),
      ("out", jarr (out.map optJson))])

/-! # What is heard: the timeline and the mixer -/

namespace Heard

def jints (l : List Int) : String := jarr (l.map toString)
def jnats (l : List Nat) : String := jarr (l.map toString)
def jbool (b : Bool) : String := if b then "true" else "false"

/-- Numbers from the generator's high bits. -/
def draws (seed count : Nat) : List Nat := (nums seed count).map (· / 2 ^ 33)

/-! ## Lanes -/

open Vocara.Lanes

/-- Lanes of clips `(start_ms, duration_ms)`: none, empty, of unknown length,
equal, touching, a millisecond over or short, nested, before zero, hours. -/
def laneEdges : List (List (Int × Int)) :=
  [[], [(0, 0)], [(5, -3)], [(0, 1)], [(7, 0), (0, 10)], [(0, 10), (7, 0)], [(0, 10), (0, 10)],
   [(0, 10), (10, 10)], [(10, 10), (0, 10)], [(0, 10), (9, 10)], [(0, 10), (11, 10)],
   [(0, 10), (0, 1)], [(0, 10), (9, 1)], [(0, 10), (10, 1)], [(0, 10), (1, 8)], [(1, 8), (0, 10)],
   [(0, 10), (0, 9)], [(0, 10), (1, 9)], [(1, 9), (0, 10)], [(0, 10), (-1, 12)], [(-5, 10), (0, 2)],
   [(0, 30), (5, 10), (5, 5)], [(0, 30), (5, 5), (5, 10)], [(0, 30), (5, 5), (10, 5)],
   [(0, 30), (10, 5), (5, 5)], [(0, 30), (5, 6), (10, 5)], [(0, 30), (5, 20), (10, 2), (14, 1)],
   [(0, 30), (20, 5), (3, 2), (11, 4), (7, 1)], [(0, 60000), (20000, 10000)],
   [(0, 3600000), (3599999, 2)], [(36000000, 3600000), (36000001, 3599998), (39599999, 1)]]

def laneCases : List (List (Int × Int)) :=
  laneEdges ++
  -- Times close together, so that clips often start or end as others do.
  ((nums 101 300).map fun x =>
    (draws x (x / 2 ^ 40 % 8 + 1)).map fun h =>
      let length := Int.ofNat (h / 288 % 14)
      (Int.ofNat (h % 24), if h / 24 % 12 = 0 then -(length % 3) else length)) ++
  -- And of a song.
  ((nums 103 60).map fun x =>
    (draws x (x / 2 ^ 40 % 6 + 1)).map fun h =>
      (Int.ofNat (h % 300000), Int.ofNat (h / 7 % 240000)))

def lanesJson : String :=
  jarr (laneCases.map fun clips =>
    jobj [("clips", jarr (clips.map fun (s, d) => jints [s, d])),
      ("visible", jarr ((visible (clips.map fun (s, d) => (s, s + d))).map fun v =>
        jints [v.clip, v.start, v.stop])),
      ("pieces", jarr ((lanePieces clips).map fun p =>
        jints [p.clip, p.start, p.dur, p.src, if p.fadeIn then 1 else 0,
          if p.fadeOut then 1 else 0]))])

/-- An offset that is not just between two frames, where the app's floating
point takes either: the next one, if it is. -/
def offTie (sr hop offset : Nat) : Nat :=
  if (2 * (offset * sr) + 1000 * hop) % (2000 * hop) = 0 then offset + 1 else offset

/-- The merged lane in runs `[part, its first frame, frames]`, a gap's part
being -1. -/
def runsOf : List (Option (Nat × Nat)) → List (Int × Nat × Nat)
  | [] => []
  | x :: xs =>
    match x, runsOf xs with
    | none, (-1, 0, n) :: rest => (-1, 0, n + 1) :: rest
    | none, rest => (-1, 0, 1) :: rest
    | some (k, m), (k', m', n) :: rest =>
      if k' = k ∧ m' = m + 1 then (k, m, n + 1) :: rest else (k, m, 1) :: (k', m', n) :: rest
    | some (k, m), [] => [(k, m, 1)]

def mergedJson : String :=
  jarr ((nums 107 200).map fun x =>
    let h := x / 2 ^ 33
    let sr := [48000, 44100, 96000, 22050, 8000].getD (h % 5) 48000
    let hop := [512, 512, 256].getD (h / 5 % 3) 512
    -- Offsets of some forty frames, from the lane's start on.
    let parts := (draws x (h / 15 % 6 + 1)).map fun y =>
      let offset := if y % 4 = 0 then 0 else y / 4 % (40000 * hop / sr)
      (offTie sr hop offset, if y / 7 % 9 = 0 then 0 else y / 63 % 14 + 1)
    let laid := parts.map fun (offset, frames) => (⟨frameOf sr hop offset, frames⟩ : Part)
    jobj [("sample_rate", toString sr), ("hop", toString hop),
      ("parts", jarr (parts.map fun (o, n) => jnats [o, n])),
      ("shown", jarr ((runsOf (merged laid)).map fun (k, m, n) => jints [k, m, n]))])

def frameCountsJson : String :=
  let sizes := [0, 1, 2, 511, 512, 513, 2047, 2048, 2049, 2559, 2560, 2561, 3072, 3073, 48000,
    172800000] ++ (draws 109 40).map (· % 400000)
  jarr (sizes.flatMap fun n => [(2048, 512), (1024, 256), (4096, 512)].map fun (fft, hop) =>
    jnats [n, fft, hop, frameCount fft hop n])

/-! ## Mixer -/

section Mixes
open Vocara.Mixer

def jout (o : Option Nat) : String := toString ((o.map Int.ofNat).getD (-1))
def jsends (l : List Send) : String := jarr (l.map fun s => jints [s.to, s.level])
def jbus (b : Bus) : String := jarr [toString b.id, jbool b.soloed, jout b.output, jsends b.sends]
def jtrack (t : Track) : String :=
  jarr [toString t.id, jbool t.soloed, jout t.output, jsends t.sends]

/-- An output and sends to buses `0..n-1`, one of them not there, some sends
off or a decibel above it. -/
def routing (h n : Nat) : Option Nat × List Send :=
  (if h % 5 < 2 then none else some (h / 5 % (n + 1)),
   (draws h (h / 60 % 3)).map fun y =>
     ⟨y % (n + 1), [0, -6, -119, -120].getD (y / 11 % 4) 0⟩)

/-- Mixes of up to six buses, some with loops, some with an id twice; about
one source in eight soloed. -/
def mixes : List (List Track × List Bus) :=
  [([], []), ([⟨0, true, none, []⟩], []), ([⟨0, false, none, []⟩], [⟨0, true, none, []⟩]),
   ([⟨0, false, some 0, []⟩, ⟨1, false, none, []⟩], [⟨0, true, some 0, [⟨0, 0⟩]⟩]),
   ([⟨0, true, some 0, []⟩, ⟨1, false, some 1, []⟩],
     [⟨0, false, some 1, []⟩, ⟨1, false, none, [⟨0, 0⟩]⟩])] ++
  (nums 113 300).map fun x =>
    let h := x / 2 ^ 33
    let n := h % 7
    let source := fun (i y : Nat) =>
      let r := routing (y / 8) n
      (i, y % 8 == 0, r.1, r.2)
    let of := fun (seed count : Nat) => (List.range count).zip (draws seed count)
    ((of (x + 1) (h / 7 % 5)).map fun (i, y) =>
        let (i, s, o, l) := source i y; ⟨i, s, o, l⟩,
     (of (x + 2) n).map fun (i, y) =>
        let (i, s, o, l) := source i y
        -- Now and then the id of the bus before.
        ⟨if y / 3 % 40 = 0 then i - 1 else i, s, o, l⟩)

def soloJson : String :=
  jarr (mixes.map fun (tracks, buses) =>
    let solo := resolveSolo tracks buses
    let ids := List.range 8
    jobj [("tracks", jarr (tracks.map jtrack)), ("buses", jarr (buses.map jbus)),
      ("any", jbool solo.anySolo), ("tracks_in", jnats (ids.filter solo.trackIn)),
      ("buses_in", jnats (ids.filter solo.busIn)),
      ("loops", jarr (ids.map fun a => jnats (ids.filter (wouldCycle buses a))))])

/-- An edit of the buses there are, mostly: `fresh` is a new one's id. -/
def editOf (buses : List Bus) (fresh h : Nat) : Edit :=
  let pick := fun (y : Nat) => ((buses.map (·.id))[y % (buses.length + 1)]?).getD 99
  let bus := pick (h / 16)
  let to := pick (h / 160)
  -- Of the buses with sends, one, and mostly a send it has.
  let sending := buses.filter (!·.sends.isEmpty)
  let from' := sending[h / 16 % (sending.length + 1)]?
  let slot := h / 1600 % ((from'.map (·.sends.length)).getD 0 + 1)
  let sender := (from'.map (·.id)).getD bus
  match h % 16 with
  | 0 | 1 => .create fresh
  | 2 => .duplicate bus fresh
  | 3 => .delete bus
  | 4 => .output bus none
  | 5 | 6 | 7 | 8 => .output bus (some to)
  | 9 => .removeSend sender slot
  | 10 | 11 => .retarget sender slot to
  | _ => .addSend bus to

def jedit : Edit → String
  | .output bus to => jarr [jstr "output", toString bus, jout to]
  | .addSend bus to => jarr [jstr "add_send", toString bus, toString to]
  | .retarget bus slot to => jarr [jstr "retarget", toString bus, toString slot, toString to]
  | .removeSend bus slot => jarr [jstr "remove_send", toString bus, toString slot]
  | .create new => jarr [jstr "create", toString new]
  | .duplicate bus copy => jarr [jstr "duplicate", toString bus, toString copy]
  | .delete bus => jarr [jstr "delete", toString bus]

/-- Edits one after another from no bus on: each edit, whether it is made, and
the buses after it. -/
def session (edits : List (List Bus → Nat → Edit)) : String :=
  let steps := edits.foldl (init := (([] : List Bus), 0, ([] : List String)))
    fun (buses, fresh, out) edit =>
      let e := edit buses fresh
      let next := e.run buses
      let after := next.getD buses
      (after, fresh + 1, jarr [jedit e, jbool next.isSome, jarr (after.map jbus)] :: out)
  jarr steps.2.2.reverse

def editsJson : String :=
  -- As many sends as a bus takes, one more, and the way back.
  let full := ([0, 1, 2, 3, 4, 5].map .create) ++ ([1, 2, 3, 4, 5].map (.addSend 0)) ++
    [.output 0 (some 5), .retarget 0 3 5, .output 5 (some 0), .addSend 4 0, .removeSend 0 3,
     .output 4 (some 0), .output 0 (some 2), .output 3 (some 3), .addSend 0 5]
  jarr (session (full.map fun e _ _ => e) ::
    (nums 127 36).map fun x => session ((draws x 40).map fun h buses fresh =>
      if fresh < 3 then .create fresh else editOf buses fresh h))

end Mixes

/-! ## Split -/

section Splits
open Vocara.Split

/-- Frames told apart: of file `k`, from its first. -/
def frame (file i : Nat) : Nat := file * 100000 + i

/-- Frames in runs `[file, its first frame here, frames]`. -/
def runs (frames : List Nat) : List (Nat × Nat) :=
  (frames.foldl (init := ([] : List (Nat × Nat))) fun acc f =>
    match acc with
    | (first, n) :: rest => if f = first + n then (first, n + 1) :: rest else (f, 1) :: acc
    | [] => [(f, 1)]).reverse

def jclips (lane : List (Clip Nat)) : String :=
  jarr (lane.map fun c => jarr [toString c.start, toString c.dur,
    jarr ((runs c.frames).map fun (f, n) => jnats [f / 100000, f % 100000, n])])

def jmarks (marks : List Mark) : String :=
  jarr (marks.map fun m => jints [m.id, m.pos, m.stop.getD (-1)])

/-- A lane of clips `(start_ms, frames)` of files numbered from `file` on. -/
def laneOf (q file : Nat) (clips : List (Nat × Nat)) : List (Clip Nat) :=
  ((List.range clips.length).zip clips).map fun (i, start, n) =>
    ⟨file + i, start, measure q n, (List.range n).map (frame (file + i))⟩

/-- Clips on a grid of 25 ms, so that many begin or end as others do; some a
few milliseconds beside it, and most not a whole number of milliseconds long. -/
def clipsOf (seed count longest : Nat) : List (Nat × Nat) :=
  (draws seed count).map fun h =>
    let beside := fun (y : Nat) => [0, 0, 0, 1, 7, 12].getD (y % 6) 0
    (h % 30 * 25 + beside (h / 30),
      4 * ((h / 180 % longest + 1) * 25 + beside (h / 180 / longest)) + h / 97 % 4 - 2)

/-- Lanes, where the playhead stands, and marks: four frames a millisecond. -/
def splitCases : List (List (Nat × Nat) × Nat × List Mark) :=
  let whole := (0, 1600)
  [([], 100, []), ([whole], 0, []), ([whole], 150, []), ([whole], 151, []), ([whole], 249, []),
   ([whole], 250, []), ([whole], 400, []), ([whole, (200, 200)], 200, []),
   ([whole, (200, 200)], 193, []), ([whole, (200, 200)], 192, []), ([whole, (200, 200)], 250, []),
   ([(0, 400), (200, 400)], 150, [⟨0, 90, some 250⟩, ⟨1, 150, none⟩, ⟨2, 149, some 400⟩]),
   ([(0, 800), (200, 800)], 200, []), ([(0, 800), (200, 800), (10, 1500)], 200, []),
   ([whole, whole, whole], 200, []), ([(100, 400), (0, 4000)], 105, [])] ++
  (nums 131 220).map fun x =>
    let h := x / 2 ^ 33
    let long := 500 + h / 2100 % 500
    let clips := (h / 7 % 300, 4 * long) :: clipsOf (x + 1) (h % 5) 20
    -- Near where a clip begins or ends, or well inside the first.
    let edges := clips.flatMap fun (start, n) => [start, start + n / 4]
    let near := edges.getD (h / 5 % edges.length) 0 + h / 50 % 17 - 8
    let playhead := if h / 3 % 3 = 0 then near else h / 7 % 300 + 160 + h / 11 % (long - 320)
    let marks := (draws (x + 2) (h % 4)).map fun y =>
      let pos := if y % 2 = 0 then playhead + y / 2 % 41 - 20 else y / 2 % 1000
      (pos, if y / 97 % 2 = 0 then none else some (Int.ofNat (pos + 120 + y / 194 % 500)))
    (clips, playhead, ((List.range marks.length).zip marks).map fun (i, pos, stop) =>
      ⟨i, pos, stop⟩)

def splitJson : String :=
  jarr (splitCases.map fun (clips, playhead, marks) =>
    let lane := laneOf 4 0 clips
    let given := [("clips", jarr (clips.map fun (s, n) => jnats [s, n])),
      ("playhead", toString playhead), ("marks", jmarks marks)]
    match splitAt lane playhead, splitLane 4 lane playhead with
    | some at', some (first, second) =>
      let (firstMarks, secondMarks) := splitMarks at' marks
      jobj (given ++ [("at", toString at'), ("first", jclips first), ("second", jclips second),
        ("first_marks", jmarks firstMarks), ("second_marks", jmarks secondMarks),
        ("merged", jclips ((mergeLanes 4 first second).getD [])),
        ("merged_marks", jmarks (mergeMarks firstMarks secondMarks))])
    | _, _ => jobj (given ++ [("at", "null")]))

/-- Two takes, one over the other, of clips that touch, abut a little apart or
overlap; `merged` is null where the merge is refused. -/
def mergeJson : String :=
  let made := (nums 137 260).map fun x =>
    let h := x / 2 ^ 33
    -- Clips one after another, each dealt to one of the takes.
    let clips := (draws x (h % 5 + 2)).foldl (init := (h / 5 % 60, ([] : List (Nat × Nat × Bool))))
      fun (at', acc) y =>
        let n := 4 * (y % 200 + 1) + [0, 0, 1, 2, 3].getD (y / 200 % 5) 0
        let apart := [0, 0, 0, 0, 0, 1, 20, 21, 300].getD (y / 1000 % 9) 0
        (at' + n / 4 + apart - (if y / 9000 % 25 = 0 then 1 else 0),
          (at', n, y / 90000 % 2 == 0) :: acc)
    let upper := clips.2.filterMap fun (s, n, up) => if up then some (s, n) else none
    let lower := clips.2.filterMap fun (s, n, up) => if up then none else some (s, n)
    -- Either, or both, stacked the other way.
    (if h / 300 % 2 = 0 then upper else upper.reverse,
     if h / 600 % 3 = 0 then lower else lower.reverse)
  let edges := [([], [(0, 400)]), ([(0, 400)], []), ([(0, 400)], [(100, 400)]),
    ([(0, 400)], [(99, 400)]), ([(0, 400), (0, 400)], [(100, 400), (100, 800)]),
    ([(0, 400), (0, 400)], [(100, 400)]), ([(100, 400)], [(0, 400)]),
    ([(100, 400), (0, 402)], [(101, 40), (200, 400)]),
    -- Two that touch, stacked the one way above and the other below.
    ([(0, 400), (300, 400)], [(400, 400), (100, 400)])]
  jarr ((edges ++ made).map fun (upper, lower) =>
    let (u, l) := (laneOf 4 0 upper, laneOf 4 10 lower)
    jobj [("upper", jarr (upper.map fun (s, n) => jnats [s, n])),
      ("lower", jarr (lower.map fun (s, n) => jnats [s, n])),
      ("merged", ((mergeLanes 4 u l).map jclips).getD "null")])

/-- `[frames a millisecond, frames, ms, the first half's, the second's, those
left with the head trimmed, whether a second file `ms` later splices]`; a file
too short to split has halves of -1. -/
def wavJson : String :=
  let edges := [1, 8, 48].flatMap fun q =>
    [0, 1, 2, 3, 4, q, 2 * q, 5 * q + 1, 100 * q].flatMap fun n =>
      [-5, 0, 1, 2, 3, 5, 99, 100, 101, 3600000].map fun ms => (q, n, ms)
  let made := (nums 139 120).map fun x =>
    let h := x / 2 ^ 33
    let q := [1, 8, 48].getD (h % 3) 1
    let n := h / 3 % 4000
    (q, n, Int.ofNat (h / 12000 % (n / q + 3)))
  jarr ((edges ++ made).map fun (q, n, ms) =>
    let file := List.range n
    let (a, b) := ((splitFrames q file ms).map fun (a, b) =>
      (Int.ofNat a.length, Int.ofNat b.length)).getD (-1, -1)
    jints [q, n, ms, a, b, (trimHead q file ms).length, if splices q file ms then 1 else 0])

end Splits

/-! ## Shares -/

section TheShares
open Vocara.Shares

/-- `[chest, mix, head, as shown…]`, the shares in 1/1024 of a percent. -/
def sharesJson : String :=
  let d := 1024
  let part := [0, 1, 511, 512, 513, 1023]
  let edges := part.flatMap fun a => part.flatMap fun b => part.map fun c =>
    [33 * d + a, 33 * d + b, 33 * d + c]
  let ends := [[0, 0, 0], [100 * d, 0, 0], [0, 100 * d, 0], [0, 0, 100 * d], [50 * d, 50 * d, 0],
    [100 * d - 1, 1, 0], [0, 100 * d - 1, 0], [100 * d - 512, 0, 0], [100 * d - 513, 0, 0],
    [1, 1, 100 * d - 2], [50 * d + 512, 0, 50 * d - 512]]
  -- Three that make a hundred, now and then off by a bit.
  let made := (nums 149 200).map fun x =>
    let h := x / 2 ^ 33
    let a := h % (100 * d + 1)
    let b := h / 200000 * 7919 % (100 * d - a + 1)
    [a, b, 100 * d - a - b + (if h / 7 % 5 = 0 then 1 else 0)]
  jarr ((ends ++ edges ++ made).map fun l =>
    jnats (l ++ [0, 1, 2].map (whole d (of l))))

end TheShares

def files : List (String × String) :=
  [("lanes.json", lanesJson), ("lanes_merged.json", mergedJson),
   ("lanes_frame_counts.json", frameCountsJson), ("mixer_solo.json", soloJson),
   ("mixer_edits.json", editsJson), ("split.json", splitJson), ("split_merge.json", mergeJson),
   ("split_wav.json", wavJson), ("shares.json", sharesJson)]

end Heard
/-! # Nothing is lost: recordings and files -/

/-- The [i]th draw of a case, from the high bits of its number. -/
def draw (seed i below : Nat) : Nat :=
  ((List.range (i + 1)).foldl (fun s _ => lcg s) (seed + i)) / 2 ^ 33 % below

def pick (l : List α) (n : Nat) (or : α) : α := l.getD (n % l.length) or

def jbool (b : Bool) : String := if b then "true" else "false"
def jint (o : Option Int) : String := match o with | some i => toString i | none => "null"
def jnats (l : List Nat) : String := jarr (l.map toString)

/-! ## The sweep -/

namespace SweepVectors
open Vocara.Sweep

def hour : Int := 3600000
def minute : Int := 60000

/-- How long ago things were made, about the grace window of a day and the
slack that a clock set ahead gets. The present is 0. -/
def ages : List Int := [-40 * day 1, -25 * hour, -day 1 - 10 * minute, -day 1 + 10 * minute,
  -minute, 23 * hour, 25 * hour, day 10]

def deletedFor (created : Int) (n : Nat) : Option Int :=
  pick [none, none, none, none, none, none, none, some created, some (created + 1),
    some (created - 1), some (created - 1)] n none

def assetOf (x i : Nat) : Asset :=
  let created := if draw x (20 * i + 1) 4 ≠ 0 then -40 * day 1
    else pick ages (draw x (20 * i + 2) 97) 0
  { id := i + 1
    content := 1 + draw x (20 * i + 3) 3
    created := created
    updated := if draw x (20 * i + 4) 6 = 0 then max created (-25 * hour) else created
    deleted := deletedFor created (draw x (20 * i + 5) 97)
    recordSynced := draw x (20 * i + 6) 15 = 0
    bytesSynced := draw x (20 * i + 7) 15 = 0
    pending := draw x (20 * i + 8) 2 = 0 }

def rowOf (x n i : Nat) : Sweep.Row :=
  let created := -30 * day 1
  { names := if i < n ∧ draw x (20 * i + 11) 3 ≠ 0 then i + 1 else 1 + draw x (20 * i + 9) n
    created := created
    deleted := pick [none, some (created - 1), some created, some (created + 1),
      some (created + 9000), some (created + 9000), some (created + 9000), some (created + 9000)]
      (draw x (20 * i + 10) 97) none }

/-- What another writer does between the look and the deletion. -/
def write (x : Nat) (lib : Library) (k : Nat) : Library :=
  let i := draw x (300 + 3 * k) (max 1 lib.assets.length)
  let on (f : Asset → Asset) : Library := { lib with assets := lib.assets.modify i f }
  match draw x (301 + 3 * k) 9 with
  | 0 => { lib with transport := true }
  | 1 => on fun a => { a with recordSynced := true }
  | 2 => on fun a => { a with bytesSynced := true }
  | 3 => on fun a => { a with pending := true }
  | 4 => on fun a => { a with deleted := some (a.created + 2) }
  | 5 => { lib with rows := lib.rows.modify (i % max 1 lib.rows.length) fun r =>
      { r with deleted := none } }
  | 6 => { lib with rows := lib.rows ++ [⟨i + 1, -minute, none⟩] }
  | 7 => { lib with rows := lib.rows ++ [⟨i + 1, -minute, some (-minute - 1)⟩] }
  | _ => { lib with parked := lib.parked ++ [i + 1] }

/-- The files of the content [c]: `<hash>.wav`, `<hash>.mp3`, and the mark of
an import of one that is not done. -/
def filesOf (x c : Nat) : List File :=
  let some' (k : Nat) := draw x (400 + 10 * c + k)
  let wav := some' 1 10
  let mp3 := some' 2 4
  let cut := some' 3 6 = 0
  (if wav < 9 then [⟨10 * c, some c, cut, false⟩] else []) ++
  (if mp3 = 0 then [⟨10 * c + 1, some c, false, false⟩] else []) ++
  (if cut then [⟨1000 + 10 * c, none, false, true⟩] else [])

structure Case where
  scan : Library
  meanwhile : Library
  asked : Bool
  minAge : Int
  files : List File
  /-- Bit [n] is whether the [n]th file was moved before the sweep was cut. -/
  done : Nat

def caseOf (x : Nat) : Case :=
  let n := if draw x 212 20 = 0 then 0 else 1 + draw x 200 4
  let rows := if n = 0 then 0 else draw x 201 (n + 3)
  -- Now and then a row names an asset there isn't.
  let lost := if draw x 202 12 = 0 then [⟨n + 1, -30 * day 1, none⟩] else []
  let scan : Library := {
    assets := (List.range n).map (assetOf x)
    rows := (List.range rows).map (rowOf x n) ++ lost
    parked := if n ≠ 0 ∧ draw x 203 5 = 0 then [1 + draw x 204 n] else []
    transport := draw x 205 3 = 0 }
  { scan := scan
    meanwhile := (List.range (if draw x 206 2 = 0 then 0 else 1 + draw x 207 3)).foldl
      (write x) scan
    asked := draw x 208 4 = 0
    minAge := pick [day 1, day 1, 0, hour] (draw x 209 97) 0
    files := (List.range 4).flatMap (fun c => filesOf x (c + 1)) ++
      (if draw x 210 6 = 0 then [⟨2000, none, false, false⟩] else [])
    done := draw x 211 256 }

/-- [lib] of the module's examples, as of the day [d]. -/
def asOf (d : Int) (lib : Library) : Library :=
  { lib with
    assets := lib.assets.map fun a => { a with
      created := a.created - day d, updated := a.updated - day d
      deleted := a.deleted.map (· - day d) }
    rows := lib.rows.map fun r => { r with
      created := r.created - day d, deleted := r.deleted.map (· - day d) } }

def cases : List Case :=
  let of (d : Int) (scan meanwhile : Library) (asked := false) : Case :=
    ⟨asOf d scan, asOf d meanwhile, asked, day 1,
      [⟨10 * 7, some 7, false, false⟩, ⟨10 * 8, some 8, false, false⟩], 0⟩
  [of 10 twoSongs twoSongs, of 13 bothDeleted bothDeleted, of 10 oneDeleted oneDeleted,
   of 10 twiceImported twiceImported, of 10 twiceImported twiceImported true,
   of 10 oneDeleted undone, of 10 oneDeleted pushing, of 10 ⟨[], [], [], false⟩ ⟨[], [], [], false⟩] ++
  (nums 41 320).map caseOf

/-- The clock's part of a record's stamp: as it was made, but for the one of
[ages] that no clock ever told. -/
def wall (a : Asset) : Int := if a.created > day 5 then 0 else a.created

def libJson (lib : Library) : String :=
  jobj [("assets", jarr (lib.assets.map fun a =>
      jarr [toString a.id, toString a.content, toString a.created, toString a.updated,
        jint a.deleted, jbool a.recordSynced, jbool a.bytesSynced, jbool a.pending,
        toString (wall a)])),
    ("rows", jarr (lib.rows.map fun r =>
      jarr [toString r.names, toString r.created, jint r.deleted])),
    ("parked", jnats lib.parked), ("transport", jbool lib.transport)]

def names (l : List File) : String := jnats (l.map (·.name))
def count (n : Option Nat) : String := match n with | some n => toString n | none => "null"

def json : String :=
  jarr (cases.map fun c =>
    let d : Disk := ⟨c.meanwhile, c.files, []⟩
    let stamp (id : Nat) : Int :=
      ((c.meanwhile.assets.find? (·.id = id)).map fun a => max 0 (wall a)).getD 0
    let (after, swept) := sweep c.scan d 0 c.minAge c.asked stamp
    let (last, orphans) := orphanSweep after c.asked
    let moved (f : File) : Bool :=
      ((c.files.findIdx? (· = f)).map fun i => c.done.testBit i).getD false
    let cut := (sweepUpTo moved c.scan d 0 c.minAge c.asked stamp).1
    jobj [("scan", libJson c.scan),
      ("meanwhile", if c.meanwhile = c.scan then "null" else libJson c.meanwhile),
      ("asked", jbool c.asked), ("min_age", toString c.minAge),
      ("files", jarr (c.files.map fun f =>
        jarr [toString f.name, jint (f.content.map Int.ofNat), jbool f.mark])),
      ("swept", count swept),
      ("deleted", jnats (after.lib.assets.filterMap fun a =>
        if a.deleted.isSome then some a.id else none)),
      ("pool", names after.pool), ("orphans", count orphans), ("last", names last.pool),
      ("cut", names cut.pool), ("after_cut", names (orphanSweep cut c.asked).1.pool)])

end SweepVectors

/-! ## Replacing the library -/

namespace LibraryVectors
open Vocara.Replace.Library

/-- A folder in four letters: the library, the copy, the .bak, the marker. -/
def body : Option Body → String
  | none => "-" | some .older => "p" | some .old => "o" | some .new | some .wip => "n"
  | some .torn => "t"

def mark : Option Mark → String
  | none => "-" | some .copying => "c" | some .migrating => "m" | some .failed => "f"
  | some .swapping => "s" | some .done => "d" | some .torn => "t"

def code (d : Dir) : String := body d.live ++ body d.copy ++ body d.bak ++ mark d.marker

/-- The calls that a program makes of `DurableFs`, each with the folder as it
is then, and the folder at the end. -/
def calls (flushes : Bool) (steps : List Step) (d : Dir) : List (String × Dir) × Dir :=
  let (cs, d, _) := steps.foldl (fun (cs, d, sure) s =>
    if s.ifSure ∧ !sure then (cs, d, sure) else
      let d' := s.op.run d
      match s.op with
      | .mark _ => (cs ++ [("marker", d')], d', sure)
      | .sync _ => (cs ++ [("folder", d)], d', sure)
      | .trySync => (cs ++ [("try", d)], d', flushes)
      | .flushCopy => (cs ++ [("copy", d)], d', sure)
      | .liveToBak | .copyToLive | .bakToLive => (cs ++ [("rename", d)], d', sure)
      | _ => (cs, d', sure)) (([] : List (String × Dir)), d, false)
  (cs, d)

def callsJson (cs : List (String × Dir)) : String :=
  jarr (cs.map fun (c, d) => jstr (c ++ " " ++ code d))

def marks : List (Option Mark) := [none, some .copying, some .migrating, some .failed,
  some .swapping, some .done, some .torn]

def dirs (copies : List (Option Body)) : List Dir :=
  [some .old, some .new, none].flatMap fun live => copies.flatMap fun copy =>
    [none, some .older, some .old].flatMap fun bak => marks.map fun m => ⟨live, copy, bak, m⟩

/-- Every folder through `recover_if_needed` and `discard_backup`. -/
def recoveries : String :=
  jarr ((dirs [none, some .new, some .torn]).flatMap fun d => [true, false].map fun flushes =>
    let (cs, last) := calls flushes (recover d) d
    jobj [("folder", jstr (code d)), ("flushes", jbool flushes), ("calls", callsJson cs),
      ("recovered", jstr (code last)), ("discarded", jstr (code (Op.discard.run last))),
      ("again", jarr (cs.map fun (_, d) => jstr (code (seenAfter (recover d) d))))])

/-- Whether a launch can come to begin with [d]. -/
def canBegin (d : Dir) : Bool :=
  d.live.isSome || (d.marker = some .swapping &&
    (d.copy = some .new || (d.copy = none && d.bak = some .old)))

/-- Whole launches, and for each call that they make the launch after one that
ended there. -/
def launches : String :=
  jarr (((dirs [none, some .new, some .torn]).filter canBegin).zipIdx.flatMap fun (d, i) =>
    [true, false].map fun works =>
      let flushes := (i + if works then 0 else 1) % 3 ≠ 0
      let (cs, last) := calls flushes (launch works d) d
      jobj [("folder", jstr (code d)), ("works", jbool works), ("flushes", jbool flushes),
        ("calls", callsJson cs), ("end", jstr (code last)),
        ("next", jarr (cs.map fun (_, d) => jstr (code (seenAfter (launch true d) d))))])

def json : String := jobj [("recoveries", recoveries), ("launches", launches)]

end LibraryVectors

/-! ## Replacing the app -/

namespace AppVectors
open Vocara.Replace.App

/-- A folder in five letters: the app, the new one and the previous one beside
it, whether they are noted, and whether the staged one is there. -/
def body : Option Body → String
  | none => "-" | some .old => "o" | some .new => "n" | some .half => "h"

def code (d : Dir) : String :=
  body d.target ++ body d.new ++ body d.previous ++ (if d.note then "+" else "-") ++
    if d.staging then "+" else "-"

/-- The folder after each step of the helper's, but for a deletion halfway. -/
def states (ops : List Vocara.Replace.App.Op) (d : Dir) : List Dir :=
  (ops.foldl (fun (ds, d) op =>
    let d' := op.run d
    (if op = .tearNew ∨ op = .tearPrevious then ds else ds ++ [d'], d')) ([], d)).1

def courses : List Course :=
  [{ quits := false }] ++
  ([0, 1, 3, 137].flatMap fun status => [{ status }, { status, putsAside := false }]) ++
  ([0, 1, 137].map fun status => { exchanged := false, status }) ++
  ([({} : Course), { putsAside := false }, { putsIn := false },
    { putsIn := false, putsBack := false }].map fun c =>
      { c with exchanged := false, status := renameInstead })

/-- What the launch after leaves, once the staged app is gone. -/
def cleared (d : Dir) : Dir :=
  let d := { d with staging := false }
  seenAfter (clearing true d) d

/-- The helper's script, and the launch after it, or after it was ended at each
of its steps. -/
def scripts : String :=
  jarr (courses.map fun c =>
    let start := seenAfter [.writeNote, .beginCopy, .endCopy] installed
    let ds := states (script c) start
    jobj [("quits", jbool c.quits), ("exchanged", jbool c.exchanged),
      ("status", toString c.status), ("aside", jbool c.putsAside), ("in", jbool c.putsIn),
      ("back", jbool c.putsBack), ("states", jarr (ds.map fun d => jstr (code d))),
      ("cleared", jarr (ds.map fun d => jstr (code (cleared d))))])

/-- Every folder through `clear_finished_swaps`. -/
def clearings : String :=
  let beside : List (Option Body) := [none, some .old, some .new, some .half]
  jarr ([none, some .old, some .new].flatMap fun target => beside.flatMap fun new =>
    beside.flatMap fun previous => [true, false].flatMap fun note =>
      [true, false].flatMap fun staging => [true, false].map fun flushes =>
        let d : Dir := ⟨target, new, previous, note, staging⟩
        jarr [jstr (code d), jbool flushes, jstr (code (seenAfter (clearing flushes d) d))])

def versionTexts : List (List Char) := List.map String.toList
  ["0.3.0", "0.3.1", "0.4", "0.4.0", "v0.4.0", " 0.4.0\n", "0.4.0+7", "0.4.0-rc.1", "0.10.0",
   "V1.0", "1.0.0", "1.0.0 +7", "vv1.0", "v 1.0", "1..0", "", "nightly", "1.0-beta+2", "2"]

def upgrades : String :=
  jarr (versionTexts.flatMap fun running => versionTexts.map fun candidate =>
    jarr [jtext running, jtext candidate,
      match ensureUpgrade running candidate with
      | some v => jtext v
      | none => "null"])

def json : String :=
  let exchange (accepted : Bool) :=
    let (made, status) := exchangeWith accepted true
    jarr [jbool accepted, jbool made, toString status]
  jobj [("scripts", scripts), ("clearings", clearings), ("upgrades", upgrades),
    ("exchanges", jarr [exchange true, exchange false])]

end AppVectors

/-! ## A take, from REC until it is in the song -/

namespace RecordingVectors
open Vocara.Recording

def lane : Lane → String
  | .had n => s!"t{n}" | .made op => s!"made{op}"

def laneOr (l : Option Lane) (none : String) : String := (l.map lane).getD none

def sign (b : Bool) : String := if b then "+" else "-"

def event : Event → String
  | .record => "rec" | .stop => "stop" | .back => "back" | .lost => "lost" | .dispose => "gone"
  | .quitCancel => "quit start" | .quitStop => "quit take"
  | .edit on => "edit " ++ sign on
  | .granted yes => "mic " ++ sign yes
  | .setUp selected => "setup " ++ laneOr selected "-"
  | .created ok => "lane " ++ sign ok
  | .sounds yes => "sound " ++ sign yes
  | .started => "started"
  | .discarded op => s!"discarded {op}"
  | .resynced op ok => s!"synced {op} " ++ sign ok
  | .placed => "placed" | .retry => "retry"
  | .read r there => "read " ++ (match r with
      | .clean => "clean" | .partly => "partly" | .unreadable => "unreadable" | .held => "held"
      | .threw => "threw") ++ " " ++ sign there
  | .saved ok kept there => "saved " ++ sign ok ++ sign kept ++ sign there

def startText (x : Start) : String :=
  toString x.op ++ (match x.stage with
    | .arming => "a" | .resyncing => "y" | .discarding => "d") ++
  (if x.awaitingMic then "w" else "") ++ (if x.creating then "c" else "") ++
  (if x.setUp then "s" else "") ++ (if x.created.isSome then "l" else "")

def stopText (x : Stop) : String :=
  s!"{x.op}:{x.take}" ++ (match x.stage with
    | .placing => "p" | .awaitingGate => "g" | .reading => "r" | .saving .first => "1"
    | .saving .retry => "2" | .saving .last => "3" | .resyncing => "y") ++
  " " ++ laneOr x.target "-" ++ "/" ++ laneOr x.staged "-"

def waiterText : Waiter → String
  | .leave .. => "b" | .quitCancel .. => "c" | .quitStop _ => "q"

/-- What became of take [t]: it records, it lands, it is in the song (and in
which lane), its file is left, or was deleted. -/
def whereText (s : State) (t : Nat) : String :=
  toString t ++
    (if s.records = some t then "r" else if s.landing = some t then "l"
      else match s.song.find? (·.1 = t) with
        | some (_, l) => "@" ++ laneOr l "new"
        | none => if s.left.contains t then "f" else if s.dropped.contains t then "x" else "?")

/-- The state in a line: the flags (starting, cancelling, stopping, leaving, the
start position held), the lane and generation of the last setup, the starts,
the stop, who waits, how often the page left, the lanes taken back, and every
take. -/
def digest (s : State) : String :=
  let flag (b : Bool) (c : String) := if b then c else ""
  "|".intercalate [
    flag s.starting "s" ++ flag (s.cancelling || s.starts.any (·.stage = .discarding)) "c" ++
      flag s.stopping "p" ++ flag s.leaving "l" ++ flag s.held "h",
    laneOr s.target "-" ++ s!" {s.generation}",
    " ".intercalate (s.starts.map startText),
    (s.stop.map stopText).getD "",
    String.join (s.waiters.map waiterText) ++ s!" {s.leaves}",
    " ".intercalate (s.discarded.reverse.map fun (_, l) => lane l),
    " ".intercalate (s.recorded.reverse.map (whereText s))]

/-- The answers that [s] waits for, each with something to say from [x]. -/
def awaited (s : State) (x : Nat) : List Event :=
  let yes k := decide (draw x k 8 ≠ 0)
  let lanes : List (Option Lane) :=
    [some (.had 1), some (.had 1), some (.had 2), none, none, none] ++ s.song.map (·.2)
  let read : Read := pick [.clean, .clean, .clean, .clean, .partly, .unreadable, .held, .threw]
    (draw x 21 97) .clean
  let answers : List Event := [.granted (yes 22), .setUp (pick lanes (draw x 23 97) none),
    .created (yes 24), .sounds (yes 25), .started, .placed, .retry, .read read (yes 26),
    .saved (draw x 27 4 ≠ 0) (draw x 28 4 ≠ 0) (draw x 29 4 ≠ 0)]
  (answers ++ (List.range s.nextOp).flatMap fun op =>
    [Event.discarded op, .resynced op (yes (30 + op))]).filter (owes s)

/-- A press, an answer, or now and then an answer that nobody waits for. -/
def next (s : State) (x : Nat) : Event :=
  let owed := awaited s x
  let kind := draw x 1 100
  let op := draw x 2 (s.nextOp + 1)
  if kind < 68 ∧ owed ≠ [] then pick owed (draw x 3 97) .record
  else if 68 ≤ kind ∧ kind < 76 then
    pick [.discarded op, .resynced op true, .resynced op false, .placed, .retry, .started,
      .created true, .created false, .saved true true true, .granted true, .sounds true,
      .setUp (some (.had 2))] (draw x 4 97) .record
  else pick [.record, .record, .record, .record, .record, .record, .stop, .stop, .stop, .back,
    .quitCancel, .quitStop, .lost, .edit true, .edit false,
    if draw x 5 3 = 0 then .dispose else .record] (draw x 6 97) .record

/-- Answers until nothing is awaited. -/
def finish : Nat → Nat → State → List Event
  | 0, _, _ => []
  | n + 1, x, s =>
    match awaited s (x + 7919 * n) with
    | [] => []
    | e :: es =>
      let e := pick (e :: es) (draw (x + 7919 * n) 7 97) e
      e :: finish n x (step s e)

def course (x : Nat) : List Event :=
  let (es, s) := (List.range 24).foldl (fun (es, s) n =>
    let e := next s (x + 104729 * (n + 1))
    (es ++ [e], step s e)) (([] : List Event), fresh)
  es ++ Event.edit false :: finish 40 x (step s (.edit false))

/-- The courses of the module's examples, and each way that a take's end can
go. -/
def told : List (List Event) :=
  let one := [Event.record, .granted true, .setUp (some (.had 1)), .sounds true, .started]
  [armed 1 ++ [.stop] ++ landed,
    [.record, .granted true, .setUp (some (.had 1)), .setUp (some (.had 2)), .sounds true, .started,
      .stop, .setUp (some (.had 2))] ++ landed,
    [.record, .granted true, .setUp none, .stop, .back, .created true, .sounds true, .started,
      .discarded 1],
    armed 1 ++ [.stop, .placed, .read .clean true, .saved false false true, .saved true false true,
      .saved false false true],
    armed 1 ++ [.quitStop] ++ landed,
    armed 1 ++ [.dispose, .quitCancel],
    one ++ [.stop] ++ landed ++ [.record, .granted true, .setUp none, .created true, .resynced 1 true,
      .quitCancel, .sounds true, .started, .discarded 3],
    one ++ [.back] ++ landed ++ [.record, .resynced 1 true, .record],
    -- An earlier take's players fail to come in step while the next records.
    one ++ [.stop] ++ landed ++ one ++ [.resynced 1 false, .stop] ++ landed,
    one ++ [.stop] ++ landed ++ one ++ [.resynced 1 false, .resynced 3 false],
    -- Back again and again while the first waits.
    [.record, .back, .back, .granted true, .back, .started, .back],
    one ++ [.resynced 1 true, .back, .back, .placed, .back, .read .clean true, .back,
      .saved true true true]] ++
  ([Read.clean, .partly, .unreadable, .held, .threw].flatMap fun r => [true, false].map fun there =>
    one ++ [.resynced 1 true, .lost, .edit true, .placed, .retry, .edit false, .retry, .read r there,
      .saved true true true, .resynced 2 true]) ++
  ([(true, true), (true, false), (false, true), (false, false)].flatMap fun (ok, kept) =>
    [true, false].flatMap fun there => [(true, true), (true, false), (false, true),
      (false, false)].map fun (ok', kept') =>
      one ++ [.quitStop, .placed, .read .clean true, .saved ok kept there, .saved ok' kept' true,
        .saved true true true])

/-- Each event with the state after it, where that changed. -/
def courseJson (es : List Event) : String :=
  let (out, _) := es.foldl (fun (out, s) e =>
    let s' := step s e
    (out ++ [jarr [jstr (event e), jstr (if s' = s then "" else digest s')]], s')) ([], fresh)
  jarr out

def json : String :=
  "[" ++ ",\n".intercalate ((told ++ (nums 43 240).map course).map courseJson) ++ "]"

end RecordingVectors

def main (args : List String) : IO Unit := do
  let dir := args.headD "vectors"
  IO.FS.createDirAll dir
  let files := [("ulid.json", ulidJson), ("hlc_packed.json", hlcPackedJson),
    ("hlc_order.json", hlcOrderJson), ("hlc_tick.json", hlcTickJson),
    ("hlc_advance.json", hlcAdvanceJson), ("lww.json", lwwJson),
    ("version.json", versionJson), ("ring.json", ringJson),
    ("canonical.json", canonicalJson), ("reconcile.json", reconcileJson),
    ("lru.json", lruJson), ("oplog.json", oplogJson),
    ("lrc_roundtrip.json", lrcRoundtripJson), ("lrc_parse.json", lrcParseJson),
    ("lrc_budget.json", lrcBudgetJson), ("align.json", alignJson),
    ("sweep.json", SweepVectors.json), ("replace_library.json", LibraryVectors.json),
    ("replace_app.json", AppVectors.json), ("recording.json", RecordingVectors.json)]
  for (name, body) in files ++ Heard.files do
    IO.FS.writeFile (dir ++ "/" ++ name) (body ++ "\n")
    IO.println s!"wrote {dir}/{name}"
