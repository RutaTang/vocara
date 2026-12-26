/-!
# The sweep of audio that the user is done with

Mirrors `vocara_store::db::asset_store`: `unreferenced`, `named_by`,
`contents`, `TOMBSTONE_SQL`, `sweep_unreferenced_in` and
`sweep_orphan_pool_files_in`. Every take and song in the library is an audio
file in one folder (the pool), named after its content; an *asset* is the
library's record of one, and clips, technique examples and songs are *rows*
that name an asset. At each launch, and in a repair, the sweep deletes the
records nothing uses any more and moves their files to the trash.

The library is what the sweep reads of it: per asset its content, its stamps,
whether a sync may have it, and which rows, in use, deleted or *parked* (held
back by a sync that could not apply them), name it. A row is *in doubt* when
it reads as deleted before it was made: the clock was set back since, or a bit
of it is damaged.

Proved here, for any library, any change that another writer makes to it
between the sweep's look and its deletion, and a crash after any step:

* `sweep_keeps`: no file leaves the pool while a row in use or a parked one
  names an asset with that audio, or, unless the user was asked, one in doubt;
* `orphan_sweep_keeps`: the same of the sweep of leftover files;
* `sweep_keeps_what_another_has`: two assets with the same audio keep it until
  both are gone;
* `swept_was_unused`: a record is deleted only if at the look nothing used it,
  and no sync had it at the look *or* at the deletion;
* `sweep_spares_what_is_named`: with nobody writing in between (the sweep has
  the library to itself, `WriteGate`), no record that a row in use names is
  deleted;
* `done_with_is_reclaimed`: what the user deleted does leave the pool;
* `crash_then_orphan_sweep`: cut short after any of its moves, the next sweep
  ends in the pool the whole sweep would have led to;
* `sweep_loses_no_file`, `orphan_sweep_loses_no_file`: every file is in the
  pool or in the trash afterwards;
* `damaged_library_moves_nothing`: a library that names an asset it doesn't
  have keeps every file and every record.

The model leaves out SQLite, the file system (a move that fails leaves the
file where it is), the trash's own rules, and a write between the deletion's
commit and the look at what is still in use, which the gate keeps out.
-/

namespace Vocara.Sweep

/-- One row of `assets`. Times are milliseconds; `content` stands for the
content hash. -/
structure Asset where
  id : Nat
  content : Nat
  created : Int
  updated : Int
  deleted : Option Int := none
  recordSynced : Bool := false
  bytesSynced : Bool := false
  /-- An entry of the journal about it still waits to be sent. -/
  pending : Bool := false
  deriving Repr, DecidableEq

/-- A row that names an asset (`ASSET_REF_COLUMNS`). -/
structure Row where
  names : Nat
  created : Int
  deleted : Option Int := none
  deriving Repr, DecidableEq

structure Library where
  assets : List Asset
  rows : List Row
  /-- The assets that parked rows name. -/
  parked : List Nat := []
  /-- A sync has ever been tried (`transport_seen`). -/
  transport : Bool := false
  deriving Repr, DecidableEq

/-! ## The rows that name an asset (`named_by`) -/

def Row.inUse (r : Row) : Bool := r.deleted.isNone
def Row.wasDeleted (r : Row) : Bool := r.deleted.isSome

/-- `deleted_at < created_at`. -/
def before (created : Int) : Option Int → Bool
  | some d => d < created
  | none => false

def Row.inDoubt (r : Row) : Bool := before r.created r.deleted

def Library.namedBy (lib : Library) (which : Row → Bool) (id : Nat) : Bool :=
  lib.rows.any fun r => which r && r.names == id

/-! ## What may be reclaimed (`unreferenced`) -/

/-- A sync may have the asset, or may be sending it. -/
def Library.syncMayHave (lib : Library) (a : Asset) : Bool :=
  a.recordSynced || a.bytesSynced || (lib.transport && a.pending)

/-- `FUTURE_STAMP_SLACK_MS`. -/
def slack : Int := 86400000

/-- Too young: whatever names it may not be saved yet. -/
def Asset.young (a : Asset) (now minAge : Int) : Bool :=
  let newest := max a.created a.updated
  !decide (newest > now + slack) && decide (now - newest < minAge)

structure Candidate where
  id : Nat
  content : Nat
  letGo : Bool
  deriving Repr, DecidableEq

def Library.unreferenced (lib : Library) (now minAge : Int) : List Candidate :=
  lib.assets.filterMap fun a =>
    if a.deleted.isNone && !lib.syncMayHave a then
      if lib.parked.contains a.id || lib.namedBy Row.inUse a.id then none
      else if a.young now minAge then none
      else some ⟨a.id, a.content,
        lib.namedBy Row.wasDeleted a.id && !lib.namedBy Row.inDoubt a.id⟩
    else none

