import VocaraVerify.Version

/-!
# Replacing the library, and replacing the app

Two files of Vocara's are replaced for good, and a crash or a power cut can
come at any moment of it:

* the **library**, when a new version of Vocara changes its form:
  `SafeMigrator::migrate`, `recover_if_needed` and `discard_backup`
  (`vocara_store::db::safe_migrator`), as a launch calls them
  (`vocara_services::persistence`);
* the **app**, by its own update: the helper's script and what a later launch
  clears away (`vocara_services::self_update`).

Both are modelled as lists of steps on a folder. The model keeps two folders:
the one that running programs *see*, and the one the *disk* has. A step
changes the first at once and the second whenever it likes, so also never,
until the folder is flushed; whatever steps lie between two flushes can so
reach the disk in any selection. The app being killed leaves what was seen, a
power cut what the disk had, where a file that was not flushed can be torn.

Proved of the library, for launches cut short at any step, any number of
times:

* `always_a_library`: the next launch finds the old library or the new one in
  its place, whole, and never none, the leftover of an earlier upgrade or a
  part of one, whichever of the steps that were not flushed the disk had. It
  also holds if the disk loses the file of *one* rename altogether, or fails
  to flush the folder (`Faults`), but for the flush right before the swap,
  which is assumed to work;
* `failed_upgrade_changes_nothing`: while the upgrade fails, that is the old
  one;
* `uninterrupted_launch_upgrades`: a launch that is left alone ends with the
  new one, whatever the ones before left.

Proved of the app:

* `app_is_there_or_beside`: at any step the installed app is there, whole, the
  old or the new one, or its place is empty and the old one whole beside it;
* `exchange_never_leaves_none`: where the volume can exchange two folders, it
  is always there; elsewhere the place is empty only between the two renames
  (`empty_only_between_the_renames`);
* `installs_only_what_was_accepted`: what the check right before the swap
  refuses is not installed;
* `updates_never_go_back`: however many updates follow each other, no version
  comes back, nor an older one;
* `clearing_keeps_an_app`: the launch after takes nothing away that could be
  the only app the disk has.
-/

/-! ## The library -/

namespace Vocara.Replace.Library

/-- What is in a file of the library's. -/
inductive Body where
  /-- A library from before an earlier upgrade. -/
  | older
  /-- The library as this upgrade found it, or as it made it. -/
  | old | new
  /-- The upgraded copy, written but not flushed. -/
  | wip
  /-- A file cut off. -/
  | torn
  deriving Repr, DecidableEq

/-- The states of `migration.json`; [torn] is one that nobody can read. -/
inductive Mark where
  | copying | migrating | failed | swapping | done | torn
  deriving Repr, DecidableEq

/-- The folder: `vocara.db`, `vocara.migrating.db`, `vocara.pre-migrate.bak`
and `migration.json`. -/
structure Dir where
  live : Option Body := none
  copy : Option Body := none
  bak : Option Body := none
  marker : Option Mark := none
  deriving Repr, DecidableEq

/-- What the drive does wrong. -/
inductive Faults where
  | none
  /-- It loses the file of one rename: gone from its old name, and not there
  under the new one. -/
  | loses
  /-- It fails to flush the folder, and says so. -/
  | failsToFlush
  deriving Repr, DecidableEq

inductive Op where
  | rmCopy | rmBak | rmMarker
  /-- `fs::write` of the marker: empty first, then its text. -/
  | emptyMarker | mark (m : Mark)
  /-- `fsync_dir`, which tells nobody that it failed. [must]: assumed not to. -/
  | sync (must : Bool)
  /-- `try_fsync_dir`. -/
  | trySync
  /-- `VACUUM INTO`, and the copy upgraded. -/
  | beginCopy | endCopy
  | flushCopy
  | liveToBak | copyToLive | bakToLive
  /-- `discard_backup`. -/
  | discard
  deriving Repr, DecidableEq

/-- What the folder looks like after the step. -/
def Op.run (op : Op) (d : Dir) : Dir :=
  match op with
  | .rmCopy => { d with copy := none }
  | .rmBak => { d with bak := none }
  | .rmMarker => { d with marker := none }
  | .emptyMarker => { d with marker := some .torn }
  | .mark m => { d with marker := some m }
  | .sync _ | .trySync => d
  | .beginCopy => { d with copy := some .torn }
  | .endCopy => { d with copy := some .wip }
  | .flushCopy => { d with copy := if d.copy = some .wip then some .new else d.copy }
  | .liveToBak => { d with live := none, bak := d.live }
  | .copyToLive => { d with live := d.copy, copy := none }
  | .bakToLive => { d with live := d.bak, bak := none }
  | .discard => if d.marker = none ∨ d.marker = some .done then { d with bak := none } else d

/-- What a run comes to: the faults still to come, whether the last
`try_fsync_dir` worked, the folder as seen and as on the disk. -/
structure Outcome where
  faults : Faults
  sure : Bool
  seen : Dir
  disk : Dir
  deriving Repr, DecidableEq

/-- The disk after a rename that is seen to move [file]: as it was, or with
the rename, or, if it loses one, without the file. -/
def renamed (o : Outcome) (seen : Dir) (landed lost : Dir) : List Outcome :=
  [{ o with seen := seen }, { o with seen := seen, disk := landed }] ++
    if o.faults = .loses then [{ o with faults := .none, seen := seen, disk := lost }] else []

/-- All that a step can come to. -/
def Op.outcomes (op : Op) (o : Outcome) : List Outcome :=
  let seen := op.run o.seen
  let disk := o.disk
  match op with
  | .sync must =>
    { o with disk := seen } :: if o.faults = .failsToFlush ∧ !must then [o] else []
  | .trySync =>
    { o with disk := seen, sure := true } ::
      if o.faults = .failsToFlush then [{ o with sure := false }] else []
  | .flushCopy =>
    -- An older file of that name on the disk is not the one that was flushed.
    [{ o with seen := seen, disk := op.run disk }] ++
      if disk.copy = some .torn then [{ o with seen := seen, disk := { disk with copy := some .new } }]
      else []
  | .mark _ =>
    [{ o with seen := seen }, { o with seen := seen, disk := { disk with marker := some .torn } },
      { o with seen := seen, disk := op.run disk }]
  | .liveToBak => renamed o seen { disk with live := none, bak := o.seen.live }
      { disk with live := none }
  | .copyToLive => renamed o seen { disk with live := o.seen.copy, copy := none }
      { disk with copy := none }
  | .bakToLive => renamed o seen { disk with live := o.seen.bak, bak := none }
      { disk with bak := none }
  | .discard =>
    [{ o with seen := seen },
      { o with seen := seen, disk := if seen = o.seen then disk else { disk with bak := none } }]
  | _ => [{ o with seen := seen }, { o with seen := seen, disk := op.run disk }]

/-! ### The programs -/

/-- A step, and whether it is only made if the last `try_fsync_dir` worked. -/
structure Step where
  ifSure : Bool := false
  op : Op
  deriving Repr, DecidableEq

def always (l : List Op) : List Step := l.map fun op => { op := op }
def ifSure (l : List Op) : List Step := l.map fun op => { ifSure := true, op := op }

/-- `write_marker`. The marker that the swap goes by must reach the disk. -/
def writeMarker (m : Mark) : List Op := [.emptyMarker, .mark m, .sync (m = .swapping)]

/-- `recover_if_needed`, which looks at the folder once. -/
def recover (d : Dir) : List Step :=
  match d.marker with
  | none => []
  | some .swapping =>
    (if d.live.isSome then []
     else if d.copy.isSome then always [.flushCopy, .copyToLive]
     else if d.bak.isSome then always [.bakToLive]
     else []) ++
    always [.trySync] ++ ifSure [.rmMarker, .sync false]
  | some .copying | some .migrating | some .failed => always [.rmCopy, .rmMarker]
  | some .done | some .torn => always [.rmMarker]

/-- The first half of `migrate`: the live library is not touched. -/
def makeCopy : List Op :=
  [.rmCopy] ++ writeMarker .copying ++ [.beginCopy] ++ writeMarker .migrating

/-- The rest of `migrate`, once the copy is upgraded and found whole. -/
def swapIn : List Step :=
  always ([.endCopy, .flushCopy] ++ writeMarker .swapping ++ [.rmBak, .liveToBak, .copyToLive] ++
    [.trySync]) ++ ifSure (writeMarker .done)