def Library.candidates (lib : Library) (now minAge : Int) (asked : Bool) : List Candidate :=
  (lib.unreferenced now minAge).filter fun c => c.letGo || asked

/-! ## The deletion of the records (`TOMBSTONE_SQL`) -/

/-- The conditions of the UPDATE itself, read again with the write. -/
def Library.stillFree (lib : Library) (a : Asset) : Bool :=
  a.deleted.isNone && !lib.syncMayHave a

/-- Deletes the records of [cands] in the library as it is by then, each
stamped by [stamp]. -/
def Library.tombstone (lib : Library) (cands : List Candidate) (stamp : Nat → Int) : Library :=
  { lib with
    assets := lib.assets.map fun a =>
      if cands.any (·.id == a.id) && lib.stillFree a then
        { a with deleted := some (stamp a.id), updated := stamp a.id, pending := true }
      else a }

/-- The candidates whose record that deleted. -/
def Library.tombstoned (lib : Library) (cands : List Candidate) : List Candidate :=
  cands.filter fun c => lib.assets.any fun a => a.id == c.id && lib.stillFree a

/-! ## Whose content stays (`contents`) -/

def Library.assetInUse (lib : Library) (a : Asset) : Bool :=
  a.deleted.isNone || (lib.parked.contains a.id || lib.namedBy Row.inUse a.id)

def Library.assetInDoubt (lib : Library) (a : Asset) : Bool :=
  before a.created a.deleted || lib.namedBy Row.inDoubt a.id

/-- `contents().in_use`. -/
def Library.used (lib : Library) (h : Nat) : Bool :=
  lib.assets.any fun a => a.content == h && lib.assetInUse a

/-- `contents().in_doubt`. -/
def Library.doubted (lib : Library) (h : Nat) : Bool :=
  !lib.used h && lib.assets.any fun a => a.content == h && !lib.assetInUse a && lib.assetInDoubt a

/-- `contents().gone`. -/
def Library.gone (lib : Library) (h : Nat) : Bool :=
  !lib.used h && !lib.doubted h &&
    lib.assets.any fun a => a.content == h && !lib.assetInUse a && !lib.assetInDoubt a

/-! ## The files -/

/-- A file of the pool: its content, `none` for a copy cut off, and whether an
import of it is not done, or this is the mark that says so. -/
structure File where
  name : Nat
  content : Option Nat
  unfinished : Bool := false
  mark : Bool := false
  deriving Repr, DecidableEq

structure Disk where
  lib : Library
  pool : List File
  trash : List File := []
  deriving Repr, DecidableEq

/-- Moves the files that [which] picks to the trash. -/
def Disk.move (d : Disk) (which : File → Bool) : Disk :=
  { d with pool := d.pool.filter (!which ·), trash := d.trash ++ d.pool.filter which }

/-- Whether the sweep, having deleted [swept], takes [f] from the pool. -/
def Library.reclaims (lib : Library) (asked : Bool) (swept : List Candidate) (f : File) : Bool :=
  f.content.any fun h =>
    swept.any (·.content == h) && !(lib.used h || (lib.doubted h && !asked))

/-- `LibraryCheck::passed`: no row in use names an asset there isn't. -/
def Library.sound (lib : Library) : Bool :=
  lib.rows.all fun r => !r.inUse || lib.assets.any (·.id == r.names)

/-- `sweep_unreferenced_in`, stopped after it moved the files [done] picks (all
of them in a sweep that ran to its end). [scan] is the library as it looked at
it, `d.lib` the one it finds as it deletes. Returns how many records it
deleted, `none` when it refused. -/
def sweepUpTo (done : File → Bool) (scan : Library) (d : Disk) (now minAge : Int)
    (asked : Bool) (stamp : Nat → Int) : Disk × Option Nat :=
  let cands := scan.candidates now minAge asked
  if cands.isEmpty then (d, some 0)
  else if !d.lib.sound then (d, none)
  else
    let swept := d.lib.tombstoned cands
    let lib := d.lib.tombstone cands stamp
    ({ d with lib := lib }.move fun f => lib.reclaims asked swept f && done f, some swept.length)

def sweep := sweepUpTo fun _ => true

/-- `of_no_row`: a file this library doesn't know to be done with. -/
def Library.ofNoRow (lib : Library) (f : File) : Bool :=
  f.content.any fun h =>
    let known := lib.gone h || (f.unfinished && !lib.doubted h)
    !lib.used h && !known

def Library.leaves (lib : Library) (asked : Bool) (f : File) : Bool :=
  !(f.content.any lib.used || (lib.ofNoRow f && !asked))

/-- `sweep_orphan_pool_files_in`. -/
def orphanSweep (d : Disk) (asked : Bool) : Disk × Option Nat :=
  let out := d.pool.filter (d.lib.leaves asked)
  if out.isEmpty then (d, some 0)
  else if !d.lib.sound then (d, none)
  else
    ({ d with
        pool := d.pool.filter (!d.lib.leaves asked ·)
        trash := d.trash ++ out.filter (!·.mark) },
      some (out.filter (!·.mark)).length)

/-! ## What a singer relies on -/

/-- Something still wants the audio [h]: a row in use, or a parked one, names
an asset with it, or, unless the user was asked, it is in doubt whether such
an asset, or a row that names it, was deleted. -/
def Library.Wants (lib : Library) (asked : Bool) (h : Nat) : Prop :=
  ∃ a ∈ lib.assets, a.content = h ∧
    (lib.namedBy Row.inUse a.id = true ∨ a.id ∈ lib.parked ∨
      (asked = false ∧ lib.assetInDoubt a = true))

theorem keeps_wanted {lib : Library} {asked : Bool} {h : Nat} (w : lib.Wants asked h) :
    lib.used h = true ∨ (lib.doubted h = true ∧ asked = false) := by
  obtain ⟨a, ha, hc, w⟩ := w
  by_cases hu : lib.used h = true
  · exact .inl hu
  · right
    have hnot : ∀ b ∈ lib.assets, b.content = h → lib.assetInUse b = false := by
      intro b hb hbc
      cases hb' : lib.assetInUse b with
      | false => rfl
      | true => exact absurd (List.any_eq_true.2 ⟨b, hb, by simp [hbc, hb']⟩) hu
    have hau := hnot a ha hc
    rcases w with w | w | ⟨hask, w⟩
    · simp [Library.assetInUse, w] at hau
    · simp [Library.assetInUse, w] at hau
    · refine ⟨?_, hask⟩
      simp only [Library.doubted, Bool.and_eq_true, Bool.not_eq_true']
      exact ⟨by simpa using hu, List.any_eq_true.2 ⟨a, ha, by simp [hc, hau, w]⟩⟩

/-- Deleting records takes no name and no doubt away. -/
theorem wants_tombstone {lib : Library} {asked : Bool} {h : Nat} (w : lib.Wants asked h)
    (cands : List Candidate) (stamp : Nat → Int) :
    (lib.tombstone cands stamp).Wants asked h := by
  obtain ⟨a, ha, hc, w⟩ := w
  let b := if cands.any (·.id == a.id) && lib.stillFree a then
    { a with deleted := some (stamp a.id), updated := stamp a.id, pending := true } else a
  have hb : b ∈ (lib.tombstone cands stamp).assets := List.mem_map.2 ⟨a, ha, rfl⟩
  have hid : b.id = a.id := by simp only [b]; split <;> rfl
  have hcontent : b.content = a.content := by simp only [b]; split <;> rfl
  refine ⟨b, hb, hcontent.trans hc, ?_⟩
  rcases w with w | w | ⟨hask, w⟩
  · exact .inl (by rw [hid]; exact w)
  · exact .inr (.inl (by rw [hid]; exact w))
  · refine .inr (.inr ⟨hask, ?_⟩)
    simp only [Library.assetInDoubt, Bool.or_eq_true] at w ⊢
    rcases w with w | w
    · -- A record that reads as deleted is not deleted again.
      have : b = a := by
        have : lib.stillFree a = false := by
          cases hd : a.deleted with
          | none => simp [before, hd] at w
          | some _ => simp [Library.stillFree, hd]
        simp [b, this]
      rw [this]; exact .inl w
    · exact .inr (by rw [hid]; exact w)

/-- **No audio leaves the pool while something wants it**, whatever another
writer did to the library since the sweep looked at it ([scan] is any library
at all), and wherever the sweep was cut short. -/
theorem sweep_keeps (done : File → Bool) (scan : Library) (d : Disk) (now minAge : Int)
    (asked : Bool) (stamp : Nat → Int) {f : File} {h : Nat} (hf : f ∈ d.pool)
    (hc : f.content = some h) (w : d.lib.Wants asked h) :
    f ∈ (sweepUpTo done scan d now minAge asked stamp).1.pool := by
  unfold sweepUpTo
  dsimp only
  split
  · exact hf
  split
  · exact hf
  · refine List.mem_filter.2 ⟨hf, ?_⟩
    have := keeps_wanted (wants_tombstone w (scan.candidates now minAge asked) stamp)
    rcases this with h1 | ⟨h1, h2⟩ <;> simp [Library.reclaims, hc, h1]
    simp [h2]

/-- The sweep of leftover files, too, takes none that something wants. -/
theorem orphan_sweep_keeps (d : Disk) (asked : Bool) {f : File} {h : Nat} (hf : f ∈ d.pool)
    (hc : f.content = some h) (w : d.lib.Wants asked h) :
    f ∈ (orphanSweep d asked).1.pool := by
  unfold orphanSweep
  dsimp only
  split
  · exact hf
  split
  · exact hf
  · refine List.mem_filter.2 ⟨hf, ?_⟩
    rcases keeps_wanted w with h1 | ⟨h1, h2⟩
    · simp [Library.leaves, hc, h1]
    · have hu : d.lib.used h = false := by
        simp only [Library.doubted, Bool.and_eq_true, Bool.not_eq_true'] at h1; exact h1.1
      have hg : d.lib.gone h = false := by simp [Library.gone, h1]
      simp [Library.leaves, Library.ofNoRow, hc, h1, h2, hu, hg]

/-- The sweep looks at a file by its content alone: **of two assets with the
same audio, the one that is left keeps it**, live or named by a row in use. -/
theorem sweep_keeps_what_another_has (scan : Library) (d : Disk) (now minAge : Int)
    (asked : Bool) (stamp : Nat → Int) {f : File} {b : Asset} (hf : f ∈ d.pool)
    (hc : f.content = some b.content) (hb : b ∈ d.lib.assets) (live : b.deleted = none)
    (stays : ∀ c ∈ scan.candidates now minAge asked, c.id ≠ b.id) :
    f ∈ (sweep scan d now minAge asked stamp).1.pool := by
  unfold sweep sweepUpTo
  dsimp only
  split
  · exact hf
  split
  · exact hf
  · refine List.mem_filter.2 ⟨hf, ?_⟩
    have hsame : ((scan.candidates now minAge asked).any (·.id == b.id)) = false := by
      rw [Bool.eq_false_iff]; intro h
      obtain ⟨c, hc, he⟩ := List.any_eq_true.1 h
      exact stays c hc (by simpa using he)
    have hused : (d.lib.tombstone (scan.candidates now minAge asked) stamp).used b.content
        = true := by
      refine List.any_eq_true.2 ⟨b, List.mem_map.2 ⟨b, hb, by simp [hsame]⟩, ?_⟩
      simp [Library.assetInUse, live]
    simp [Library.reclaims, hc, hused]

/-- **Which records go**: one that is deleted by the sweep was, at the look,
live, unknown to any sync, old enough, named by no row in use and by no parked
one, and let go unless the user was asked; and as it was deleted it still was
live and unknown to any sync. So a push that began in between is not cut off. -/
theorem swept_was_unused {scan lib : Library} {now minAge : Int} {asked : Bool}
    {stamp : Nat → Int} {a : Asset} (ha : a ∈ lib.assets) (live : a.deleted = none)
    (gone : ∃ b ∈ (lib.tombstone (scan.candidates now minAge asked) stamp).assets,
      b.id = a.id ∧ b.deleted ≠ none)
    (unique : ∀ b ∈ lib.assets, b.id = a.id → b = a) :
    lib.syncMayHave a = false ∧
    ∃ b ∈ scan.assets, b.id = a.id ∧ b.deleted = none ∧ scan.syncMayHave b = false ∧
      b.young now minAge = false ∧ scan.namedBy Row.inUse a.id = false ∧ a.id ∉ scan.parked ∧
      (asked = false → scan.namedBy Row.wasDeleted a.id = true ∧
        scan.namedBy Row.inDoubt a.id = false) := by
  obtain ⟨d, hd, hid, hdel⟩ := gone
  obtain ⟨c, hc, he⟩ := List.mem_map.1 hd
  have hca : c = a := by
    refine unique c hc ?_
    rw [← hid, ← he]; split <;> rfl
  subst hca
  split at he
  · rename_i hif
    simp only [Bool.and_eq_true] at hif
    obtain ⟨hany, hfree⟩ := hif
    refine ⟨by simpa [Library.stillFree, live] using hfree, ?_⟩
    obtain ⟨k, hk, hkid⟩ := List.any_eq_true.1 hany
    obtain ⟨hk, hgo⟩ := List.mem_filter.1 hk
    obtain ⟨b, hb, hbk⟩ := List.mem_filterMap.1 hk
    split at hbk
    · rename_i h1
      split at hbk
      · cases hbk
      split at hbk
      · cases hbk
      rename_i h2 h3
      cases hbk
      have hkid : b.id = c.id := by simpa using hkid
      simp only [Bool.and_eq_true, Option.isNone_iff_eq_none, Bool.not_eq_true'] at h1
      simp only [Bool.or_eq_true, not_or, List.contains_iff_mem, hkid] at h2
      refine ⟨b, hb, hkid, h1.1, h1.2, by simpa using h3, by simpa using h2.2, h2.1, ?_⟩
      intro hask
      simpa [hask, hkid] using hgo
    · cases hbk
  · subst he
    exact absurd live hdel

/-- With nobody writing in between, **no record that a row in use, or a parked
one, names is deleted.** -/
theorem sweep_spares_what_is_named {lib : Library} {now minAge : Int} {asked : Bool}
    {stamp : Nat → Int} {a : Asset} (ha : a ∈ lib.assets)
    (named : lib.namedBy Row.inUse a.id = true ∨ a.id ∈ lib.parked) :
    a ∈ (lib.tombstone (lib.candidates now minAge asked) stamp).assets := by
  refine List.mem_map.2 ⟨a, ha, ?_⟩
  have : (lib.candidates now minAge asked).any (·.id == a.id) = false := by
    rw [Bool.eq_false_iff]; intro h
    obtain ⟨k, hk, hkid⟩ := List.any_eq_true.1 h
    obtain ⟨b, _, hbk⟩ := List.mem_filterMap.1 (List.mem_filter.1 hk).1
    split at hbk
    · split at hbk
      · cases hbk
      split at hbk
      · cases hbk
      rename_i h2 _
      cases hbk
      have hkid : b.id = a.id := by simpa using hkid
      apply h2
      simpa [hkid, or_comm] using named
    · cases hbk
  simp [this]

/-- Every file of the pool is, afterwards, in the pool or in the trash. -/
theorem sweep_loses_no_file (done : File → Bool) (scan : Library) (d : Disk) (now minAge : Int)
    (asked : Bool) (stamp : Nat → Int) {f : File} (hf : f ∈ d.pool ∨ f ∈ d.trash) :
    let d' := (sweepUpTo done scan d now minAge asked stamp).1
    f ∈ d'.pool ∨ f ∈ d'.trash := by
  unfold sweepUpTo
  simp only
  split
  · exact hf
  split
  · exact hf
  · simp only [Disk.move, List.mem_filter, List.mem_append]
    rcases hf with hf | hf
    · cases h : (d.lib.tombstone (scan.candidates now minAge asked) stamp).reclaims asked
          (d.lib.tombstoned (scan.candidates now minAge asked)) f && done f
      · exact .inl ⟨hf, by simp [h]⟩
      · exact .inr (.inr ⟨hf, rfl⟩)
    · exact .inr (.inl hf)

/-- The same of the sweep of leftover files, which deletes only the empty marks
of imports cut short. -/
theorem orphan_sweep_loses_no_file (d : Disk) (asked : Bool) {f : File}
    (hf : f ∈ d.pool ∨ f ∈ d.trash) (hm : f.mark = false) :
    let d' := (orphanSweep d asked).1
    f ∈ d'.pool ∨ f ∈ d'.trash := by
  unfold orphanSweep
  simp only
  split
  · exact hf
  split
  · exact hf
  · simp only [List.mem_filter, List.mem_append]
    rcases hf with hf | hf
    · cases h : d.lib.leaves asked f
      · exact .inl ⟨hf, by simp⟩
      · exact .inr (.inr ⟨⟨hf, rfl⟩, by simp [hm]⟩)
    · exact .inr (.inl hf)

/-- A library that names what it doesn't have has lost something: **nothing is
moved and no record deleted**, by either sweep. -/
theorem damaged_library_moves_nothing (scan : Library) (d : Disk) (now minAge : Int)
    (asked : Bool) (stamp : Nat → Int) (h : d.lib.sound = false) :
    (sweep scan d now minAge asked stamp).1 = d ∧ (orphanSweep d asked).1 = d := by
  constructor
  · simp only [sweep, sweepUpTo, h, Bool.not_false, if_true]; split <;> rfl
  · simp only [orphanSweep, h, Bool.not_false, if_true]; split <;> rfl

/-! ## A crash, and the sweep after it -/

/-- The content that a deleted record had, no matter by which sweep, is known
to be done with or stays for a reason: what the sweep would take, the sweep of
leftover files takes. -/
theorem reclaims_leaves {scan lib : Library} {now minAge : Int} {asked : Bool}
    {stamp : Nat → Int} {f : File}
    (same : ∀ c ∈ scan.candidates now minAge asked, ∀ a ∈ lib.assets,
      a.id = c.id → a.content = c.content)
    (h : (lib.tombstone (scan.candidates now minAge asked) stamp).reclaims asked
      (lib.tombstoned (scan.candidates now minAge asked)) f = true) :
    (lib.tombstone (scan.candidates now minAge asked) stamp).leaves asked f = true := by
  generalize hcands : scan.candidates now minAge asked = cands at *
  cases hc : f.content with
  | none => simp [Library.reclaims, hc] at h
  | some x =>
    simp only [Library.reclaims, hc, Option.any_some, Bool.and_eq_true, Bool.not_eq_true',
      Bool.or_eq_false_iff] at h
    obtain ⟨hs, hu, hd⟩ := h
    simp only [Library.leaves, Library.ofNoRow, hc, Option.any_some, hu, Bool.false_or,
      Bool.not_false, Bool.true_and, Bool.not_eq_true']
    cases asked with
    | true => simp
    | false =>
      have hd : (lib.tombstone cands stamp).doubted x = false := by simpa using hd
      suffices hg : (lib.tombstone cands stamp).gone x = true by simp [hg]
      obtain ⟨c, hc', hx⟩ := List.any_eq_true.1 hs
      obtain ⟨hcand, hany⟩ := List.mem_filter.1 hc'
      obtain ⟨a, ha, hf⟩ := List.any_eq_true.1 hany
      simp only [Bool.and_eq_true, beq_iff_eq] at hf hx
      let b : Asset :=
        { a with deleted := some (stamp a.id), updated := stamp a.id, pending := true }
      have hb : b ∈ (lib.tombstone cands stamp).assets := by
        refine List.mem_map.2 ⟨a, ha, ?_⟩
        have : cands.any (·.id == a.id) = true :=
          List.any_eq_true.2 ⟨c, hcand, by simp [hf.1]⟩
        simp [this, hf.2, b]
      have hbc : b.content = x := (same c hcand a ha hf.1).trans hx
      have hbu : (lib.tombstone cands stamp).assetInUse b = false := by
        cases h' : (lib.tombstone cands stamp).assetInUse b with
        | false => rfl
        | true =>
          rw [Library.used, Bool.eq_false_iff] at hu
          exact absurd (List.any_eq_true.2 ⟨b, hb, by simp [hbc, h']⟩) hu
      have hbd : (lib.tombstone cands stamp).assetInDoubt b = false := by
        cases h' : (lib.tombstone cands stamp).assetInDoubt b with
        | false => rfl
        | true =>
          simp only [Library.doubted, hu, Bool.not_false, Bool.true_and] at hd
          rw [Bool.eq_false_iff] at hd
          exact absurd (List.any_eq_true.2 ⟨b, hb, by simp [hbc, hbu, h']⟩) hd
      simp only [Library.gone, hu, hd, Bool.not_false, Bool.true_and]
      exact List.any_eq_true.2 ⟨b, hb, by simp [hbc, hbu, hbd]⟩

/-- **Cut short after any of its moves, the sweep is finished by the next one**:
the sweep of leftover files then leaves the pool that the whole sweep, and that
one after it, would have left. The one assumption, that an asset's content
never changes, holds whenever nobody wrote in between (`scan = d.lib`). -/
theorem crash_then_orphan_sweep (done : File → Bool) (scan : Library) (d : Disk)
    (now minAge : Int) (asked : Bool) (stamp : Nat → Int)
    (same : ∀ c ∈ scan.candidates now minAge asked, ∀ a ∈ d.lib.assets,
      a.id = c.id → a.content = c.content)
    (sound : (d.lib.tombstone (scan.candidates now minAge asked) stamp).sound = true) :
    (orphanSweep (sweepUpTo done scan d now minAge asked stamp).1 asked).1.pool =
      (orphanSweep (sweep scan d now minAge asked stamp).1 asked).1.pool := by
  have pool_of (e : Disk) (hs : e.lib.sound = true) :
      (orphanSweep e asked).1.pool = e.pool.filter (!e.lib.leaves asked ·) := by
    unfold orphanSweep
    simp only
    split
    · rename_i h
      symm
      refine List.filter_eq_self.2 fun f hf => ?_
      have h : e.pool.filter (e.lib.leaves asked) = [] := List.isEmpty_iff.1 h
      have := List.filter_eq_nil_iff.1 h f hf
      simpa using this
    · simp [hs]
  unfold sweep sweepUpTo
  simp only
  split
  · rfl
  split
  · rfl
  · rw [pool_of _ sound, pool_of _ sound]
    simp only [Disk.move, List.filter_filter]
    apply List.filter_congr
    intro f _
    cases h : (d.lib.tombstone (scan.candidates now minAge asked) stamp).reclaims asked
        (d.lib.tombstoned (scan.candidates now minAge asked)) f with
    | false => simp
    | true => simp [reclaims_leaves same h]

/-- **What the user deleted leaves the pool**: an old enough asset that no sync
has, of which every row that names it is deleted in order and that no other
asset shares its audio with, is gone after the sweep, with its file. The stamp
of a deletion is never before the asset was made, as the clock it comes from
only goes forward (`Hlc`). -/
theorem done_with_is_reclaimed (d : Disk) (now minAge : Int) (asked : Bool)
    (stamp : Nat → Int) {a : Asset} {f : File} (ha : a ∈ d.lib.assets)
    (hc : f.content = some a.content) (sound : d.lib.sound = true)
    (live : a.deleted = none) (unsent : d.lib.syncMayHave a = false)
    (old : a.young now minAge = false) (free : d.lib.namedBy Row.inUse a.id = false)
    (unparked : a.id ∉ d.lib.parked) (letGo : d.lib.namedBy Row.wasDeleted a.id = true)
    (sure : d.lib.namedBy Row.inDoubt a.id = false)
    (alone : ∀ b ∈ d.lib.assets, b.content = a.content → b = a)
    (forward : a.created ≤ stamp a.id) :
    f ∉ (sweep d.lib d now minAge asked stamp).1.pool := by
  have hcand : (⟨a.id, a.content, true⟩ : Candidate) ∈ d.lib.candidates now minAge asked := by
    refine List.mem_filter.2 ⟨List.mem_filterMap.2 ⟨a, ha, ?_⟩, by simp⟩
    simp [live, unsent, old, free, unparked, letGo, sure]
  have hne : (d.lib.candidates now minAge asked).isEmpty = false := by
    cases h : d.lib.candidates now minAge asked with
    | nil => rw [h] at hcand; cases hcand
    | cons _ _ => rfl
  have hfree : d.lib.stillFree a = true := by simp [Library.stillFree, live, unsent]
  unfold sweep sweepUpTo
  simp only [hne, sound, Bool.not_true, Bool.false_eq_true, if_false]
  intro hf
  have hf := (List.mem_filter.1 hf).2
  generalize hcands : d.lib.candidates now minAge asked = cands at *
  have hany : cands.any (·.id == a.id) = true := List.any_eq_true.2 ⟨_, hcand, by simp⟩
  -- Whatever has this content afterwards is this record, deleted in order.
  have honly : ∀ b ∈ (d.lib.tombstone cands stamp).assets, b.content = a.content →
      (d.lib.tombstone cands stamp).assetInUse b = false ∧
      (d.lib.tombstone cands stamp).assetInDoubt b = false := by
    intro b hb hbc
    obtain ⟨b', hb', he⟩ := List.mem_map.1 hb
    have : b' = a := by
      refine alone b' hb' ?_
      rw [← hbc, ← he]; split <;> rfl
    subst this
    simp only [hany, hfree, Bool.and_self, if_true] at he
    subst he
    constructor
    · simp only [Library.assetInUse, Option.isNone_some, Bool.false_or, Bool.or_eq_false_iff]
      exact ⟨by simpa [Library.tombstone] using unparked, free⟩
    · simp only [Library.assetInDoubt, Bool.or_eq_false_iff]
      refine ⟨?_, sure⟩
      simp only [before, decide_eq_false_iff_not]
      omega
  have hu : (d.lib.tombstone cands stamp).used a.content = false := by
    rw [Library.used, Bool.eq_false_iff]; intro h
    obtain ⟨b, hb, h⟩ := List.any_eq_true.1 h
    simp only [Bool.and_eq_true, beq_iff_eq] at h
    simp [(honly b hb h.1).1] at h
  have hd : (d.lib.tombstone cands stamp).doubted a.content = false := by
    simp only [Library.doubted, hu, Bool.not_false, Bool.true_and]
    rw [Bool.eq_false_iff]; intro h
    obtain ⟨b, hb, h⟩ := List.any_eq_true.1 h
    simp only [Bool.and_eq_true, beq_iff_eq] at h
    simp [(honly b hb h.1.1).2] at h
  have hswept : (d.lib.tombstoned cands).any (·.content == a.content) = true := by
    refine List.any_eq_true.2 ⟨_, List.mem_filter.2 ⟨hcand, ?_⟩, by simp⟩
    exact List.any_eq_true.2 ⟨a, ha, by simp [hfree]⟩
  simp [Library.reclaims, hc, hswept, hu, hd] at hf

/-! ## Cases with every assumption met, and why the assumptions are there

Days as times; the sweep of day 10 with a day's grace. -/

def day (n : Int) : Int := n * 86400000

/-- A song's asset 1 with audio 7, deleted on day 5, and the asset 2 of another
song with the same audio; asset 3 is in use, its audio is 8. -/
def twoSongs : Library where
  assets := [⟨1, 7, day 1, day 1, none, false, false, true⟩,
    ⟨2, 7, day 2, day 2, none, false, false, true⟩,
    ⟨3, 8, day 2, day 2, none, false, false, true⟩]
  rows := [⟨1, day 1, some (day 5)⟩, ⟨2, day 2, none⟩, ⟨3, day 2, none⟩]

def files : List File := [⟨1, some 7, false, false⟩, ⟨2, some 8, false, false⟩]

/-- The day of the deletion. -/
def at10 : Nat → Int := fun _ => day 10

-- Asset 1's record goes, and the audio stays for asset 2.
example : (sweep twoSongs ⟨twoSongs, files, []⟩ (day 10) (day 1) false at10) =
    (⟨twoSongs.tombstone [⟨1, 7, true⟩] at10, files, []⟩, some 1) := by decide
example : twoSongs.Wants false 7 := ⟨_, .tail _ (.head _), rfl, .inl (by decide)⟩
example : ∀ c ∈ twoSongs.candidates (day 10) (day 1) false, c.id ≠ 2 := by decide

-- [swept_was_unused] is of asset 1, and [sweep_spares_what_is_named] of 2.
example : let cands := twoSongs.candidates (day 10) (day 1) false
    (∃ b ∈ (twoSongs.tombstone cands at10).assets, b.id = 1 ∧ b.deleted ≠ none) ∧
      (∀ b ∈ twoSongs.assets, b.id = 1 → b = ⟨1, 7, day 1, day 1, none, false, false, true⟩) ∧
      twoSongs.namedBy Row.inUse 2 = true := by decide

/-- Then the second song is deleted too. -/
def bothDeleted : Library :=
  { twoSongs.tombstone [⟨1, 7, true⟩] at10 with
    rows := [⟨1, day 1, some (day 5)⟩, ⟨2, day 2, some (day 11)⟩, ⟨3, day 2, none⟩] }

-- Now the audio goes, to the trash.
example : (sweep bothDeleted ⟨bothDeleted, files, []⟩ (day 13) (day 1) false fun _ => day 13).1
    = ⟨bothDeleted.tombstone [⟨2, 7, true⟩] fun _ => day 13,
      [⟨2, some 8, false, false⟩], [⟨1, some 7, false, false⟩]⟩ := by decide

-- Cut short before it moved the file, the sweep of leftover files moves it.
example :
    let cut := (sweepUpTo (fun _ => false) bothDeleted ⟨bothDeleted, files, []⟩ (day 13) (day 1)
      false fun _ => day 13).1
    cut.pool = files ∧ (orphanSweep cut false).1.pool = [⟨2, some 8, false, false⟩] := by decide

-- [crash_then_orphan_sweep]'s assumptions hold there.
example : let cands := bothDeleted.candidates (day 13) (day 1) false
    (∀ c ∈ cands, ∀ a ∈ bothDeleted.assets, a.id = c.id → a.content = c.content) ∧
      (bothDeleted.tombstone cands fun _ => day 13).sound = true := by decide

/-- The one song there is, deleted: every assumption of [done_with_is_reclaimed]
holds of its asset 1. -/
def oneDeleted : Library where
  assets := [⟨1, 7, day 1, day 1, none, false, false, true⟩]
  rows := [⟨1, day 1, some (day 5)⟩]

example : (⟨1, some 7, false, false⟩ : File) ∉
    (sweep oneDeleted ⟨oneDeleted, files, []⟩ (day 10) (day 1) false at10).1.pool :=
  done_with_is_reclaimed ⟨oneDeleted, files, []⟩ (day 10) (day 1) false at10
    (a := ⟨1, 7, day 1, day 1, none, false, false, true⟩) (.head _) rfl (by decide) rfl
    (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
    (by decide)

/-- `sweep_unreferenced_in` as it was: it kept the audio of live assets alone. -/
def Library.reclaimsBefore (lib : Library) (swept : List Candidate) (f : File) : Bool :=
  f.content.any fun h =>
    swept.any (·.content == h) && !lib.assets.any fun a => a.content == h && a.deleted.isNone

/-- The smallest library in which that lost audio in use: asset 1 reads as
deleted, by a damaged bit, while a clip names it; asset 2, of the same song
imported again, was let go. -/
def twiceImported : Library where
  assets := [⟨1, 7, day 1, day 1, some (day 2), false, false, true⟩,
    ⟨2, 7, day 3, day 3, none, false, false, true⟩]
  rows := [⟨1, day 1, none⟩, ⟨2, day 3, some (day 4)⟩]

example :
    let lib := twiceImported.tombstone (twiceImported.candidates (day 10) (day 1) false) at10
    twiceImported.Wants false 7 ∧
      lib.reclaimsBefore [⟨2, 7, true⟩] ⟨1, some 7, false, false⟩ = true ∧
      lib.reclaims false [⟨2, 7, true⟩] ⟨1, some 7, false, false⟩ = false :=
  ⟨⟨_, .head _, rfl, .inl (by decide)⟩, by decide, by decide⟩

/-- Why the sweep has the library to itself: a take saved between its look and
its deletion, that names an asset let go before (an undone deletion, say),
keeps its audio, but its asset's record is deleted. -/
def undone : Library := { oneDeleted with rows := [⟨1, day 1, none⟩] }

example :
    let after := (sweep oneDeleted ⟨undone, files, []⟩ (day 10) (day 1) false at10).1
    after.pool = files ∧ after.lib.assets.all (·.deleted.isSome) = true := by decide

/-- A push that began meanwhile stops the deletion: the asset is not deleted,
and the audio stays. -/
def pushing : Library := { oneDeleted with transport := true }

example : (sweep oneDeleted ⟨pushing, files, []⟩ (day 10) (day 1) false at10) =
    (⟨pushing, files, []⟩, some 0) := by decide

end Vocara.Sweep