/-- An upgrade that fails, which also ends the launch. -/
def giveUp : List Step := always ([.rmCopy] ++ writeMarker .failed)

/-- The folder as seen after [steps]. -/
def seenAfter (steps : List Step) (d : Dir) : Dir :=
  steps.foldl (fun d s => s.op.run d) d

/-- A launch of Vocara that finds the folder [d], in which the upgrade [works]
or fails. -/
def launch (works : Bool) (d : Dir) : List Step :=
  recover d ++
    if (seenAfter (recover d) d).live = some .old then
      always makeCopy ++ if works then swapIn ++ always [.discard] else giveUp
    else always [.discard]

/-! ### Every way it can go -/

/-- A run: where it is, and the steps of the launch still to come. -/
structure State where
  now : Outcome
  todo : List Step
  deriving Repr, DecidableEq

/-- What the disk's files are after a power cut. -/
def settled : Option Body → List (Option Body)
  | some .wip => [some .torn, some .new]
  | b => [b]

def afterCut (d : Dir) : List Dir :=
  (settled d.live).flatMap fun live => (settled d.copy).flatMap fun copy =>
    (settled d.bak).map fun bak => { d with live := live, copy := copy, bak := bak }

/-- One step of a run in which an upgrade can only work if [can]. -/
inductive Next (can : Bool) : State → State → Prop where
  | step {o o' : Outcome} {s : Step} {todo : List Step} (h : o' ∈ s.op.outcomes o)
      (go : s.ifSure = false ∨ o.sure = true) : Next can ⟨o, s :: todo⟩ ⟨o', todo⟩
  | skip {o : Outcome} {s : Step} {todo : List Step} (h : s.ifSure = true ∧ o.sure = false) :
      Next can ⟨o, s :: todo⟩ ⟨o, todo⟩
  /-- Vocara ends, is killed, or stops at an error, and is opened again. -/
  | again (o : Outcome) (todo : List Step) (works : Bool) (h : works = true → can = true) :
      Next can ⟨o, todo⟩ ⟨o, launch works o.seen⟩
  /-- The power is cut, and Vocara opened again. -/
  | cut {o : Outcome} {d : Dir} (todo : List Step) (works : Bool) (h : works = true → can = true)
      (hd : d ∈ afterCut o.disk) : Next can ⟨o, todo⟩ ⟨{ o with seen := d, disk := d }, launch works d⟩

inductive Reached (can : Bool) (start : State) : State → Prop where
  | start : Reached can start start
  | next {s t : State} : Reached can start s → Next can s t → Reached can start t

/-! ### The invariant -/

def Whole (b : Option Body) : Prop := b = some .old ∨ b = some .new

/-- A folder in the middle of the swap from which a library can be had. -/
def Mid (f : Faults) (d : Dir) : Prop :=
  d.marker = some .swapping ∧ (Whole d.live ∨ (d.live = none ∧
    ((d.copy = some .new ∧ (f = .loses → d.bak = some .old)) ∨
      (d.copy = none ∧ d.bak = some .old ∧ f = .none))))

/-- Nothing was moved since the disk was last known to have it all. -/
def Still (o : Outcome) : Prop := Whole o.seen.live ∧ o.disk.live = o.seen.live

/-- Where a launch can begin. -/
def Ready (o : Outcome) : Prop :=
  Still o ∨ (Mid o.faults o.seen ∧ Mid o.faults o.disk ∧
    (o.faults = .failsToFlush → o.seen.live ≠ some .old))

/-- [steps] can be cut short anywhere, and are [Ready] there. -/
def Safe : List Step → Outcome → Prop
  | [], o => Ready o
  | s :: rest, o => Ready o ∧
    if s.ifSure = true ∧ o.sure = false then Safe rest o
    else ∀ o' ∈ s.op.outcomes o, Safe rest o'

theorem Safe.ready {l : List Step} {o : Outcome} (h : Safe l o) : Ready o := by
  cases l with
  | nil => exact h
  | cons _ _ => exact h.1

/-- The steps that leave the library where it is. -/
def Op.quiet : Op → Bool
  | .liveToBak | .copyToLive | .bakToLive => false
  | _ => true

theorem quiet_still {op : Op} (hq : op.quiet = true) {o o' : Outcome} (h : Still o)
    (ho : o' ∈ op.outcomes o) : Still o' ∧ o'.faults = o.faults ∧ o'.seen = op.run o.seen ∧
      o'.seen.live = o.seen.live := by
  obtain ⟨f, sure, seen, disk⟩ := o
  obtain ⟨hw, hd⟩ := h
  simp only at hw hd
  revert o'
  cases op <;> simp only [Op.quiet, Bool.false_eq_true] at hq <;>
    simp only [Op.outcomes, Op.run, List.forall_mem_cons, List.forall_mem_append,
      List.not_mem_nil, false_implies, implies_true, and_true, Still] <;>
    (repeat' split) <;>
    simp_all

/-- Quiet steps, made or not, are safe before what is safe after them. -/
theorem safe_quiet {l rest : List Step} (hq : ∀ s ∈ l, s.op.quiet = true) {o : Outcome}
    (h : Still o)
    (after : ∀ o', Still o' → o'.faults = o.faults → o'.seen.live = o.seen.live → Safe rest o') :
    Safe (l ++ rest) o := by
  induction l generalizing o with
  | nil => exact after o h rfl rfl
  | cons s l ih =>
    have hq' := fun t ht => hq t (List.mem_cons_of_mem s ht)
    refine ⟨.inl h, ?_⟩
    split
    · exact ih hq' h after
    · intro o' ho'
      obtain ⟨h1, h2, _, h4⟩ := quiet_still (hq s (List.mem_cons_self ..)) h ho'
      exact ih hq' h1 fun p hp hf hl => after p hp (hf.trans h2) (hl.trans h4)

theorem safe_all_quiet {l : List Step} (hq : ∀ s ∈ l, s.op.quiet = true) {o : Outcome}
    (h : Still o) : Safe l o := by
  have := safe_quiet (rest := []) hq h fun o' ho' _ _ => .inl ho'
  simpa using this

/-- The two renames and what follows them, from the folder that the marker
before them put on the disk. -/
theorem safe_moves {o : Outcome} (hd : o.disk = o.seen) (hl : o.seen.live = some .old)
    (hc : o.seen.copy = some .new) (hm : o.seen.marker = some .swapping) :
    Safe (always [.rmBak, .liveToBak, .copyToLive, .trySync] ++ ifSure (writeMarker .done) ++
      always [.discard]) o := by
  obtain ⟨f, sure, ⟨sl, sc, sb, sm⟩, disk⟩ := o
  simp only at hd hl hc hm
  subst hd hl hc hm
  cases f <;>
    simp [Safe, always, ifSure, writeMarker, Op.outcomes, Op.run, renamed, Ready, Still, Mid, Whole]

/-- An upgrade that works, from a library that is where it was. -/
theorem safe_upgrade {o : Outcome} (h : Still o) (hl : o.seen.live = some .old) :
    Safe (always makeCopy ++ (swapIn ++ always [.discard])) o := by
  refine safe_quiet (by decide) h fun o₁ h₁ _ hl₁ => ?_
  have hl₁ := hl₁.trans hl
  -- The copy upgraded and flushed, and the marker written.
  refine ⟨.inl h₁, ?_⟩
  simp only [Bool.false_eq_true, false_and, if_false]
  intro o₂ ho₂
  obtain ⟨h₂, _, s₂, _⟩ := quiet_still (op := .endCopy) rfl h₁ ho₂
  refine ⟨.inl h₂, ?_⟩
  simp only [Bool.false_eq_true, false_and, if_false]
  intro o₃ ho₃
  obtain ⟨h₃, _, s₃, _⟩ := quiet_still (op := .flushCopy) rfl h₂ ho₃
  refine ⟨.inl h₃, ?_⟩
  simp only [Bool.false_eq_true, false_and, if_false]
  intro o₄ ho₄
  obtain ⟨h₄, _, s₄, _⟩ := quiet_still (op := .emptyMarker) rfl h₃ ho₄
  refine ⟨.inl h₄, ?_⟩
  simp only [Bool.false_eq_true, false_and, if_false]
  intro o₅ ho₅
  obtain ⟨h₅, _, s₅, _⟩ := quiet_still (op := .mark .swapping) rfl h₄ ho₅
  refine ⟨.inl h₅, ?_⟩
  simp only [Bool.false_eq_true, false_and, if_false]
  intro o₆ ho₆
  have hd : o₆.disk = o₆.seen := by
    simp [Op.outcomes, Op.run] at ho₆; simp [ho₆]
  have hs : o₆.seen = o₅.seen := by
    simp [Op.outcomes, Op.run] at ho₆; simp [ho₆]
  refine safe_moves hd ?_ ?_ ?_ <;> rw [hs, s₅, s₄, s₃, s₂] <;> simp [Op.run, hl₁]

/-- What a launch does once there is a library in its place. -/
theorem safe_rest (works : Bool) {o : Outcome} (h : Still o) :
    Safe (if o.seen.live = some .old then
        always makeCopy ++ if works then swapIn ++ always [.discard] else giveUp
      else always [.discard]) o := by
  split
  · cases works
    · exact safe_quiet (by decide) h fun o' ho' _ _ => safe_all_quiet (by decide) ho'
    · exact safe_upgrade h ‹_›
  · exact safe_all_quiet (by decide) h

/-- The end of `recover_if_needed`, with a library in its place again. -/
theorem safe_recovered (works : Bool) {o : Outcome} (hw : Whole o.seen.live)
    (hs : Mid o.faults o.seen) (hd : Mid o.faults o.disk)
    (hf : o.faults = .failsToFlush → o.seen.live ≠ some .old) :
    Safe (always [.trySync] ++ ifSure [.rmMarker, .sync false] ++
      if o.seen.live = some .old then
        always makeCopy ++ if works then swapIn ++ always [.discard] else giveUp
      else always [.discard]) o := by
  refine ⟨.inr ⟨hs, hd, hf⟩, ?_⟩
  simp only [Bool.false_eq_true, false_and, if_false]
  simp only [Op.outcomes, Op.run, List.forall_mem_cons]
  constructor
  · -- The disk has it all.
    refine safe_quiet (by decide) ⟨hw, rfl⟩ fun o' h' _ hl => ?_
    simp only at hl
    rw [← hl]
    exact safe_rest works h'
  · split
    · rename_i hff
      simp only [List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true, and_true]
      have hr : Ready { o with sure := false } := .inr ⟨hs, hd, hf⟩
      refine ⟨hr, ?_⟩
      simp only [and_self, if_true]
      refine ⟨hr, ?_⟩
      simp only [and_self, if_true, if_neg (hf hff)]
      refine ⟨hr, ?_⟩
      have hm : o.seen.marker = some .swapping := hs.1
      simp only [Bool.false_eq_true, false_and, if_false, Op.outcomes, Op.run, hm,
        Option.some.injEq, reduceCtorEq, or_self, if_true, List.forall_mem_cons, List.not_mem_nil,
        false_implies, implies_true, and_true, and_self]
      exact hr
    · simp

/-- **Every launch is safe** to cut short, wherever the last one ended. -/
theorem safe_launch (works : Bool) {o : Outcome} (h : Ready o) :
    Safe (launch works o.seen) o := by
  by_cases hstill : Still o
  · -- The library is where it was: the recovery only tidies up.
    have hsome : o.seen.live.isSome = true := by
      rcases hstill.1 with h | h <;> simp [h]
    have hq : ∀ s ∈ recover o.seen, s.op.quiet = true := by
      unfold recover; split <;> (try simp only [hsome, if_true]) <;> decide
    have hl : (seenAfter (recover o.seen) o.seen).live = o.seen.live := by
      unfold recover
      cases o.seen.marker with
      | none => rfl
      | some m => cases m <;> simp [hsome, seenAfter, always, ifSure, Op.run]
    unfold launch
    rw [hl]
    refine safe_quiet hq hstill fun o' h' _ hl' => ?_
    rw [← hl']
    exact safe_rest works h'
  · obtain ⟨hs, hd, hf⟩ := h.resolve_left hstill
    have hm := hs.1
    rcases hs.2 with hw | ⟨hn, ⟨hc, hb⟩ | ⟨hc, hb, hnone⟩⟩
    · have hsome : o.seen.live.isSome = true := by rcases hw with h | h <;> simp [h]
      have := safe_recovered works hw hs hd hf
      simpa [launch, recover, hm, hsome, seenAfter, always, ifSure, Op.run] using this
    · -- The copy takes its place.
      have hplan : launch works o.seen = always [.flushCopy, .copyToLive] ++
          (always [.trySync] ++ ifSure [.rmMarker, .sync false] ++ always [.discard]) := by
        simp [launch, recover, hm, hn, hc, seenAfter, always, ifSure, Op.run]
      rw [hplan]
      obtain ⟨f, sure, ⟨sl, sc, sb, sm⟩, ⟨dl, dc, db, dm⟩⟩ := o
      obtain ⟨hdm, hd⟩ := hd
      simp only at hn hc hb hm hdm hd hs hf
      subst hn hc hm hdm
      refine ⟨h, ?_⟩
      simp only [Bool.false_eq_true, false_and, if_false]
      intro o₁ ho₁
      have h₁ : ∃ dc', o₁ = ⟨f, sure, ⟨none, some .new, sb, some .swapping⟩,
          ⟨dl, dc', db, some .swapping⟩⟩ ∧ (dc = some .new → dc' = some .new) ∧
          (dc = none → dc' = none) := by
        simp [Op.outcomes, Op.run] at ho₁
        rcases ho₁ with ho₁ | ⟨_, ho₁⟩
        · exact ⟨_, ho₁, by simp_all, by simp_all⟩
        · exact ⟨_, ho₁, by simp_all, by simp_all⟩
      obtain ⟨dc', rfl, hnew, hnone⟩ := h₁
      have hd' : Mid f ⟨dl, dc', db, some .swapping⟩ := by
        refine ⟨rfl, hd.imp id fun ⟨h1, h2⟩ => ⟨h1, h2.imp ?_ ?_⟩⟩
        · exact fun ⟨h1, h2⟩ => ⟨hnew h1, h2⟩
        · exact fun ⟨h1, h2⟩ => ⟨hnone h1, h2⟩
      refine ⟨.inr ⟨hs, hd', hf⟩, ?_⟩
      simp only [Bool.false_eq_true, false_and, if_false]
      intro o₂ ho₂
      have h₂ : o₂.seen = ⟨some .new, none, sb, some .swapping⟩ ∧ Mid o₂.faults o₂.disk := by
        simp only [Op.outcomes, Op.run, renamed, List.mem_append, List.mem_cons,
          List.not_mem_nil, or_false] at ho₂
        rcases ho₂ with (rfl | rfl) | ho₂
        · exact ⟨rfl, hd'⟩
        · exact ⟨rfl, rfl, .inl (.inr rfl)⟩
        · split at ho₂
          · rename_i hl
            simp only [List.mem_cons, List.not_mem_nil, or_false] at ho₂
            subst ho₂
            subst hl
            refine ⟨rfl, rfl, ?_⟩
            rcases hd'.2 with h | ⟨h, ⟨_, hb⟩ | ⟨_, _, h'⟩⟩
            · exact .inl h
            · exact .inr ⟨h, .inr ⟨rfl, hb rfl, rfl⟩⟩
            · cases h'
          · cases ho₂
      have := safe_recovered works (o := o₂) (by rw [h₂.1]; exact .inr rfl)
        (by rw [h₂.1]; exact ⟨rfl, .inl (.inr rfl)⟩) h₂.2 (by rw [h₂.1]; simp)
      simpa [h₂.1] using this
    · -- What was moved aside goes back.
      have hplan : launch works o.seen = always [.bakToLive] ++
          (always [.trySync] ++ ifSure [.rmMarker, .sync false] ++ (always makeCopy ++
            if works then swapIn ++ always [.discard] else giveUp)) := by
        simp [launch, recover, hm, hn, hc, hb, seenAfter, always, ifSure, Op.run]
      rw [hplan]
      refine ⟨h, ?_⟩
      simp only [Bool.false_eq_true, false_and, if_false]
      intro o₁ ho₁
      have h₁ : o₁.faults = .none ∧ o₁.seen = { o.seen with live := some .old, bak := none } ∧
          Mid .none o₁.disk := by
        simp only [Op.outcomes, Op.run, renamed, hnone, reduceCtorEq, if_false, List.append_nil,
          List.mem_cons, List.not_mem_nil, or_false] at ho₁
        rcases ho₁ with rfl | rfl
        · exact ⟨rfl, by simp [hb], hnone ▸ hd⟩
        · exact ⟨rfl, by simp [hb], hd.1, .inl (.inl hb)⟩
      obtain ⟨hf₁, hs₁, hd₁⟩ := h₁
      have := safe_recovered works (o := o₁) (by rw [hs₁]; exact .inl rfl)
        (by rw [hs₁]; exact ⟨hm, .inl (.inl rfl)⟩) (by rw [hf₁]; exact hd₁) (by simp [hf₁])
      simpa [hs₁] using this

/-! ### What a singer relies on -/

/-- Whatever else is in the folder, a library in its place can be started from. -/
theorem ready_of_whole (f : Faults) (sure : Bool) {d : Dir} (h : Whole d.live) :
    Ready ⟨f, sure, d, d⟩ := .inl ⟨h, rfl⟩

/-- A power cut leaves what a launch can begin with. -/
theorem ready_after_cut {o : Outcome} (h : Ready o) {d : Dir} (hd : d ∈ afterCut o.disk) :
    Ready { o with seen := d, disk := d } := by
  have key : Whole o.disk.live ∨ Mid o.faults o.disk := by
    rcases h with ⟨h1, h2⟩ | ⟨_, h, _⟩
    · exact .inl (h2 ▸ h1)
    · exact .inr h
  simp only [afterCut, List.mem_flatMap, List.mem_map] at hd
  obtain ⟨live, hl, copy, hc, bak, hb, rfl⟩ := hd
  have same {b b' : Option Body} (hb : b' ∈ settled b) (h : b ≠ some .wip) : b' = b := by
    unfold settled at hb
    split at hb
    · exact absurd rfl h
    · simpa using hb
  rcases key with hw | ⟨hm, hw | ⟨hn, hmid⟩⟩
  · refine .inl ⟨?_, rfl⟩
    have := same hl (by rcases hw with h | h <;> simp [h])
    exact this ▸ hw
  · refine .inl ⟨?_, rfl⟩
    have := same hl (by rcases hw with h | h <;> simp [h])
    exact this ▸ hw
  · have hl := same hl (by simp [hn])
    subst hl
    have hmid : Mid o.faults { o.disk with live := o.disk.live, copy := copy, bak := bak } := by
      refine ⟨hm, .inr ⟨hn, ?_⟩⟩
      rcases hmid with ⟨h1, h2⟩ | ⟨h1, h2, h3⟩
      · refine .inl ⟨(same hc (by simp [h1])).trans h1, fun hf => ?_⟩
        exact (same hb (by simp [h2 hf])).trans (h2 hf)
      · exact .inr ⟨(same hc (by simp [h1])).trans h1, (same hb (by simp [h2])).trans h2, h3⟩
    exact .inr ⟨hmid, hmid, fun _ => by simp [hn]⟩

/-- Every way it can go is one of [Safe]'s. -/
theorem reached_safe {can : Bool} {start s : State} (h0 : Safe start.todo start.now)
    (h : Reached can start s) :
    Safe s.todo s.now := by
  induction h with
  | start => exact h0
  | next _ hn ih =>
    cases hn with
    | step h go =>
      have := ih.2
      rw [if_neg (by rcases go with g | g <;> simp [g])] at this
      exact this _ h
    | skip h =>
      have := ih.2
      rwa [if_pos h] at this
    | again o todo works _ => exact safe_launch works ih.ready
    | cut todo works _ hd => exact safe_launch works (ready_after_cut ih.ready hd)

/-- From where a launch can begin, `recover_if_needed` puts a whole library in
its place. -/
theorem recovered_whole {o : Outcome} (h : Ready o) :
    Whole (seenAfter (recover o.seen) o.seen).live := by
  obtain ⟨f, sure, ⟨live, copy, bak, marker⟩, disk⟩ := o
  rcases h with ⟨hw, _⟩ | ⟨⟨hm, hw⟩, _, _⟩
  · simp only at hw
    have hsome : live.isSome = true := by rcases hw with h | h <;> simp [h]
    unfold recover
    cases marker with
    | none => exact hw
    | some m =>
      cases m <;> simpa [hsome, seenAfter, always, ifSure, Op.run] using hw
  · simp only at hm hw
    subst hm
    rcases hw with (rfl | rfl) | ⟨rfl, ⟨rfl, _⟩ | ⟨rfl, rfl, _⟩⟩ <;>
      simp [recover, seenAfter, always, ifSure, Op.run, Whole]

/-- **There is always a library to start from**: begin with one in its place,
with whatever an earlier upgrade left beside it, cut the launches short at any
step, any number of times, by a crash, an error or a power cut, let the disk
have any of the steps that were not flushed, and let it lose the file of one
rename or fail to flush the folder: the next launch, after a crash or after a
power cut, has the old or the new library in its place, whole, once it has
recovered. -/
theorem always_a_library (faults : Faults) (sure works : Bool) (d : Dir)
    (h : d.live = some .old) {s : State}
    (hs : Reached true ⟨⟨faults, sure, d, d⟩, launch works d⟩ s) :
    Whole (seenAfter (recover s.now.seen) s.now.seen).live ∧
      ∀ d' ∈ afterCut s.now.disk, Whole (seenAfter (recover d') d').live := by
  have hr := (reached_safe (safe_launch works (o := ⟨faults, sure, d, d⟩)
    (ready_of_whole faults sure (.inl h))) hs).ready
  exact ⟨recovered_whole hr, fun d' hd' => recovered_whole (ready_after_cut hr hd')⟩

/-- What a launch does while the upgrade fails: nothing to the library. -/
theorem failing_is_quiet {d : Dir} (h : d.live = some .old) :
    ∀ s ∈ launch false d, s.op.quiet = true := by
  have hsome : d.live.isSome = true := by simp [h]
  have hq : ∀ s ∈ recover d, s.op.quiet = true := by
    unfold recover; split <;> (try simp only [hsome, if_true]) <;> decide
  intro s hs
  rcases List.mem_append.1 hs with hs | hs
  · exact hq s hs
  · split at hs
    · exact (by decide : ∀ s ∈ always makeCopy ++ giveUp, s.op.quiet = true) s hs
    · exact (by decide : ∀ s ∈ always [.discard], s.op.quiet = true) s hs

/-- **An upgrade that fails changes nothing**: whatever comes in between, the
library in its place is the old one, as seen and on the disk, at any step. -/
theorem failed_upgrade_changes_nothing (faults : Faults) (sure : Bool) (d : Dir)
    (h : d.live = some .old) {s : State}
    (hs : Reached false ⟨⟨faults, sure, d, d⟩, launch false d⟩ s) :
    s.now.seen.live = some .old ∧ s.now.disk.live = some .old := by
  suffices key : (s.now.seen.live = some .old ∧ s.now.disk.live = some .old) ∧
      ∀ t ∈ s.todo, t.op.quiet = true from key.1
  induction hs with
  | start => exact ⟨⟨h, h⟩, failing_is_quiet h⟩
  | next _ hn ih =>
    obtain ⟨⟨h1, h2⟩, hq⟩ := ih
    cases hn with
    | step ho _ =>
      obtain ⟨⟨_, h4⟩, _, _, h3⟩ := quiet_still (hq _ (List.mem_cons_self ..))
        ⟨.inl h1, h2.trans h1.symm⟩ ho
      exact ⟨⟨h3.trans h1, h4.trans (h3.trans h1)⟩, fun t ht => hq t (List.mem_cons_of_mem _ ht)⟩
    | skip _ => exact ⟨⟨h1, h2⟩, fun t ht => hq t (List.mem_cons_of_mem _ ht)⟩
    | again o todo works hw =>
      cases works with
      | true => cases hw rfl
      | false => exact ⟨⟨h1, h2⟩, failing_is_quiet h1⟩
    | cut todo works hw hd =>
      simp only [afterCut, List.mem_flatMap, List.mem_map] at hd
      obtain ⟨live, hl, copy, _, bak, _, rfl⟩ := hd
      simp only at h2
      simp only [settled, h2, List.mem_singleton] at hl
      subst hl
      cases works with
      | true => cases hw rfl
      | false => exact ⟨⟨rfl, rfl⟩, failing_is_quiet rfl⟩

/-- **A launch that is left alone has the new library** at its end, on a drive
that flushes, wherever the ones before it were cut short, and the old one's
copy is gone. -/
theorem uninterrupted_launch_upgrades {o : Outcome} (h : Ready o) :
    let d := seenAfter (launch true o.seen) o.seen
    d.live = some .new ∧ d.bak = none := by
  obtain ⟨f, sure, ⟨live, copy, bak, marker⟩, disk⟩ := o
  have hw := recovered_whole h
  generalize hr : seenAfter (recover ⟨live, copy, bak, marker⟩) ⟨live, copy, bak, marker⟩ = r at hw
  have hmark : r.marker = none := by
    subst hr
    cases marker with
    | none => rfl
    | some m =>
      cases m <;> simp only [recover, seenAfter, always, ifSure] <;> (repeat' split) <;>
        simp [Op.run]
  have hrun (l : List Step) : seenAfter (recover ⟨live, copy, bak, marker⟩ ++ l)
      ⟨live, copy, bak, marker⟩ = seenAfter l r := by
    rw [← hr]; simp [seenAfter, List.foldl_append]
  simp only [launch, hr, hrun]
  obtain ⟨rl, rc, rb, rm⟩ := r
  simp only at hw hmark
  subst hmark
  rcases hw with rfl | rfl <;>
    simp [seenAfter, always, ifSure, makeCopy, swapIn, writeMarker, Op.run]

/-! ### Cases with every assumption met, and why the assumptions are there -/

/-- The library alone, before its upgrade. -/
def fresh : Dir := { live := some .old }

example : seenAfter (launch true fresh) fresh = { live := some .new, marker := some .done } := by
  decide

/-- Between the two renames there is nothing in the library's place, and the
next launch puts the upgraded copy there. -/
def between : Dir := { copy := some .new, bak := some .old, marker := some .swapping }

example : seenAfter (recover between) between = { live := some .new, bak := some .old } := by
  decide

/-- The disk lost the second rename's file: what was moved aside goes back. -/
def lostCopy : Dir := { bak := some .old, marker := some .swapping }

example : seenAfter (recover lostCopy) lostCopy = { live := some .old } := by decide

/-- How it was: "done" was written also after a flush that failed. If a power
cut then keeps the first rename and not the second, the next launch finds no
library, and makes an empty one. -/
def doneTooEarly : Dir := { copy := some .new, bak := some .old, marker := some .done }

example : seenAfter (recover doneTooEarly) doneTooEarly =
    { copy := some .new, bak := some .old } := by decide

/-- Of a disk that loses the files of *both* renames nothing is left. -/
example : ¬ Whole (seenAfter (recover { marker := some .swapping })
    { marker := some .swapping }).live := by
  simp [recover, seenAfter, always, ifSure, Op.run, Whole]

end Vocara.Replace.Library

/-! ## The app -/

namespace Vocara.Replace.App

/-- What is under a name in the folder that the app is installed in: the
version that ran the update, the one the update brought, or a part of one. -/
inductive Body where
  | old | new | half
  deriving Repr, DecidableEq

/-- The installed app's name, the two beside it (`SwapPlaces`), the note of
them, and the folder that the update is staged in. -/
structure Dir where
  target : Option Body := none
  new : Option Body := none
  previous : Option Body := none
  note : Bool := false
  staging : Bool := false
  deriving Repr, DecidableEq

inductive Op where
  | writeNote | beginCopy | endCopy
  /-- The two change names in one step (`atomic_exchange`). -/
  | exchange
  | newToPrevious | targetToPrevious | newToTarget | previousToTarget
  /-- `rm -rf`, on its way and at its end. -/
  | tearNew | rmNew | tearPrevious | rmPrevious
  | rmNote | rmStaging
  /-- A flush of the folder that worked. -/
  | flush
  deriving Repr, DecidableEq

def torn (b : Option Body) : Option Body := b.map fun _ => .half

def Op.run (op : Op) (d : Dir) : Dir :=
  match op with
  | .writeNote => { d with note := true }
  | .beginCopy => { d with new := some .half }
  | .endCopy => { d with new := some .new }
  | .exchange => { d with target := d.new, new := d.target }
  | .newToPrevious => { d with new := none, previous := d.new }
  | .targetToPrevious => { d with target := none, previous := d.target }
  | .newToTarget => { d with new := none, target := d.new }
  | .previousToTarget => { d with previous := none, target := d.previous }
  | .tearNew => { d with new := torn d.new }
  | .rmNew => { d with new := none }
  | .tearPrevious => { d with previous := torn d.previous }
  | .rmPrevious => { d with previous := none }
  | .rmNote => { d with note := false }
  | .rmStaging => { d with staging := false }
  | .flush => d

/-- The step as it reaches a disk that need not have the ones before it: what
it moves is what was seen to move. -/
def Op.reach (op : Op) (seen disk : Dir) : Dir :=
  match op with
  | .exchange => { disk with target := seen.new, new := seen.target }
  | .newToPrevious => { disk with new := none, previous := seen.new }
  | .targetToPrevious => { disk with target := none, previous := seen.target }
  | .newToTarget => { disk with new := none, target := seen.new }
  | .previousToTarget => { disk with previous := none, target := seen.previous }
  | .flush => seen
  | op => op.run disk

/-- What the disk can have after the step. The copy is flushed whole
(`fsync_tree`) before anything is renamed. -/
def Op.disks (op : Op) (seen disk : Dir) : List Dir :=
  match op with
  | .flush | .endCopy => [op.reach seen disk]
  | _ => [disk, op.reach seen disk]

/-- [P] holds at every step, of the folder as seen, which a crash leaves, and
as on the disk, which a power cut does. -/
def Holds (P : Dir → Prop) : List Op → Dir → Dir → Prop
  | [], seen, disk => P seen ∧ P disk
  | op :: rest, seen, disk =>
    (P seen ∧ P disk) ∧ ∀ disk' ∈ op.disks seen disk, Holds P rest (op.run seen) disk'

instance decHolds (P : Dir → Prop) [DecidablePred P] :
    ∀ l seen disk, Decidable (Holds P l seen disk)
  | [], seen, disk => inferInstanceAs (Decidable (P seen ∧ P disk))
  | op :: rest, seen, disk =>
    have := fun d => decHolds P rest (op.run seen) d
    inferInstanceAs (Decidable ((P seen ∧ P disk) ∧ ∀ d ∈ op.disks seen disk, Holds P rest _ d))

/-- The folder as seen after [ops]. -/
def seenAfter (ops : List Op) (d : Dir) : Dir := ops.foldl (fun d op => op.run d) d

/-! ### The programs -/

/-- The status that `exchange_if_asked` ends with when the volume can't
exchange two folders. -/
def renameInstead : Nat := 3

/-- What `exchange_with` does of its own accord: whether the two were
exchanged, and the status. [accepted] is `verify_new_version` of the copy
beside the app, looked at right before. -/
def exchangeWith (accepted canExchange : Bool) : Bool × Nat :=
  if !accepted then (false, 1) else if canExchange then (true, 0) else (false, renameInstead)

/-- How an update goes: what fails, and what is answered. -/
structure Course where
  /-- The copy beside the app is made, and `verify_update` accepts it. -/
  copied : Bool := true
  verified : Bool := true
  /-- The user did not cancel, and Vocara quits in time. -/
  clearToSwap : Bool := true
  quits : Bool := true
  /-- Whether the installed app's binary exchanged the two, and its status,
  which can be any: it could be killed after the exchange. -/
  exchanged : Bool := true
  status : Nat := 0
  /-- Whether the helper's renames work. -/
  putsAside : Bool := true
  putsIn : Bool := true
  putsBack : Bool := true
  deriving Repr, DecidableEq

def removeNew : List Op := [.tearNew, .rmNew]

/-- `swap_script`. -/
def script (c : Course) : List Op :=
  if !c.quits then removeNew ++ [.rmStaging]
  else if c.exchanged then
    [.exchange] ++ (if c.putsAside then [.newToPrevious] else []) ++ [.rmStaging]
  else if c.status ≠ renameInstead then removeNew ++ [.rmStaging]
  else if !c.putsAside then removeNew ++ [.rmStaging]
  else if c.putsIn then [.targetToPrevious, .newToTarget, .rmStaging]
  else if c.putsBack then [.targetToPrevious, .previousToTarget] ++ removeNew ++ [.rmStaging]
  else [.targetToPrevious, .rmStaging]

/-- `start_swap`, and the helper that it starts. Its caller removes the staged
app when it fails. -/
def update (c : Course) : List Op :=
  [.writeNote, .beginCopy] ++
    if !c.copied then removeNew ++ [.rmNote, .rmStaging]
    else [.endCopy] ++
      if c.verified && c.clearToSwap then script c else removeNew ++ [.rmNote, .rmStaging]

/-- `clear_finished_swaps`, which every launch calls; [flushes]: the drive
flushes the folder. -/
def clearing (flushes : Bool) (d : Dir) : List Op :=
  if d.staging || !d.note || d.target.isNone || !flushes then []
  else [.flush, .tearNew, .rmNew, .tearPrevious, .rmPrevious, .rmNote]

/-- The folder before an update. -/
def installed : Dir := { target := some .old, staging := true }

/-! ### What a singer relies on -/

/-- There is a whole app in its place. -/
def HasApp (d : Dir) : Prop := d.target = some .old ∨ d.target = some .new

/-- There is, or there is none and the old one is whole beside its place. -/
def AppOrBeside (d : Dir) : Prop := HasApp d ∨ (d.target = none ∧ d.previous = some .old)

instance : DecidablePred HasApp := fun _ => inferInstanceAs (Decidable (_ ∨ _))
instance : DecidablePred AppOrBeside := fun _ => inferInstanceAs (Decidable (_ ∨ _))

/-- The updates that differ in what they do. -/
def withoutRenames : List (List Op) :=
  let started := [.writeNote, .beginCopy, .endCopy]
  [[.writeNote, .beginCopy] ++ removeNew ++ [.rmNote, .rmStaging],
    started ++ removeNew ++ [.rmNote, .rmStaging],
    started ++ removeNew ++ [.rmStaging],
    started ++ [.exchange, .newToPrevious, .rmStaging],
    started ++ [.exchange, .rmStaging]]

def withRenames : List (List Op) :=
  let started := [.writeNote, .beginCopy, .endCopy]
  [started ++ [.targetToPrevious, .newToTarget, .rmStaging],
    started ++ [.targetToPrevious, .previousToTarget] ++ removeNew ++ [.rmStaging],
    started ++ [.targetToPrevious, .rmStaging]]

theorem update_cases (c : Course) : update c ∈ withoutRenames ∨
    (c.exchanged = false ∧ c.status = renameInstead ∧ update c ∈ withRenames) := by
  obtain ⟨copied, verified, clear, quits, exchanged, status, aside, putsIn, back⟩ := c
  unfold update script
  dsimp only
  by_cases h : status = renameInstead
  · subst h
    revert copied verified clear quits exchanged aside putsIn back
    decide
  · simp only [h, ne_eq, not_false_eq_true, if_true, false_and, and_false, or_false]
    revert copied verified clear quits exchanged aside
    decide

/-- **No step of an update can cost the app**: whatever fails, and wherever a
crash or a power cut ends it, there is a whole app in its place, or the place
is empty and the old one whole beside it. -/
theorem app_is_there_or_beside (c : Course) :
    Holds AppOrBeside (update c) installed installed := by
  rcases update_cases c with h | ⟨_, _, h⟩
  · exact (by decide : ∀ l ∈ withoutRenames, Holds AppOrBeside l installed installed) _ h
  · exact (by decide : ∀ l ∈ withRenames, Holds AppOrBeside l installed installed) _ h

/-- **On a volume that can exchange two folders there is an app in its place
at every step** (APFS can; only there is no update that renames twice). -/
theorem exchange_never_leaves_none (c : Course) (h : c.status ≠ renameInstead) :
    Holds HasApp (update c) installed installed := by
  rcases update_cases c with h' | ⟨_, h', _⟩
  · exact (by decide : ∀ l ∈ withoutRenames, Holds HasApp l installed installed) _ h'
  · exact absurd h' h

/-- Where it can't, the place is only ever empty right after the first of the
two renames, unless the old one could not be put back either. -/
theorem empty_only_between_the_renames (c : Course) (back : c.putsBack = true) (n : Nat)
    (h : (seenAfter ((update c).take n) installed).target = none) :
    c.status = renameInstead ∧ ((update c).take n).getLast? = some .targetToPrevious := by
  obtain ⟨copied, verified, clear, quits, exchanged, status, aside, putsIn, putsBack⟩ := c
  simp only at back
  subst back
  have hn : ∃ m, m < 11 ∧ ∀ l : List Op, l.length ≤ 10 → l.take n = l.take m := by
    by_cases h : n < 11
    · exact ⟨n, h, fun _ _ => rfl⟩
    · refine ⟨10, by omega, fun l hl => ?_⟩
      rw [List.take_of_length_le (by omega), List.take_of_length_le hl]
  obtain ⟨m, hm, hn⟩ := hn
  have hlen : (update ⟨copied, verified, clear, quits, exchanged, status, aside, putsIn, true⟩).length
      ≤ 10 := by
    rcases update_cases ⟨copied, verified, clear, quits, exchanged, status, aside, putsIn, true⟩
      with h | ⟨_, _, h⟩
    · exact (by decide : ∀ l ∈ withoutRenames, l.length ≤ 10) _ h
    · exact (by decide : ∀ l ∈ withRenames, l.length ≤ 10) _ h
  rw [hn _ hlen] at h ⊢
  by_cases hs : status = renameInstead
  · subst hs
    refine ⟨rfl, ?_⟩
    clear hn hlen
    revert m copied verified clear quits exchanged aside putsIn
    decide
  · rcases update_cases ⟨copied, verified, clear, quits, exchanged, status, aside, putsIn, true⟩
      with h' | ⟨_, h', _⟩
    · exact absurd h ((by decide : ∀ l ∈ withoutRenames, ∀ m < 11,
        (seenAfter (l.take m) installed).target ≠ none) _ h' m hm)
    · exact absurd h' hs

/-- **What was not accepted is not installed**: if the copy beside the app is
not signed as this app is, or no newer version, when the installed app's
binary looks at it right before the swap, the old one stays at every step. -/
theorem installs_only_what_was_accepted (c : Course) (canExchange : Bool)
    (h : (c.exchanged, c.status) = exchangeWith false canExchange) :
    Holds (fun d => d.target = some .old) (update c) installed installed := by
  obtain ⟨copied, verified, clear, quits, exchanged, status, aside, putsIn, back⟩ := c
  simp only [exchangeWith, Bool.not_false, if_true, Prod.mk.injEq] at h
  obtain ⟨rfl, rfl⟩ := h
  revert copied verified clear quits aside putsIn back
  decide

/-- **Clearing away what an update left keeps an app**: from wherever it was
cut short, and if the clearing is cut short itself. -/
theorem clearing_keeps_an_app (flushes : Bool) {seen disk : Dir} (hs : AppOrBeside seen)
    (hd : AppOrBeside disk) : Holds AppOrBeside (clearing flushes seen) seen disk := by
  unfold clearing
  split
  · exact ⟨hs, hd⟩
  · rename_i h
    simp only [Bool.or_eq_true, not_or, Option.isNone_iff_eq_none] at h
    have ha : HasApp seen := hs.resolve_right fun hn => h.1.2 hn.1
    obtain ⟨target, new, previous, note, staging⟩ := seen
    have hp {n p a b} : AppOrBeside ⟨target, n, p, a, b⟩ := .inl ha
    simp only [Holds, Op.disks, Op.reach, Op.run, List.forall_mem_cons, List.not_mem_nil,
      false_implies, implies_true, and_true]
    refine ⟨⟨hs, hd⟩, ?_⟩
    simp only [hp, and_self]

/-- **An update that nothing disturbs** is in place after it, on either kind of
volume, and the launch after it clears the rest away. -/
theorem undisturbed_update_installs (accepted canExchange : Bool) (h : accepted = true) :
    let c : Course := { exchanged := (exchangeWith accepted canExchange).1
                        status := (exchangeWith accepted canExchange).2 }
    let d := seenAfter (update c) installed
    seenAfter (clearing true d) d = { target := some .new } := by
  subst h; revert canExchange; decide

/-- **An update that fails leaves the old one**, and its files go: with
neither the exchange nor the second rename made, but the way back. -/
theorem failed_update_leaves_the_old_one (c : Course) (hx : c.exchanged = false)
    (hin : c.putsIn = false) (back : c.putsBack = true) :
    let d := seenAfter (update c) installed
    seenAfter (clearing true d) d = { target := some .old } := by
  obtain ⟨copied, verified, clear, quits, exchanged, status, aside, putsIn, putsBack⟩ := c
  simp only at hx hin back
  subst hx hin back
  by_cases h : status = renameInstead
  · subst h
    revert copied verified clear quits aside
    decide
  · unfold update script
    simp only [h, ne_eq, not_false_eq_true, if_true]
    cases copied <;> cases verified <;> cases clear <;> cases quits <;> rfl

/-! ### Cases with every assumption met, and the one that is left -/

/-- A volume that can't exchange two folders, and a power cut or a crash right
after the first of the two renames: there is no app to open, the old one is
whole under the name beside, and nothing brings it back by itself. -/
example :
    let c : Course := { exchanged := false, status := renameInstead }
    let d := seenAfter ((update c).take 4) installed
    d = { new := some .new, previous := some .old, note := true, staging := true } ∧
      AppOrBeside d ∧ ¬ HasApp d ∧ clearing true { d with staging := false } = [] := by decide

/-- The binary was killed after the exchange: it counts. -/
example :
    let d := seenAfter (update { status := 137 }) installed
    seenAfter (clearing true d) d = { target := some .new } := by decide

/-- A power cut that finds the previous version gone and the exchange not on
the disk would leave none: so the clearing flushes first. -/
example :
    let seen := seenAfter (update {}) installed
    ¬ Holds AppOrBeside [.tearNew, .rmNew, .tearPrevious, .rmPrevious] seen
      { new := some .new, previous := some .old, note := true } := by decide

/-! ### Never an older version -/

/-- `normalize_version`. -/
def normalize (s : List Char) : List Char := stripV (trimChars s)

/-- `ensure_upgrade`: the version that the update's own app bundle declares,
if it may take the place of [running]. -/
def ensureUpgrade (running candidate : List Char) : Option (List Char) :=
  if (parseVersion candidate).isNone then none
  else if isNewerStr (normalize candidate) running then some (normalize candidate) else none

theorem dropWhile_all {p : Char → Bool} :
    ∀ {l : List Char}, (∀ c ∈ l, p c = true) → ∀ m, (l ++ m).dropWhile p = m.dropWhile p
  | [], _, _ => rfl
  | x :: xs, h, m => by
    rw [List.cons_append, List.dropWhile_cons_of_pos (h x (List.mem_cons_self ..))]
    exact dropWhile_all (fun c hc => h c (List.mem_cons_of_mem x hc)) m

theorem dropWhile_none {p : Char → Bool} {l : List Char} (hne : l ≠ [])
    (h : ∀ c ∈ l, p c = false) (m : List Char) : (l ++ m).dropWhile p = l ++ m := by
  cases l with
  | nil => exact absurd rfl hne
  | cons x xs =>
    rw [List.cons_append, List.dropWhile_cons_of_neg (by simp [h x (List.mem_cons_self ..)])]

theorem takeWhile_all {p : Char → Bool} :
    ∀ {l : List Char}, (∀ c ∈ l, p c = true) → ∀ m, (l ++ m).takeWhile p = l ++ m.takeWhile p
  | [], _, _ => rfl
  | x :: xs, h, m => by
    rw [List.cons_append, List.takeWhile_cons_of_pos (h x (List.mem_cons_self ..)),
      takeWhile_all (fun c hc => h c (List.mem_cons_of_mem x hc)) m, List.cons_append]

theorem mem_takeWhile_imp {p : Char → Bool} {c : Char} :
    ∀ {l : List Char}, c ∈ l.takeWhile p → p c = true
  | [], h => nomatch h
  | x :: xs, h => by
    rw [List.takeWhile_cons] at h
    split at h
    · rcases List.mem_cons.1 h with rfl | h
      · assumption
      · exact mem_takeWhile_imp h
    · cases h

/-- What `trim` cuts off is space, on both sides. -/
theorem trim_decomp (s : List Char) : ∃ a b : List Char, s = a ++ (trimChars s ++ b) ∧
    (∀ c ∈ a, isSpace c = true) ∧ ∀ c ∈ b, isSpace c = true := by
  refine ⟨s.takeWhile isSpace, (((s.dropWhile isSpace).reverse).takeWhile isSpace).reverse,
    ?_, fun c hc => mem_takeWhile_imp hc, fun c hc => mem_takeWhile_imp (List.mem_reverse.1 hc)⟩
  rw [trimChars, ← List.reverse_append, List.takeWhile_append_dropWhile, List.reverse_reverse,
    List.takeWhile_append_dropWhile]

theorem trim_core {a w b : List Char} (hw : w ≠ []) (hs : ∀ c ∈ w, isSpace c = false)
    (ha : ∀ c ∈ a, isSpace c = true) (hb : ∀ c ∈ b, isSpace c = true) :
    trimChars (a ++ (w ++ b)) = w := by
  rw [trimChars, dropWhile_all ha, dropWhile_none hw hs, List.reverse_append,
    dropWhile_all (fun c hc => hb c (List.mem_reverse.1 hc))]
  have := dropWhile_none (l := w.reverse) (by simpa using hw)
    (fun c hc => hs c (List.mem_reverse.1 hc)) []
  rw [List.append_nil] at this
  rw [this, List.reverse_reverse]

/-- What a version that reads as one is made of. -/
theorem parsed_chars {b : List Char} {l : List Nat} (h : (splitOn '.' b).mapM parsePart = some l) :
    ∀ c ∈ b, c = '.' ∨ c.isDigit = true := by
  intro c hc
  by_cases hd : c = '.'
  · exact .inl hd
  · obtain ⟨p, hp, hcp⟩ := mem_splitOn '.' c hd b hc
    refine .inr ?_
    cases hpp : parsePart p with
    | none => rw [mapM_none_of_mem hp hpp] at h; cases h
    | some n =>
      unfold parsePart at hpp
      split at hpp
      · rename_i hall
        exact List.all_eq_true.1 hall.2 c hcp
      · cases hpp

theorem stripV_decomp (t : List Char) :
    ∃ v, t = v ++ stripV t ∧ (v = [] ∨ v = ['v'] ∨ v = ['V']) := by
  unfold stripV
  split
  · exact ⟨['v'], rfl, .inr (.inl rfl)⟩
  · exact ⟨['V'], rfl, .inr (.inr rfl)⟩
  · exact ⟨[], rfl, .inl rfl⟩

/-- A version that reads as one reads the same as the running one. -/
theorem parse_as_running {s : List Char} {l : List Nat} (h : parseVersion s = some l) :
    '-' ∉ s.takeWhile (· ≠ '+') ∧
      parseVersion ((s.takeWhile (· ≠ '+')).takeWhile (· ≠ '-')) = some l := by
  unfold parseVersion at h
  dsimp only at h
  split at h
  · cases h
  rename_i hne
  obtain ⟨a, z, hs, ha, hz⟩ := trim_decomp s
  obtain ⟨v, ht, hv⟩ := stripV_decomp (trimChars s)
  generalize hb : cutBuild (stripV (trimChars s)) = b at h hne
  have hu : stripV (trimChars s) = b ++ (stripV (trimChars s)).dropWhile (· ≠ '+') := by
    rw [← hb, cutBuild, List.takeWhile_append_dropWhile]
  generalize hr : (stripV (trimChars s)).dropWhile (· ≠ '+') = rest at hu
  have hchars := parsed_chars h
  have hnum {c : Char} (hc : c = '.' ∨ c.isDigit = true) :
      isSpace c = false ∧ c ≠ '+' ∧ c ≠ '-' ∧ c ≠ 'v' ∧ c ≠ 'V' := by
    refine ⟨?_, ?_, ?_, ?_, ?_⟩
    · cases hsp : isSpace c with
      | false => rfl
      | true =>
        simp only [isSpace, Bool.decide_or, Bool.or_eq_true, decide_eq_true_eq] at hsp
        rcases hsp with ((rfl | rfl) | rfl) | rfl <;> revert hc <;> decide
    all_goals rintro rfl; revert hc; decide
  -- The version's own letters, and what is around them.
  have hw : v ++ b ≠ [] := by simp [hne]
  have hvc : ∀ c ∈ v, isSpace c = false ∧ c ≠ '+' ∧ c ≠ '-' := by
    rcases hv with rfl | rfl | rfl <;> decide
  have hwc : ∀ c ∈ v ++ b, isSpace c = false ∧ c ≠ '+' ∧ c ≠ '-' := by
    intro c hc
    rcases List.mem_append.1 hc with hc | hc
    · exact hvc c hc
    · exact ⟨(hnum (hchars c hc)).1, (hnum (hchars c hc)).2.1, (hnum (hchars c hc)).2.2.1⟩
  have hsp {c : Char} (hc : isSpace c = true) : c ≠ '+' ∧ c ≠ '-' := by
    constructor <;> rintro rfl <;> revert hc <;> decide
  obtain ⟨e, he, hcore⟩ : ∃ e : List Char, (∀ c ∈ e, isSpace c = true) ∧
      s.takeWhile (· ≠ '+') = a ++ ((v ++ b) ++ e) := by
    refine ⟨(rest ++ z).takeWhile (· ≠ '+'), ?_, ?_⟩
    · intro c hc
      cases rest with
      | nil => exact hz c ((List.takeWhile_sublist _).subset hc)
      | cons x xs =>
        have hx : x = '+' := by
          have := List.head?_dropWhile_not (· ≠ '+') (stripV (trimChars s))
          rw [hr] at this
          simpa using this
        subst hx
        simp at hc
    · have : s = a ++ ((v ++ b) ++ (rest ++ z)) := by
        conv => lhs; rw [hs, ht, hu]
        simp [List.append_assoc]
      conv => lhs; rw [this]
      rw [takeWhile_all (by simpa using fun c hc => (hsp (ha c hc)).1),
        takeWhile_all (by simpa using fun c hc => (hwc c hc).2.1)]
  have hdash : '-' ∉ a ++ ((v ++ b) ++ e) := by
    intro hc
    rcases List.mem_append.1 hc with hc | hc
    · exact (hsp (ha _ hc)).2 rfl
    rcases List.mem_append.1 hc with hc | hc
    · exact (hwc _ hc).2.2 rfl
    · exact (hsp (he _ hc)).2 rfl
  rw [hcore]
  refine ⟨hdash, ?_⟩
  have hsame : (a ++ ((v ++ b) ++ e)).takeWhile (· ≠ '-') = a ++ ((v ++ b) ++ e) := by
    have := takeWhile_all (p := (· ≠ '-')) (l := a ++ ((v ++ b) ++ e))
      (fun c hc => by simpa using fun (h : c = '-') => hdash (h ▸ hc)) []
    simpa using this
  have hstrip : stripV (v ++ b) = b := by
    rcases hv with rfl | rfl | rfl
    · cases b with
      | nil => exact absurd rfl hne
      | cons x xs =>
        have := hnum (hchars x (List.mem_cons_self ..))
        unfold stripV
        split
        · rename_i heq; simp at heq; exact absurd heq.1 this.2.2.2.1
        · rename_i heq; simp at heq; exact absurd heq.1 this.2.2.2.2
        · rfl
    · rfl
    · rfl
  have hcut : cutBuild b = b := by
    have := takeWhile_all (p := (· ≠ '+')) (l := b)
      (fun c hc => by simpa using (hnum (hchars c hc)).2.1) []
    simpa [cutBuild] using this
  unfold parseVersion
  dsimp only
  rw [hsame, trim_core hw (fun c hc => (hwc c hc).1) ha he, hstrip, hcut, if_neg hne, h]

/-- `isNewer`'s order, with a running version that may be a prerelease. -/
theorem isNewer_trans' (a b c : List Nat) (pre : Bool)
    (hab : isNewer (some a) (some (b, false)) = true)
    (hbc : isNewer (some b) (some (c, pre)) = true) :
    isNewer (some a) (some (c, pre)) = true := by
  cases pre with
  | false => exact isNewer_trans a b c hab hbc
  | true =>
    simp only [isNewer] at hab hbc ⊢
    cases h : cmpPadded b c with
    | gt =>
      have h' : isNewer (some a) (some (c, false)) = true :=
        isNewer_trans a b c hab (by simp [isNewer, h])
      simp only [isNewer] at h'
      cases h2 : cmpPadded a c <;> simp_all
    | lt => simp [h] at hbc
    | eq =>
      rw [cmpPadded_eq_lexCmp, lexCmp_eq_iff] at h
      rw [cmpPadded_eq_lexCmp] at hab ⊢
      rw [h] at hab
      cases h2 : lexCmp (strip a) (strip c) <;> simp_all

theorem isNewerStr_trans {a b c : List Char} (hab : isNewerStr a b = true)
    (hbc : isNewerStr b c = true) : isNewerStr a c = true := by
  cases hb : parseVersion b with
  | none =>
    unfold isNewerStr at hbc
    simp [hb, isNewer] at hbc
  | some lb =>
    obtain ⟨hd, hp⟩ := parse_as_running hb
    have hd' : (b.takeWhile (· ≠ '+')).contains '-' = false := by simpa using hd
    unfold isNewerStr at hab hbc ⊢
    dsimp only at hab hbc ⊢
    rw [hp, hd'] at hab
    rw [hb] at hbc
    cases ha : parseVersion a with
    | none => rw [ha] at hab; simp [isNewer] at hab
    | some la =>
      rw [ha] at hab
      cases hc : parseVersion ((c.takeWhile (· ≠ '+')).takeWhile (· ≠ '-')) with
      | none => rw [hc] at hbc; simp [isNewer] at hbc
      | some lc =>
        rw [hc] at hbc
        exact isNewer_trans' la lb lc _ hab hbc

theorem isNewerStr_irrefl (a : List Char) : isNewerStr a a = false := by
  cases ha : parseVersion a with
  | none => unfold isNewerStr; simp [ha, isNewer]
  | some la =>
    obtain ⟨hd, hp⟩ := parse_as_running ha
    have hd' : (a.takeWhile (· ≠ '+')).contains '-' = false := by simpa using hd
    unfold isNewerStr
    dsimp only
    rw [hp, hd', ha]
    exact isNewer_irrefl la

/-- One update after the other, each accepted by the version before it: the
last one's version first. -/
inductive Updated (first : List Char) : List Char → Prop where
  | one {v candidate : List Char} : ensureUpgrade first candidate = some v → Updated first v
  | next {v w candidate : List Char} : Updated first v → ensureUpgrade v candidate = some w →
      Updated first w

/-- **No update takes a singer back**: however many follow each other, what is
installed is newer than each version there was before, so none of them ever
comes back, nor an older one. -/
theorem updates_never_go_back {first last : List Char} (h : Updated first last) :
    isNewerStr last first = true ∧ last ≠ first ∧ isNewerStr first last = false := by
  have key : isNewerStr last first = true := by
    have accepted {running candidate v : List Char}
        (h : ensureUpgrade running candidate = some v) : isNewerStr v running = true := by
      unfold ensureUpgrade at h
      split at h
      · cases h
      · split at h
        · cases h; assumption
        · cases h
    induction h with
    | one h => exact accepted h
    | next _ h ih => exact isNewerStr_trans (accepted h) ih
  refine ⟨key, ?_, ?_⟩
  · rintro rfl
    rw [isNewerStr_irrefl] at key
    cases key
  · cases hb : isNewerStr first last with
    | false => rfl
    | true =>
      have := isNewerStr_trans key hb
      rw [isNewerStr_irrefl] at this
      cases this

example : ensureUpgrade "0.3.0".toList " v0.4.0".toList = some "0.4.0".toList ∧
    ensureUpgrade "0.4.0".toList "0.3.9".toList = none ∧
    ensureUpgrade "0.4.0".toList "0.4".toList = none ∧
    ensureUpgrade "0.4.0".toList "0.5.0-rc.1".toList = none ∧
    ensureUpgrade "0.5.0-rc.1".toList "0.5.0".toList = some "0.5.0".toList := by
  unfold ensureUpgrade isNewerStr isNewer
  simp only [cmpPadded_eq_lexCmp]
  decide

end Vocara.Replace.App
