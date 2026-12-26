/-!
# A take, from REC until it is in the song

`RecordingController` (`vocara_app`, the song screen's recording) as a state
machine: every press and every answer that can come, in any state.

REC opens the microphone on a worker, which on its way asks the screen for the
take's setup: the lane it goes into, one made for it if none is selected. Stop
ends the take and then waits, one after the other, for its place to be noted,
for no edit to be under way, for its audio to be read and for the song to be
saved. Meanwhile there can be another REC, a Stop, a Back, a quit, a lost
microphone, a Bluetooth headset's seconds of silence, a disk that fails.

[State] mirrors the controller's own fields, with the microphone's start as its
worker makes it ([Job]) and, added here, what became of each take's audio. A
take is known by the number of the start that made it.
-/

namespace Vocara.Recording

/-- A lane of the song: one that was there, or the one that start [op] made. -/
inductive Lane where
  | had (n : Nat)
  | made (op : Nat)
  deriving Repr, DecidableEq

/-! ## The microphone's start, on its worker -/

/-- How a start came back: with a take that is recording, cancelled, or
failed. -/
inductive Outcome where
  | armed | cancelled | failed
  deriving Repr, DecidableEq

/-- Where the worker is: at the permission prompt; waiting for the take's
setup; its file made, waiting for the microphone's first sound; done, its
answer on the way to the screen. -/
inductive Phase where
  | asking | setup | opening | ended (o : Outcome)
  deriving Repr, DecidableEq

structure Job where
  op : Nat
  phase : Phase := .asking
  /-- `invalidate_pending_start` since. -/
  cancelled : Bool := false
  deriving Repr, DecidableEq

/-! ## The controller -/

inductive StartStage where
  | arming | resyncing | discarding
  deriving Repr, DecidableEq

/-- `StartFlight`. -/
structure Start where
  op : Nat
  stage : StartStage := .arming
  awaitingMic : Bool := true
  /-- Waits for the lane that REC makes when none is selected. -/
  creating : Bool := false
  /-- Reached its take's setup. -/
  setUp : Bool := false
  /-- The empty lane made for it, until its take records. -/
  created : Option Lane := none
  /-- `take_gen`, once its take recorded. -/
  gen : Option Nat := none
  deriving Repr, DecidableEq

inductive Attempt where
  | first | retry | last
  deriving Repr, DecidableEq

inductive StopStage where
  | placing | awaitingGate | reading | saving (a : Attempt) | resyncing
  deriving Repr, DecidableEq

/-- `StopFlight`. -/
structure Stop where
  op : Nat
  /-- The take whose audio it lands. -/
  take : Nat
  stage : StopStage := .placing
  target : Option Lane := none
  /-- The lane that it was staged into; [none]: into a new one. -/
  staged : Option Lane := none
  saveRan : Bool := false
  deriving Repr, DecidableEq

/-- `Waiter`: a Back, or a quit, that waits for the take to end. -/
inductive Waiter where
  | leave (stop start : Option Nat)
  | quitCancel (stop start : Option Nat) (thenStart : Option (Option Nat))
  | quitStop (stop : Nat)
  deriving Repr, DecidableEq

structure State where
  nextOp : Nat := 1
  starts : List Start := []
  latest : Option Nat := none
  stop : Option Stop := none
  generation : Nat := 0
  /-- `recording_target_id`. -/
  target : Option Lane := none
  /-- `start_position_held`. -/
  held : Bool := false
  cancelling : Bool := false
  stopping : Bool := false
  leaving : Bool := false
  disposed : Bool := false
  waiters : List Waiter := []
  /-- The microphone: its start under way, and the take that it records. -/
  job : Option Job := none
  records : Option Nat := none
  /-- An edit holds the screen's one busy gate. -/
  editing : Bool := false
  /-- What became of the takes that recorded: in the song, with the lane;
  their file left, named and noted, for the next start of Vocara; their file
  deleted, as it holds no recording. -/
  song : List (Nat × Option Lane) := []
  left : List Nat := []
  dropped : List Nat := []
  /-- For the theorems: the lane that was selected at each take's setup, or
  made for it; every take that recorded; the empty lanes taken back, by whom;
  how often the page left. -/
  aims : List (Nat × Lane) := []
  recorded : List Nat := []
  discarded : List (Nat × Lane) := []
  leaves : Nat := 0
  deriving Repr, DecidableEq

def State.micStarting (s : State) : Bool :=
  match s.job with
  | some j => !j.cancelled && j.phase ≠ .ended .armed && j.phase ≠ .ended .failed &&
      j.phase ≠ .ended .cancelled
  | none => false

/-- `is_starting_take`. -/
def State.starting (s : State) : Bool :=
  s.micStarting || s.starts.any (·.awaitingMic) || s.cancelling ||
    s.starts.any (·.stage = .discarding)

def State.start? (s : State) (op : Nat) : Option Start := s.starts.find? (·.op = op)

/-- `start_flight_mut`. -/
def State.onStart (s : State) (op : Nat) (f : Start → Start) : State :=
  { s with starts := s.starts.map fun x => if x.op = op then f x else x }

def State.stopRuns (s : State) : Option Nat → Bool
  | none => false
  | some op => match s.stop with | some x => x.op = op | none => false

def State.startRuns (s : State) : Option Nat → Bool
  | none => false
  | some op => (s.start? op).isSome

/-- What a waiter is after a look, [none] once it goes on. -/
def Waiter.look (s : State) : Waiter → Option Waiter
  | .quitStop stop => if s.stopRuns (some stop) then some (.quitStop stop) else none
  | .quitCancel stop start thenStart =>
    if s.stopRuns stop then some (.quitCancel stop start thenStart)
    else
      let wait := thenStart.getD (start.filter fun op =>
        ((s.start? op).map (·.setUp)).getD false)
      if s.startRuns wait then some (.quitCancel stop start (some wait)) else none
  | .leave stop start =>
    if s.stopRuns stop || s.startRuns start then some (.leave stop start) else none

def Waiter.isLeave : Waiter → Bool
  | .leave .. => true
  | _ => false

/-- `settle_waiters`. -/
def State.settle (s : State) : State :=
  let gone := s.waiters.filter fun w => (w.look s).isNone && w.isLeave
  { s with
    waiters := s.waiters.filterMap (Waiter.look s)
    leaving := s.leaving && gone.isEmpty
    leaves := s.leaves + gone.length }

/-- `start_finished`. -/
def State.startFinished (s : State) (op : Nat) : State :=
  { s with starts := s.starts.filter (·.op ≠ op) }.settle

/-- `finally_arm`. -/
def State.finallyArm (s : State) (op : Nat) : State :=
  match s.start? op with
  | none => s
  | some x => match x.created with
    | some lane =>
      { s.onStart op fun x => { x with created := none, stage := .discarding } with
        discarded := (op, lane) :: s.discarded }
    | none => s.startFinished op

/-- `stop_finished`. -/
def State.stopFinished (s : State) : State :=
  { s with stop := none, stopping := false }.settle

/-- `end_finalize`. -/
def State.endFinalize (s : State) (x : Stop) : State :=
  if !x.saveRan && !s.disposed then { s with stop := some { x with stage := .resyncing } }
  else s.stopFinished

/-- `try_finalize`. -/
def State.tryFinalize (s : State) (x : Stop) : State :=
  { s with stop := some { x with stage := if s.editing then .awaitingGate else .reading } }

/-- `stop_take`, and the stop that now lands a take. -/
def State.stopTake (s : State) : State × Option Nat :=
  match s.records with
  | some take =>
    ({ s with
        records := none
        stopping := true
        nextOp := s.nextOp + 1
        stop := some { op := s.nextOp, take } }, some s.nextOp)
  | none =>
    if s.micStarting then
      ({ s with job := s.job.map ({ · with cancelled := true }), cancelling := true }, none)
    else (s, none)

/-- `finish_setup`, which the worker goes on from. -/
def State.finishSetup (s : State) (op : Nat) (lane : Lane) : State :=
  { s with
    generation := s.generation + 1
    target := some lane
    held := true
    job := s.job.map ({ · with phase := .opening })
    aims := (op, lane) :: s.aims }

/-- `record_target_id`, for what is selected. -/
def State.recordTarget (s : State) (selected : Option Lane) : Option Lane :=
  if s.records.isSome || s.held then s.target
  else if s.starts.any (·.creating) then none
  else selected

/-- What the finalize read of the take's file (`TakeRead`), or that it
threw. -/
inductive Read where
  | clean | partly | unreadable | held | threw
  deriving Repr, DecidableEq

inductive Event where
  /-- The buttons, and a quit's two questions (`QuitKind`). -/
  | record | stop | back | quitCancel | quitStop
  /-- The device watch, when the microphone is gone, a write failed or the
  take is as long as takes can be. -/
  | lost
  /-- The page is gone. -/
  | dispose
  /-- An edit of the song begins, or ends. -/
  | edit (on : Bool)
  /-- The worker: the prompt's answer, and whether the microphone came. -/
  | granted (yes : Bool) | sounds (yes : Bool)
  /-- The worker's question, with the lane selected then, and its answer. -/
  | setUp (selected : Option Lane) | started
  | created (ok : Bool) | discarded (op : Nat) | resynced (op : Nat) (ok : Bool)
  /-- The stopped take's: its place noted; the wait for the edit over; its
  audio read; the song saved, or not, and whether the song on the screen has
  the take. [there]: whether the lane it goes into still is. -/
  | placed | retry | read (r : Read) (there : Bool) | saved (ok kept there : Bool)
  deriving Repr, DecidableEq

/-- `save_again`, staged anew if the song does not have the take. -/
def Stop.again (x : Stop) (kept there : Bool) (a : Attempt) : Stop :=
  { x with
    staged := if kept then x.staged else if there then x.target else none
    stage := .saving a }

/-- The end of `saved`: `save_verdict`, then `end_finalize`. -/
def State.verdict (s : State) (x : Stop) (landed : Bool) : State :=
  { s with
    song := if landed then (x.take, x.staged) :: s.song else s.song
    left := if landed then s.left else x.take :: s.left }.endFinalize { x with saveRan := true }

def step (s : State) : Event → State
  | .record =>
    -- `start_recording`, `arm_take`. A page that is gone has no buttons.
    if s.disposed || s.records.isSome || s.starting || s.stopping || s.leaving || s.editing then s
    else { s with
      nextOp := s.nextOp + 1
      starts := s.starts ++ [{ op := s.nextOp }]
      latest := some s.nextOp
      job := some { op := s.nextOp } }
  | .stop => if s.disposed then s else s.stopTake.1
  | .lost => if s.disposed || s.records.isNone then s else s.stopTake.1
  | .back =>
    if s.disposed || s.leaving then s
    else
      let (s', stop) := s.stopTake
      { s' with leaving := true, waiters := s'.waiters ++ [Waiter.leave stop s.latest] : State }.settle
  | .quitCancel =>
    let (s', stop) := s.stopTake
    { s' with waiters := s'.waiters ++ [Waiter.quitCancel stop s.latest none] : State }.settle
  | .quitStop =>
    match s.records, s.stopTake with
    | some _, (s', some stop) => { s' with waiters := s'.waiters ++ [Waiter.quitStop stop] : State }.settle
    | _, _ => s.settle
  | .dispose =>
    { s with
      disposed := true
      records := none
      left := s.records.toList ++ s.left
      job := s.job.map ({ · with cancelled := true }) }
  | .edit on =>
    match s.stop with
    | some { stage := .reading, .. } | some { stage := .saving _, .. } => s
    | _ => { s with editing := on }
  | .granted yes =>
    match s.job with
    | some { op, phase := .asking, cancelled } =>
      let phase := if !yes then .ended .failed else if cancelled then .ended .cancelled else .setup
      { s with job := some { op, phase, cancelled } }
    | _ => s
  | .setUp selected =>
    -- `take_setup`.
    match s.job with
    | some { op, phase := .setup, .. } =>
      if s.starts.any (·.creating) then s
      else
        let s := s.onStart op ({ · with setUp := true })
        match s.recordTarget selected with
        | some lane => s.finishSetup op lane
        | none => s.onStart op ({ · with creating := true })
    | _ => s
  | .created ok =>
    -- `empty_take_created`.
    match s.starts.find? (·.creating) with
    | none => s
    | some x =>
      let s := s.onStart x.op ({ · with creating := false })
      if ok then
        (s.onStart x.op ({ · with created := some (.made x.op) })).finishSetup x.op (.made x.op)
      else { s with job := s.job.map ({ · with phase := .ended .failed }) }
  | .sounds yes =>
    match s.job with
    | some { op, phase := .opening, cancelled } =>
      if cancelled then { s with job := some { op, phase := .ended .cancelled, cancelled } }
      else if yes then
        { s with
          job := some { op, phase := .ended .armed, cancelled }
          records := some op
          recorded := op :: s.recorded }
      else { s with job := some { op, phase := .ended .failed, cancelled } }
    | _ => s
  | .started =>
    -- `start_done`.
    match s.job with
    | some { op, phase := .ended o, .. } =>
      let s := { s.onStart op ({ · with awaitingMic := false }) with
        job := none, cancelling := false, held := false }
      if o = .armed then
        s.onStart op ({ · with created := none, gen := some s.generation, stage := .resyncing })
      else s.finallyArm op
    | _ => s
  | .discarded op =>
    if (s.start? op).any (·.stage = .discarding) then s.startFinished op else s
  | .resynced op ok =>
    if (s.start? op).any (·.stage = .resyncing) then
      -- `armed_resynced`, `arm_failed`: a take that the players can't be
      -- brought in step for is ended, and its file left.
      if !ok && s.records.isSome && (s.start? op).bind (·.gen) = some s.generation then
        { s with records := none, left := s.records.toList ++ s.left }.finallyArm op
      else s.finallyArm op
    else if s.stop.any fun x => x.op = op && x.stage = .resyncing then s.stopFinished
    else s
  | .placed =>
    -- `job_done`.
    match s.stop with
    | some x => if x.stage = .placing then
        { s with target := none }.tryFinalize { x with target := s.target }
      else s
    | none => s
  | .retry =>
    match s.stop with
    | some x => if x.stage = .awaitingGate then s.tryFinalize x else s
    | none => s
  | .read r there =>
    -- `finalize_ran`, `stage`.
    match s.stop with
    | some x => if x.stage = .reading then
        match r with
        | .clean | .partly =>
          { s with stop := some { x with
              staged := if there then x.target else none, stage := .saving .first } }
        | .unreadable => { s with dropped := x.take :: s.dropped }.endFinalize x
        | .held | .threw => { s with left := x.take :: s.left }.endFinalize x
      else s
    | none => s
  | .saved ok kept there =>
    match s.stop with
    | some x => match x.stage with
      | .saving .first =>
        if ok && kept then s.verdict x true
        else { s with stop := some (x.again kept there .retry) }
      | .saving .retry =>
        if ok && !kept then { s with stop := some (x.again false there .last) }
        else s.verdict x (ok && kept)
      | .saving .last => s.verdict x (ok && kept)
      | _ => s
    | none => s

/-- The controller of a song just opened. -/
def fresh : State := {}

inductive Reachable : State → Prop where
  | fresh : Reachable fresh
  | step {s : State} (h : Reachable s) (e : Event) : Reachable (step s e)

/-! ## Whom it waits for -/

/-- Whether [s] waits for this answer: the worker's, or that of something the
controller asked the screen for. -/
def owes (s : State) : Event → Bool
  | .granted _ => s.job.any (·.phase = .asking)
  | .setUp _ => s.job.any (·.phase = .setup) && !s.starts.any (·.creating)
  | .created _ => s.starts.any (·.creating)
  | .sounds _ => s.job.any (·.phase = .opening)
  | .started => s.job.any fun j => match j.phase with | .ended _ => true | _ => false
  | .discarded op => (s.start? op).any (·.stage = .discarding)
  | .resynced op _ => (s.start? op).any (·.stage = .resyncing) ||
      s.stop.any fun x => x.op = op && x.stage = .resyncing
  | .placed => s.stop.any (·.stage = .placing)
  | .retry => s.stop.any (·.stage = .awaitingGate)
  | .read .. => s.stop.any (·.stage = .reading)
  | .saved .. => s.stop.any fun x => match x.stage with | .saving _ => true | _ => false
  | _ => false

/-- How many answers are still to come, at most. -/
def Job.weight (j : Job) : Nat :=
  match j.phase with
  | .asking => 6 | .setup => 5 | .opening => 2 | .ended _ => 1

def Start.weight (x : Start) : Nat :=
  match x.stage with
  | .arming => if x.creating then 1 else 2
  | _ => 1

def Stop.weight (x : Stop) : Nat :=
  match x.stage with
  | .placing => 7 | .awaitingGate => 6 | .reading => 5
  | .saving .first => 4 | .saving .retry => 3 | .saving .last => 2 | .resyncing => 1

def State.weight (s : State) : Nat :=
  (s.job.map (·.weight)).getD 0 + (s.starts.map (·.weight)).sum + (s.stop.map (·.weight)).getD 0

/-! ## What holds at every step

At most one start is under way with the microphone, or drops the lane made for
it: the last one, [now]. The others wait for the resync after their take began,
and only for that. -/

def Parked (x : Start) : Prop :=
  x.stage = .resyncing ∧ x.awaitingMic = false ∧ x.creating = false ∧ x.created = none

/-- Nothing records or lands, and [op] never has. -/
def Quiet (s : State) (op : Nat) : Prop :=
  s.records = none ∧ s.stop = none ∧ op ∉ s.recorded

/-- The lane that take [op] goes into is fixed: the one of its setup. -/
def Aimed (s : State) (op : Nat) : Prop := ∃ lane, s.target = some lane ∧ (op, lane) ∈ s.aims

/-- The start under way, and where its worker is. -/
def Arming (s : State) (x : Start) (j : Job) : Prop :=
  x.op = j.op ∧ x.stage = .arming ∧ x.awaitingMic = true ∧ x.op < s.nextOp ∧
  (∀ lane, x.created = some lane → lane = .made x.op) ∧
  match j.phase with
  | .asking => x.creating = false ∧ x.created = none ∧ s.held = false ∧ Quiet s x.op
  | .setup => x.created = none ∧ s.held = false ∧ Quiet s x.op
  | .opening => x.creating = false ∧ s.held = true ∧ Quiet s x.op ∧ Aimed s x.op
  | .ended .armed => x.creating = false ∧ x.op ∈ s.recorded ∧
      (∀ t, s.records = some t → t = x.op) ∧ ∀ y, s.stop = some y → y.take = x.op
  | .ended _ => x.creating = false ∧ Quiet s x.op

def Now (s : State) : Option Start → Option Job → Prop
  | none, none => s.held = false ∧ s.cancelling = false
  | some x, none => x.stage = .discarding ∧ x.awaitingMic = false ∧ x.creating = false ∧
      x.created = none ∧ x.op < s.nextOp ∧ Quiet s x.op ∧ s.held = false ∧ s.cancelling = false
  | some x, some j => Arming s x j
  | none, some _ => False

/-- The takes whose audio is in someone's hands: recording, landing until it
is known what becomes of them, and what became of the others. -/
def State.landing (s : State) : Option Nat :=
  match s.stop with
  | some x => if x.stage = .resyncing then none else some x.take
  | none => none

def State.whereabouts (s : State) (t : Nat) : Nat :=
  s.records.toList.count t + s.landing.toList.count t + (s.song.map (·.1)).count t +
    s.left.count t + s.dropped.count t

structure Takes (s : State) : Prop where
  records : ∀ t, s.records = some t → s.stop = none ∧ t ∈ s.recorded ∧ Aimed s t
  stopping : s.stopping = s.stop.isSome
  stop : ∀ x, s.stop = some x → x.op < s.nextOp ∧ x.take ∈ s.recorded ∧ x.saveRan = false ∧
    (if x.stage = .placing then Aimed s x.take ∧ x.staged = none
      else ∃ lane, x.target = some lane ∧ (x.take, lane) ∈ s.aims) ∧
    (x.staged = none ∨ x.staged = x.target)
  one : ∀ t, s.whereabouts t = s.recorded.count t
  once : ∀ t, s.recorded.count t ≤ 1
  before : ∀ t ∈ s.recorded, t < s.nextOp
  song : ∀ t lane, (t, some lane) ∈ s.song → (t, lane) ∈ s.aims
  discarded : ∀ op lane, (op, lane) ∈ s.discarded →
    lane = .made op ∧ op ∉ s.recorded ∧ op < s.nextOp ∧ ∀ j, s.job = some j → j.op ≠ op

structure Core (s : State) (old : List Start) (now : Option Start) : Prop where
  starts : s.starts = old ++ now.toList
  parked : ∀ x ∈ old, Parked x
  older : ∀ x ∈ old, x.op < s.nextOp ∧ ∀ y, now = some y → x.op < y.op
  now : Now s now s.job
  takes : Takes s

theorem map_older {old : List Start} {op : Nat} {f : Start → Start}
    (h : ∀ x ∈ old, x.op ≠ op) : old.map (fun x => if x.op = op then f x else x) = old := by
  induction old with
  | nil => rfl
  | cons x xs ih =>
    simp only [List.map_cons, h x (List.mem_cons_self ..), if_false]
    rw [ih fun y hy => h y (List.mem_cons_of_mem x hy)]

theorem any_older {old : List Start} {p : Start → Bool} (h : ∀ x ∈ old, p x = false) :
    old.any p = false := by
  simpa [List.any_eq_false] using h

theorem find_older {old : List Start} {p : Start → Bool} (h : ∀ x ∈ old, p x = false)
    (l : List Start) : (old ++ l).find? p = l.find? p := by
  rw [List.find?_append, List.find?_eq_none.2 (by simpa using h)]; rfl

theorem filter_older {old : List Start} {op : Nat} (h : ∀ x ∈ old, x.op ≠ op) :
    old.filter (·.op ≠ op) = old := by
  simpa [List.filter_eq_self] using h

/-- Who waits is no part of it. -/
theorem core_settle {s : State} {old : List Start} {now : Option Start} :
    Core s.settle old now ↔ Core s old now :=
  ⟨fun ⟨a, b, c, d, e⟩ => ⟨a, b, c, d, ⟨e.1, e.2, e.3, e.4, e.5, e.6, e.7, e.8⟩⟩,
    fun ⟨a, b, c, d, e⟩ => ⟨a, b, c, d, ⟨e.1, e.2, e.3, e.4, e.5, e.6, e.7, e.8⟩⟩⟩

/-- What the takes say stays true when none of them moves. -/
theorem Takes.same {s s' : State} (h : Takes s) (hr : s'.records = s.records)
    (hs : s'.stop = s.stop) (hg : s'.stopping = s.stopping) (h1 : s'.song = s.song)
    (h2 : s'.left = s.left) (h3 : s'.dropped = s.dropped) (h4 : s'.recorded = s.recorded)
    (h5 : s'.discarded = s.discarded) (hn : s.nextOp ≤ s'.nextOp) (ha : s.aims ⊆ s'.aims)
    (ht : s'.target = s.target ∨ (s.records = none ∧ s.stop = none))
    (hj : ∀ j, s'.job = some j → ∀ op lane, (op, lane) ∈ s.discarded → j.op ≠ op) :
    Takes s' := by
  have aimed {t} (hw : s.records ≠ none ∨ s.stop ≠ none) : Aimed s t → Aimed s' t := by
    rintro ⟨lane, h6, h7⟩
    refine ⟨lane, ?_, ha h7⟩
    rcases ht with ht | ⟨ht, ht'⟩
    · rw [ht, h6]
    · rcases hw with hw | hw <;> contradiction
  constructor
  · intro t h6
    rw [hr] at h6
    obtain ⟨a, b, c⟩ := h.records t h6
    exact ⟨hs ▸ a, h4 ▸ b, aimed (.inl (by simp [h6])) c⟩
  · rw [hg, hs, h.stopping]
  · intro x h6
    rw [hs] at h6
    obtain ⟨a, b, c, d, e⟩ := h.stop x h6
    refine ⟨by omega, h4 ▸ b, c, ?_, e⟩
    split
    · rename_i h7; rw [if_pos h7] at d; exact ⟨aimed (.inr (by simp [h6])) d.1, d.2⟩
    · rename_i h7; rw [if_neg h7] at d
      obtain ⟨lane, f, g⟩ := d; exact ⟨lane, f, ha g⟩
  · intro t
    have := h.one t
    simpa [State.whereabouts, State.landing, hr, hs, h1, h2, h3, h4] using this
  · rw [h4]; exact h.once
  · intro t h6; rw [h4] at h6; exact Nat.lt_of_lt_of_le (h.before t h6) hn
  · intro t lane h6; rw [h1] at h6; exact ha (h.song t lane h6)
  · intro op lane h6
    rw [h5] at h6
    obtain ⟨a, b, c, _⟩ := h.discarded op lane h6
    exact ⟨a, h4 ▸ b, by omega, fun j h7 => hj j h7 op lane h6⟩

section
variable {s : State} {old : List Start} {now : Option Start}

theorem Core.still (h : Core s old now) (disposed editing leaving : Bool)
    (waiters : List Waiter) : Core { s with disposed, editing, leaving, waiters } old now :=
  let ⟨a, b, c, d, e⟩ := h
  ⟨a, b, c, d, ⟨e.1, e.2, e.3, e.4, e.5, e.6, e.7, e.8⟩⟩

theorem Core.old_op (h : Core s old now) {x : Start} (hx : now = some x) :
    ∀ y ∈ old, y.op ≠ x.op := fun y hy => Nat.ne_of_lt ((h.older y hy).2 x hx)

/-- The last start, changed. -/
theorem Core.onStart (h : Core s old now) {x : Start} (hx : now = some x) (f : Start → Start) :
    (s.onStart x.op f).starts = old ++ [f x] := by
  subst hx
  simp only [State.onStart, h.starts, List.map_append, map_older (h.old_op rfl),
    Option.toList_some, List.map_cons, if_true, List.map_nil]

theorem Core.start_now (h : Core s old now) {x : Start} (hx : now = some x) :
    s.start? x.op = some x := by
  subst hx
  rw [State.start?, h.starts, find_older (by simpa using h.old_op rfl)]
  simp

/-- With no start under way, nothing is held or being cancelled. -/
theorem Core.not_starting (h : Core s old now) (hs : s.starting = false) :
    now = none ∧ s.job = none := by
  have hn := h.now
  cases now with
  | none => cases hj : s.job with
    | none => exact ⟨rfl, rfl⟩
    | some j => rw [hj] at hn; exact hn.elim
  | some x =>
    exfalso
    have hx : x ∈ s.starts := by rw [h.starts]; simp
    simp only [State.starting, Bool.or_eq_false_iff, List.any_eq_false, decide_eq_true_eq] at hs
    cases hj : s.job with
    | none => rw [hj] at hn; exact hs.2 x hx hn.1
    | some j => rw [hj] at hn; exact hs.1.1.2 x hx hn.2.2.1

theorem core_record (h : Core s old now) : ∃ old now, Core (step s .record) old now := by
  simp only [step]
  split
  · exact ⟨old, now, h⟩
  · rename_i hg
    simp only [Bool.or_eq_true, not_or, Bool.not_eq_true, Option.isSome_eq_false_iff,
      Option.isNone_iff_eq_none] at hg
    obtain ⟨⟨⟨⟨⟨_, hr⟩, hst⟩, hsp⟩, _⟩, _⟩ := hg
    obtain ⟨rfl, hj⟩ := h.not_starting hst
    have hstop : s.stop = none := by
      have := h.takes.stopping; rw [hsp] at this
      simpa using this.symm
    have hn := h.now
    rw [hj] at hn
    refine ⟨old, some { op := s.nextOp }, ?_, h.parked, ?_, ?_, ?_⟩
    · simp [h.starts]
    · intro x hx
      have := (h.older x hx).1
      exact ⟨Nat.lt_succ_of_lt this, by rintro y ⟨⟩; exact this⟩
    · refine ⟨rfl, rfl, rfl, Nat.lt_succ_self _, by simp, rfl, rfl, hn.1, hr, hstop, ?_⟩
      exact fun hm => Nat.lt_irrefl _ (h.takes.before _ hm)
    · refine h.takes.same rfl rfl rfl rfl rfl rfl rfl rfl (Nat.le_succ _) (fun _ => id)
        (.inl rfl) ?_
      rintro j ⟨⟩ op lane hd
      exact Ne.symm (Nat.ne_of_lt (h.takes.discarded op lane hd).2.2.1)

theorem Core.no_stop (h : Core s old now) {t : Nat} (ht : s.records = some t) :
    s.stop = none := (h.takes.records t ht).1

theorem Core.no_records (h : Core s old now) {x : Stop} (hx : s.stop = some x) :
    s.records = none := by
  cases hr : s.records with
  | none => rfl
  | some t => rw [h.no_stop hr] at hx; cases hx

/-- While a take records or lands, no start but its own is under way, and that
one's worker is done. -/
theorem Now.busy {j : Option Job} (h : Now s now j) (hb : s.records ≠ none ∨ s.stop ≠ none) :
    (now = none ∧ j = none ∧ s.held = false ∧ s.cancelling = false) ∨
    ∃ x c, now = some x ∧ j = some { op := x.op, phase := .ended .armed, cancelled := c } ∧
      x.stage = .arming ∧ x.awaitingMic = true ∧ x.creating = false ∧
      x.op < s.nextOp ∧ (∀ lane, x.created = some lane → lane = .made x.op) ∧
      x.op ∈ s.recorded ∧ (∀ t, s.records = some t → t = x.op) ∧
      ∀ y, s.stop = some y → y.take = x.op := by
  have quiet {op} : ¬ Quiet s op := fun ⟨a, b, _⟩ => hb.elim (· a) (· b)
  match now, j, h with
  | none, none, h => exact .inl ⟨rfl, rfl, h⟩
  | some x, none, h => exact absurd h.2.2.2.2.2.1 quiet
  | some x, some ⟨op, phase, c⟩, h =>
    obtain ⟨rfl, h2, h3, h4, h5, h6⟩ := h
    match phase, h6 with
    | .asking, h6 => exact absurd h6.2.2.2 quiet
    | .setup, h6 => exact absurd h6.2.2 quiet
    | .opening, h6 => exact absurd h6.2.2.1 quiet
    | .ended .cancelled, h6 => exact absurd h6.2 quiet
    | .ended .failed, h6 => exact absurd h6.2 quiet
    | .ended .armed, h6 =>
      exact .inr ⟨x, c, rfl, rfl, h2, h3, h6.1, h4, h5, h6.2⟩

/-- The stopped take goes on landing, or has landed: the starts don't
notice. -/
theorem core_stop (h : Core s old now) {x : Stop} (hx : s.stop = some x) {s' : State}
    (h1 : s'.starts = s.starts) (h2 : s'.job = s.job) (h3 : s'.held = s.held)
    (h4 : s'.cancelling = s.cancelling) (h5 : s'.nextOp = s.nextOp) (h6 : s'.aims = s.aims)
    (h7 : s'.recorded = s.recorded) (h8 : s'.records = s.records)
    (h9 : s'.discarded = s.discarded)
    (hy : (s'.stop = none ∧ s'.stopping = false) ∨ ∃ y, s'.stop = some y ∧ s'.stopping = true ∧
      y.op = x.op ∧ y.take = x.take ∧ y.saveRan = false ∧ y.stage ≠ .placing ∧
      (∃ lane, y.target = some lane ∧ (x.take, lane) ∈ s.aims) ∧
      (y.staged = none ∨ y.staged = y.target))
    (one : ∀ t, s'.whereabouts t = s.whereabouts t)
    (song : ∀ t lane, (t, some lane) ∈ s'.song → (t, lane) ∈ s.aims) : Core s' old now := by
  have hr := h.no_records hx
  have take {y} (e : s'.stop = some y) : y.take = x.take := by
    rcases hy with ⟨e', _⟩ | ⟨y', e', _, _, e'', _⟩
    · rw [e'] at e; cases e
    · rw [e'] at e; cases e; exact e''
  refine ⟨h1 ▸ h.starts, h.parked, h5 ▸ h.older, ?_, ?_⟩
  · rcases h.now.busy (.inr (by simp [hx])) with ⟨rfl, hj, a, b⟩ |
      ⟨z, c, rfl, hj, a, b, d, e, f, g, i, k⟩
    · rw [h2, hj]; exact ⟨h3 ▸ a, h4 ▸ b⟩
    · rw [h2, hj]
      refine ⟨rfl, a, b, h5 ▸ e, f, d, h7 ▸ g, by simp [h8, hr], fun y hy => ?_⟩
      rw [take hy]; exact k x hx
  · constructor
    · simp [h8, hr]
    · rcases hy with ⟨a, b⟩ | ⟨y, a, b, _⟩ <;> simp [a, b]
    · intro y e
      rcases hy with ⟨e', _⟩ | ⟨y', e', _, a, b, c, d, f, g⟩
      · rw [e'] at e; cases e
      · rw [e'] at e; cases e
        obtain ⟨i, j, _⟩ := h.takes.stop x hx
        exact ⟨by omega, by rw [h7, b]; exact j, c, by rw [if_neg d, b, h6]; exact f, g⟩
    · intro t; rw [one, h7]; exact h.takes.one t
    · rw [h7]; exact h.takes.once
    · rw [h7, h5]; exact h.takes.before
    · rw [h6]; exact song
    · rw [h7, h5, h9, h2]; exact h.takes.discarded

/-- Where the stopped take goes, once its place is noted. -/
theorem Core.stop_lane (h : Core s old now) {x : Stop} (hx : s.stop = some x)
    (hp : x.stage ≠ .placing) : ∃ lane, x.target = some lane ∧ (x.take, lane) ∈ s.aims := by
  have := (h.takes.stop x hx).2.2.2.1
  rwa [if_neg hp] at this

theorem core_tryFinalize (h : Core s old now) {x y : Stop} (hx : s.stop = some x)
    (hl : x.stage ≠ .resyncing) (h1 : y.op = x.op) (h2 : y.take = x.take)
    (h3 : ∃ lane, y.target = some lane ∧ (x.take, lane) ∈ s.aims) (h4 : y.staged = none ∨ y.staged = y.target)
    (h5 : y.saveRan = false) (target : Option Lane) :
    Core ({ s with target }.tryFinalize y) old now := by
  have hs : s.stopping = true := by rw [h.takes.stopping, hx]; rfl
  refine core_stop h hx rfl rfl rfl rfl rfl rfl rfl rfl rfl
    (.inr ⟨_, rfl, hs, h1, h2, h5, ?_, h3, h4⟩) ?_ h.takes.song
  · dsimp only; split <;> simp
  · intro t
    simp only [State.whereabouts, State.landing, State.tryFinalize, hx, if_neg hl, h2]
    split <;> simp_all

theorem core_placed (h : Core s old now) : Core (step s .placed) old now := by
  simp only [step]
  split
  · rename_i x hx
    split
    · rename_i hp
      have hw := h.takes.stop x hx
      rw [if_pos hp] at hw
      obtain ⟨_, _, a, ⟨b, c⟩, _⟩ := hw
      exact core_tryFinalize (y := { x with target := s.target }) h hx (by simp [hp]) rfl rfl b
        (.inl c) a none
    · exact h
  · exact h

theorem core_retry (h : Core s old now) : Core (step s .retry) old now := by
  simp only [step]
  split
  · rename_i x hx
    split
    · rename_i hp
      have hw := h.takes.stop x hx
      exact core_tryFinalize h hx (by simp [hp]) rfl rfl (h.stop_lane hx (by simp [hp]))
        hw.2.2.2.2 hw.2.2.1 s.target
    · exact h
  · exact h

/-- The end of a stopped take, once its audio is somewhere. -/
theorem core_endFinalize (h : Core s old now) {x y : Stop} (hx : s.stop = some x)
    (hp : x.stage ≠ .placing) (h1 : y.op = x.op) (h2 : y.take = x.take)
    (h3 : y.target = x.target) (h4 : y.staged = none ∨ y.staged = y.target)
    {song : List (Nat × Option Lane)} {left dropped : List Nat}
    (one : ∀ t, (song.map (·.1)).count t + left.count t + dropped.count t =
      (if x.stage = .resyncing then none else some x.take : Option Nat).toList.count t +
        (s.song.map (·.1)).count t + s.left.count t + s.dropped.count t)
    (hs : ∀ t lane, (t, some lane) ∈ song → (t, lane) ∈ s.aims) :
    Core ({ s with song, left, dropped }.endFinalize y) old now := by
  have hr := h.no_records hx
  have hg : s.stopping = true := by rw [h.takes.stopping, hx]; rfl
  unfold State.endFinalize
  split
  · rename_i hy
    refine core_stop h hx rfl rfl rfl rfl rfl rfl rfl rfl rfl
      (.inr ⟨_, rfl, hg, h1, h2, ?_, by simp, ?_, h4⟩) ?_ hs
    · simp only [Bool.and_eq_true, Bool.not_eq_true'] at hy; exact hy.1
    · rw [h3]; exact h.stop_lane hx hp
    · intro t
      have := one t
      simp only [State.whereabouts, State.landing, hr, hx, if_true]
      simp only [Option.toList_none, List.count_nil] at *
      split <;> simp_all <;> omega
  · rw [State.stopFinished, core_settle]
    refine core_stop h hx rfl rfl rfl rfl rfl rfl rfl rfl rfl (.inl ⟨rfl, rfl⟩) ?_ hs
    intro t
    have := one t
    simp only [State.whereabouts, State.landing, hr, hx]
    simp only [Option.toList_none, List.count_nil] at *
    split <;> simp_all <;> omega

theorem core_read (h : Core s old now) (r : Read) (there : Bool) :
    Core (step s (.read r there)) old now := by
  simp only [step]
  split
  · rename_i x hx
    split
    · rename_i hp
      have hw := h.takes.stop x hx
      have hg : s.stopping = true := by rw [h.takes.stopping, hx]; rfl
      have hl := h.stop_lane hx (by simp [hp])
      have staged : Core { s with stop := some { x with
          staged := if there then x.target else none, stage := .saving .first } } old now := by
        refine core_stop h hx rfl rfl rfl rfl rfl rfl rfl rfl rfl
          (.inr ⟨_, rfl, hg, rfl, rfl, hw.2.2.1, by simp, hl, ?_⟩) ?_ h.takes.song
        · cases there <;> simp
        · intro t; simp [State.whereabouts, State.landing, hx, hp]
      cases r with
      | clean => exact staged
      | partly => exact staged
      | unreadable =>
        refine core_endFinalize h hx (by simp [hp]) rfl rfl rfl hw.2.2.2.2 ?_ h.takes.song
        intro t; simp [hp, List.count_cons]; omega
      | held =>
        refine core_endFinalize h hx (by simp [hp]) rfl rfl rfl hw.2.2.2.2 ?_ h.takes.song
        intro t; simp [hp, List.count_cons]; omega
      | threw =>
        refine core_endFinalize h hx (by simp [hp]) rfl rfl rfl hw.2.2.2.2 ?_ h.takes.song
        intro t; simp [hp, List.count_cons]; omega
    · exact h
  · exact h

theorem core_verdict (h : Core s old now) {x : Stop} (hx : s.stop = some x) {a : Attempt}
    (hp : x.stage = .saving a) (landed : Bool) : Core (s.verdict x landed) old now := by
  have hw := h.takes.stop x hx
  obtain ⟨lane, hl, hl'⟩ := h.stop_lane hx (by simp [hp])
  refine core_endFinalize (y := { x with saveRan := true }) h hx (by simp [hp]) rfl rfl rfl
    hw.2.2.2.2 ?_ ?_
  · intro t; cases landed <;> simp [hp, List.count_cons] <;> omega
  · intro t lane' hm
    cases landed with
    | false => exact h.takes.song t lane' hm
    | true =>
      rcases List.mem_cons.1 hm with e | e
      · obtain ⟨rfl, e⟩ := Prod.mk.inj e
        rcases hw.2.2.2.2 with e' | e'
        · rw [e'] at e; cases e
        · rw [e', hl] at e; cases e; exact hl'
      · exact h.takes.song t lane' e

theorem core_again (h : Core s old now) {x : Stop} (hx : s.stop = some x) {a : Attempt}
    (hp : x.stage = .saving a) (kept there : Bool) (b : Attempt) :
    Core { s with stop := some (x.again kept there b) } old now := by
  have hw := h.takes.stop x hx
  have hg : s.stopping = true := by rw [h.takes.stopping, hx]; rfl
  have hl := h.stop_lane hx (by simp [hp])
  refine core_stop h hx rfl rfl rfl rfl rfl rfl rfl rfl rfl
    (.inr ⟨_, rfl, hg, rfl, rfl, hw.2.2.1, by simp [Stop.again], hl, ?_⟩) ?_ h.takes.song
  · cases kept <;> cases there <;> simp [Stop.again, hw.2.2.2.2]
  · intro t; simp [State.whereabouts, State.landing, hx, hp, Stop.again]

theorem core_saved (h : Core s old now) (ok kept there : Bool) :
    Core (step s (.saved ok kept there)) old now := by
  simp only [step]
  split
  · rename_i x hx
    split
    · rename_i hp
      split
      · exact core_verdict h hx hp _
      · exact core_again h hx hp _ _ _
    · rename_i hp
      split
      · exact core_again h hx hp _ _ _
      · exact core_verdict h hx hp _
    · rename_i hp; exact core_verdict h hx hp _
    · exact h
  · exact h

/-- The start's worker learns that it is cancelled. -/
theorem core_cancel (h : Core s old now) (c : Bool) (hc : s.job = none → c = s.cancelling) :
    Core { s with job := s.job.map ({ · with cancelled := true }), cancelling := c } old now := by
  have hn := h.now
  refine ⟨h.starts, h.parked, h.older, ?_, ?_⟩
  · show Now _ now (s.job.map _)
    cases hj : s.job with
    | none => rw [hc hj]; rw [hj] at hn; cases now <;> exact hn
    | some j => rw [hj] at hn; cases now <;> exact hn
  · refine h.takes.same rfl rfl rfl rfl rfl rfl rfl rfl (Nat.le_refl _) (fun _ => id)
      (.inl rfl) ?_
    intro j hk op lane hd
    obtain ⟨j', hj', rfl⟩ := Option.map_eq_some_iff.1 hk
    exact (h.takes.discarded op lane hd).2.2.2 j' hj'

/-- The take that records ends there, its file left. -/
theorem core_leave (h : Core s old now) :
    Core { s with records := none, left := s.records.toList ++ s.left } old now := by
  refine ⟨h.starts, h.parked, h.older, ?_, ?_⟩
  · have hn := h.now
    show Now _ now s.job
    cases hj : s.job with
    | none =>
      rw [hj] at hn
      cases now with
      | none => exact hn
      | some x =>
        obtain ⟨a, b, c, d, e, ⟨_, f⟩, g⟩ := hn
        exact ⟨a, b, c, d, e, ⟨rfl, f⟩, g⟩
    | some j =>
      rw [hj] at hn
      cases now with
      | none => exact hn
      | some x =>
        obtain ⟨op, phase, c⟩ := j
        obtain ⟨a, b, c, d, e, f⟩ := hn
        refine ⟨a, b, c, d, e, ?_⟩
        match phase, f with
        | .asking, ⟨f, g, i, _, j⟩ => exact ⟨f, g, i, rfl, j⟩
        | .setup, ⟨g, i, _, j⟩ => exact ⟨g, i, rfl, j⟩
        | .opening, ⟨g, i, ⟨_, j⟩, k⟩ => exact ⟨g, i, ⟨rfl, j⟩, k⟩
        | .ended .cancelled, ⟨g, _, j⟩ => exact ⟨g, rfl, j⟩
        | .ended .failed, ⟨g, _, j⟩ => exact ⟨g, rfl, j⟩
        | .ended .armed, ⟨g, i, _, j⟩ => exact ⟨g, i, nofun, j⟩
  · have ht := h.takes
    refine ⟨nofun, ht.stopping, ht.stop, ?_, ht.once, ht.before, ht.song, ht.discarded⟩
    intro t
    show _ = s.recorded.count t
    rw [← ht.one t]
    simp only [State.whereabouts, State.landing, List.count_append]
    simp; omega

/-- Any press that ends the take, or cancels its start. -/
theorem core_stopTake (h : Core s old now) : Core s.stopTake.1 old now := by
  unfold State.stopTake
  split
  · rename_i t ht
    obtain ⟨h1, h2, h3⟩ := h.takes.records t ht
    have hs : s.stopping = false := by rw [h.takes.stopping, h1]; rfl
    refine ⟨h.starts, h.parked, ?_, ?_, ?_⟩
    · intro x hx
      exact ⟨Nat.lt_succ_of_lt (h.older x hx).1, (h.older x hx).2⟩
    · rcases h.now.busy (.inl (by simp [ht])) with ⟨rfl, hj, a, b⟩ |
        ⟨z, c, rfl, hj, a, b, d, e, f, g, i, k⟩
      · show Now _ none s.job
        rw [hj]; exact ⟨a, b⟩
      · show Now _ (some z) s.job
        rw [hj]
        exact ⟨rfl, a, b, Nat.lt_succ_of_lt e, f, d, g, by simp, by rintro y ⟨⟩; exact i t ht⟩
    · constructor
      · simp
      · rfl
      · rintro x ⟨⟩
        exact ⟨Nat.lt_succ_self _, h2, rfl, ⟨h3, rfl⟩, .inl rfl⟩
      · intro t'
        have := h.takes.one t'
        simp only [State.whereabouts, State.landing, ht, h1] at this ⊢
        simp at this ⊢; omega
      · exact h.takes.once
      · exact fun t ht => Nat.lt_succ_of_lt (h.takes.before t ht)
      · exact h.takes.song
      · intro op lane hd
        obtain ⟨a, b, c, d⟩ := h.takes.discarded op lane hd
        exact ⟨a, b, Nat.lt_succ_of_lt c, d⟩
  · split
    · rename_i hm
      exact core_cancel h true fun hj => by simp [State.micStarting, hj] at hm
    · exact h

theorem core_dispose (h : Core s old now) : Core (step s .dispose) old now := by
  exact (core_cancel (core_leave h) s.cancelling fun _ => rfl).still true _ _ _

theorem core_granted (h : Core s old now) (yes : Bool) :
    Core (step s (.granted yes)) old now := by
  simp only [step]
  split
  · rename_i op c hj
    have hn := h.now
    rw [hj] at hn
    cases now with
    | none => exact hn.elim
    | some x =>
      obtain ⟨a, b, d, e, f, g, i, k, l⟩ := hn
      refine ⟨h.starts, h.parked, h.older, ⟨a, b, d, e, f, ?_⟩, ?_⟩
      · cases yes
        · exact ⟨g, l⟩
        · cases c
          · exact ⟨i, k, l⟩
          · exact ⟨g, l⟩
      · refine h.takes.same rfl rfl rfl rfl rfl rfl rfl rfl (Nat.le_refl _) (fun _ => id)
          (.inl rfl) ?_
        rintro j ⟨⟩ op' lane hd
        have := (h.takes.discarded op' lane hd).2.2.2 _ hj
        exact this
  · exact h

/-- The step from a start's setup to the microphone. -/
theorem core_finishSetup (h : Core s old (some x)) {c : Bool}
    (hj : s.job = some { op := x.op, phase := .setup, cancelled := c }) {f : Start → Start}
    (hf : (f x).op = x.op ∧ (f x).stage = .arming ∧ (f x).awaitingMic = true ∧
      (f x).creating = false ∧ ∀ l, (f x).created = some l → l = .made x.op) (lane : Lane) :
    Core ((s.onStart x.op f).finishSetup x.op lane) old (some (f x)) := by
  have hn := h.now
  rw [hj] at hn
  obtain ⟨_, _, _, b, _, _, _, d⟩ := hn
  obtain ⟨f1, f2, f3, f4, f5⟩ := hf
  refine ⟨h.onStart rfl f, h.parked, ?_, ?_, ?_⟩
  · intro y hy
    refine ⟨(h.older y hy).1, ?_⟩
    rintro z ⟨⟩
    rw [f1]; exact (h.older y hy).2 x rfl
  · show Now _ (some (f x)) (s.job.map _)
    rw [hj]
    refine ⟨f1, f2, f3, by rw [f1]; exact b, by rw [f1]; exact f5, f4, rfl, by rw [f1]; exact d,
      lane, rfl, ?_⟩
    rw [f1]; exact List.mem_cons_self ..
  · refine h.takes.same rfl rfl rfl rfl rfl rfl rfl rfl (Nat.le_refl _)
      (List.subset_cons_self ..) (.inr ⟨d.1, d.2.1⟩) ?_
    intro j hk op' lane hd
    obtain ⟨j', hj', rfl⟩ := Option.map_eq_some_iff.1 hk
    exact (h.takes.discarded op' lane hd).2.2.2 j' hj'

theorem onStart_onStart (s : State) (op : Nat) (f g : Start → Start)
    (hf : ∀ x, (f x).op = x.op) :
    (s.onStart op f).onStart op g = s.onStart op (g ∘ f) := by
  simp only [State.onStart, List.map_map]
  congr 1
  apply List.map_congr_left
  intro x _
  simp only [Function.comp]
  by_cases h : x.op = op
  · simp [h, hf]
  · simp [h]

theorem Core.any_creating (h : Core s old now) :
    s.starts.any (·.creating) = (now.map (·.creating)).getD false := by
  rw [h.starts, List.any_append, any_older fun x hx => (h.parked x hx).2.2.1]
  cases now <;> simp

theorem core_setUp (h : Core s old now) (selected : Option Lane) :
    ∃ now, Core (step s (.setUp selected)) old now := by
  simp only [step]
  split
  · rename_i op c hj
    split
    · exact ⟨now, h⟩
    · rename_i hc
      have hn := h.now
      rw [hj] at hn
      cases now with
      | none => exact hn.elim
      | some x =>
        obtain ⟨rfl, b, d, e, f, g, i, k⟩ := hn
        rw [h.any_creating] at hc
        have hc : x.creating = false := by simpa using hc
        split
        · rename_i lane _
          exact ⟨_, core_finishSetup h hj (f := ({ · with setUp := true }))
            ⟨rfl, b, d, hc, by simp [g]⟩ lane⟩
        · refine ⟨some { x with setUp := true, creating := true }, ?_⟩
          rw [onStart_onStart (hf := ?hf)]
          case hf => exact fun _ => rfl
          refine ⟨h.onStart rfl _, h.parked, ?_, ?_, ?_⟩
          · intro y hy
            refine ⟨(h.older y hy).1, ?_⟩
            rintro z ⟨⟩
            exact (h.older y hy).2 x rfl
          · show Now _ _ s.job
            rw [hj]
            exact ⟨rfl, b, d, e, by simp [g], g, i, k⟩
          · exact h.takes.same rfl rfl rfl rfl rfl rfl rfl rfl (Nat.le_refl _) (fun _ => id)
              (.inl rfl) fun j hj op' lane hd => (h.takes.discarded op' lane hd).2.2.2 j hj
  · exact ⟨now, h⟩

/-- Who waits for a lane to be made is the start under way. -/
theorem Core.creating (h : Core s old now) {y : Start}
    (hy : s.starts.find? (·.creating) = some y) :
    now = some y ∧ y.creating = true ∧
      ∃ c, s.job = some { op := y.op, phase := .setup, cancelled := c } := by
  rw [h.starts, find_older fun x hx => (h.parked x hx).2.2.1] at hy
  cases now with
  | none => cases hy
  | some x =>
    simp only [Option.toList_some, List.find?_cons, List.find?_nil] at hy
    split at hy
    · rename_i hc
      cases hy
      refine ⟨rfl, hc, ?_⟩
      have hn := h.now
      cases hj : s.job with
      | none => rw [hj] at hn; simp [hn.2.2.1] at hc
      | some j =>
        obtain ⟨op, phase, c⟩ := j
        rw [hj] at hn
        obtain ⟨rfl, _, _, _, _, hn⟩ := hn
        match phase, hn with
        | .asking, hn => simp [hn.1] at hc
        | .setup, _ => exact ⟨c, rfl⟩
        | .opening, hn => simp [hn.1] at hc
        | .ended .armed, hn => simp [hn.1] at hc
        | .ended .cancelled, hn => simp [hn.1] at hc
        | .ended .failed, hn => simp [hn.1] at hc
    · cases hy

theorem core_created (h : Core s old now) (ok : Bool) :
    ∃ now, Core (step s (.created ok)) old now := by
  simp only [step]
  split
  · exact ⟨now, h⟩
  · rename_i y hy
    obtain ⟨rfl, _, c, hj⟩ := h.creating hy
    have hn := h.now
    rw [hj] at hn
    obtain ⟨_, a, b, d, e, f, g, i⟩ := hn
    split
    · rw [onStart_onStart (hf := ?hf)]
      case hf => exact fun _ => rfl
      exact ⟨_, core_finishSetup h hj ⟨rfl, a, b, rfl, by rintro l ⟨⟩; rfl⟩ _⟩
    · refine ⟨some { y with creating := false }, h.onStart rfl _, h.parked, ?_, ?_, ?_⟩
      · intro z hz
        refine ⟨(h.older z hz).1, ?_⟩
        rintro w ⟨⟩
        exact (h.older z hz).2 y rfl
      · show Now _ _ (s.job.map _)
        rw [hj]
        exact ⟨rfl, a, b, d, by simp [f], rfl, i⟩
      · refine h.takes.same rfl rfl rfl rfl rfl rfl rfl rfl (Nat.le_refl _) (fun _ => id)
          (.inl rfl) ?_
        intro j hk op' lane hd
        obtain ⟨j', hj', rfl⟩ := Option.map_eq_some_iff.1 hk
        exact (h.takes.discarded op' lane hd).2.2.2 j' hj'

theorem core_sounds (h : Core s old now) (yes : Bool) :
    Core (step s (.sounds yes)) old now := by
  simp only [step]
  split
  · rename_i op c hj
    have hn := h.now
    rw [hj] at hn
    cases now with
    | none => exact hn.elim
    | some x =>
      obtain ⟨rfl, b, d, e, f, g, i, k, l⟩ := hn
      have ended (o : Outcome) (ho : o ≠ .armed) :
          Core { s with job := some { op := x.op, phase := .ended o, cancelled := c } } old
            (some x) := by
        refine ⟨h.starts, h.parked, h.older, ⟨rfl, b, d, e, f, ?_⟩, ?_⟩
        · cases o
          · exact absurd rfl ho
          · exact ⟨g, k⟩
          · exact ⟨g, k⟩
        · refine h.takes.same rfl rfl rfl rfl rfl rfl rfl rfl (Nat.le_refl _) (fun _ => id)
            (.inl rfl) ?_
          rintro j ⟨⟩ op' lane hd
          have := (h.takes.discarded op' lane hd).2.2.2 _ hj
          exact this
      cases c
      · cases yes
        · exact ended .failed (by simp)
        · obtain ⟨k1, k2, k3⟩ := k
          refine ⟨h.starts, h.parked, h.older, ⟨rfl, b, d, e, f, g, ?_⟩, ?_⟩
          · refine ⟨List.mem_cons_self .., ?_, ?_⟩
            · rintro t ⟨⟩; rfl
            · intro y hy
              have hy : s.stop = some y := hy
              rw [k2] at hy; cases hy
          · refine ⟨?_, h.takes.stopping, ?_, ?_, ?_, ?_, h.takes.song, ?_⟩
            · rintro t ⟨⟩; exact ⟨k2, List.mem_cons_self .., l⟩
            · intro y hy
              have hy : s.stop = some y := hy
              rw [k2] at hy; cases hy
            · intro t
              have := h.takes.one t
              simp only [State.whereabouts, State.landing, k1, k2] at this ⊢
              simp [List.count_cons] at this ⊢; omega
            · intro t
              show (x.op :: s.recorded).count t ≤ 1
              rw [List.count_cons]
              have := h.takes.once t
              split
              · rename_i ht
                have ht : x.op = t := by simpa using ht
                subst ht
                rw [List.count_eq_zero.2 k3]; omega
              · omega
            · intro t ht
              rcases List.mem_cons.1 ht with rfl | ht
              · exact e
              · exact h.takes.before t ht
            · intro op' lane hd
              obtain ⟨m, n, o, p⟩ := h.takes.discarded op' lane hd
              have p := p _ hj
              refine ⟨m, ?_, o, ?_⟩
              · intro hm
                rcases List.mem_cons.1 hm with rfl | hm
                · exact p rfl
                · exact n hm
              · rintro j ⟨⟩; exact p
      · exact ended .cancelled (by simp)
  · exact h

theorem find_last (hs : s.starts = old ++ [x]) (ho : ∀ y ∈ old, y.op < x.op) :
    s.start? x.op = some x := by
  rw [State.start?, hs, find_older (by simpa using fun y hy => Nat.ne_of_lt (ho y hy))]
  simp

/-- A start that never got a take ends: it takes the lane back that was made
for it, or is over. -/
theorem core_finallyArm {x : Start} (hs : s.starts = old ++ [x]) (hp : ∀ y ∈ old, Parked y)
    (ho : ∀ y ∈ old, y.op < x.op) (hx : x.op < s.nextOp) (h1 : x.awaitingMic = false)
    (h2 : x.creating = false) (h3 : ∀ l, x.created = some l → l = .made x.op)
    (h4 : Quiet s x.op) (h5 : s.held = false) (h6 : s.cancelling = false) (h7 : s.job = none)
    (h8 : Takes s) : ∃ now, Core (s.finallyArm x.op) old now := by
  have ho' : ∀ y ∈ old, y.op ≠ x.op := fun y hy => Nat.ne_of_lt (ho y hy)
  unfold State.finallyArm
  rw [find_last hs ho]
  dsimp only
  split
  · rename_i lane hl
    refine ⟨some { x with created := none, stage := .discarding }, ?_, hp, ?_, ?_, ?_⟩
    · simp only [State.onStart, hs, List.map_append, map_older ho', List.map_cons, List.map_nil,
        if_true, Option.toList_some]
    · intro y hy
      refine ⟨Nat.lt_trans (ho y hy) hx, ?_⟩
      rintro z ⟨⟩
      exact ho y hy
    · show Now _ _ s.job
      rw [h7]
      exact ⟨rfl, h1, h2, rfl, hx, h4, h5, h6⟩
    · refine ⟨h8.records, h8.stopping, h8.stop, h8.one, h8.once, h8.before, h8.song, ?_⟩
      intro op lane' hd
      rcases List.mem_cons.1 hd with e | hd
      · cases e
        refine ⟨h3 _ hl, h4.2.2, hx, fun j hj => ?_⟩
        have hj : s.job = some j := hj
        rw [h7] at hj; cases hj
      · exact h8.discarded op lane' hd
  · refine ⟨none, core_settle.2 ⟨?_, hp, ?_, ?_, ?_⟩⟩
    · simp only [hs, List.filter_append, filter_older ho']
      simp
    · exact fun y hy => ⟨Nat.lt_trans (ho y hy) hx, nofun⟩
    · show Now _ none s.job
      rw [h7]
      exact ⟨h5, h6⟩
    · exact h8.same rfl rfl rfl rfl rfl rfl rfl rfl (Nat.le_refl _) (fun _ => id) (.inl rfl)
        fun j hj op lane hd => (h8.discarded op lane hd).2.2.2 j hj

theorem core_started (h : Core s old now) : ∃ old now, Core (step s .started) old now := by
  simp only [step]
  split
  · rename_i op o c hj
    have hn := h.now
    rw [hj] at hn
    cases now with
    | none => exact hn.elim
    | some x =>
      obtain ⟨rfl, a, b, d, e, f⟩ := hn
      have hs := h.onStart rfl ({ · with awaitingMic := false })
      have ho := fun y hy => (h.older y hy).2 x rfl
      have ht : Takes { s.onStart x.op ({ · with awaitingMic := false }) with
          job := none, cancelling := false, held := false } :=
        h.takes.same rfl rfl rfl rfl rfl rfl rfl rfl (Nat.le_refl _) (fun _ => id) (.inl rfl) nofun
      split
      · rename_i ha
        subst ha
        refine ⟨old ++ [{ x with
          awaitingMic := false, created := none, gen := some s.generation, stage := .resyncing }],
          none, ?_, ?_, ?_, ⟨rfl, rfl⟩, ?_⟩
        · simp only [State.onStart, h.starts, List.map_append, map_older (h.old_op rfl),
            Option.toList_some, Option.toList_none, List.map_cons, List.map_nil, if_true,
            List.append_nil]
        · intro y hy
          rcases List.mem_append.1 hy with hy | hy
          · exact h.parked y hy
          · cases List.mem_singleton.1 hy
            exact ⟨rfl, rfl, f.1, rfl⟩
        · intro y hy
          refine ⟨?_, nofun⟩
          rcases List.mem_append.1 hy with hy | hy
          · exact (h.older y hy).1
          · cases List.mem_singleton.1 hy
            exact d
        · exact ht.same rfl rfl rfl rfl rfl rfl rfl rfl (Nat.le_refl _) (fun _ => id)
            (.inl rfl) nofun
      · rename_i ha
        have hq : x.creating = false ∧ Quiet s x.op := by
          cases o
          · exact absurd rfl ha
          · exact f
          · exact f
        exact ⟨old, core_finallyArm (x := { x with awaitingMic := false }) hs h.parked ho d rfl
          hq.1 e hq.2 rfl rfl rfl ht⟩
  · exact ⟨old, now, h⟩

theorem Core.found (h : Core s old now) {op : Nat} {y : Start} (hy : s.start? op = some y) :
    y.op = op ∧ (y ∈ old ∨ now = some y) := by
  have h1 := List.find?_some hy
  have h2 := List.mem_of_find?_eq_some hy
  rw [h.starts, List.mem_append] at h2
  refine ⟨by simpa using h1, h2.imp_right fun h => ?_⟩
  cases now with
  | none => cases h
  | some x => rw [List.mem_singleton.1 h]

theorem core_discarded (h : Core s old now) (op : Nat) :
    ∃ now, Core (step s (.discarded op)) old now := by
  simp only [step]
  split
  · rename_i hd
    obtain ⟨y, hy, hd'⟩ := (Option.any_eq_true _ _).1 hd
    clear hd
    have hd : y.stage = .discarding := by simpa using hd'
    obtain ⟨rfl, hm⟩ := h.found hy
    rcases hm with hm | rfl
    · rw [(h.parked _ hm).1] at hd; cases hd
    · refine ⟨none, core_settle.2 ⟨?_, h.parked, fun y hy => ⟨(h.older y hy).1, nofun⟩, ?_, ?_⟩⟩
      · simp only [h.starts, List.filter_append, filter_older (h.old_op rfl)]
        simp
      · have hn := h.now
        show Now _ none s.job
        cases hj : s.job with
        | none => rw [hj] at hn; exact hn.2.2.2.2.2.2
        | some j => rw [hj] at hn; rw [hn.2.1] at hd; cases hd
      · exact h.takes.same rfl rfl rfl rfl rfl rfl rfl rfl (Nat.le_refl _) (fun _ => id)
          (.inl rfl) fun j hj op lane hd => (h.takes.discarded op lane hd).2.2.2 j hj
  · exact ⟨now, h⟩

/-- A take's start is over, once the players are in step. -/
theorem core_resumed (h : Core s old now) {y : Start} (hy : s.start? y.op = some y)
    (hm : y ∈ old) : ∃ old, Core (s.finallyArm y.op) old now := by
  unfold State.finallyArm
  rw [hy]
  dsimp only
  rw [(h.parked y hm).2.2.2]
  refine ⟨old.filter (·.op ≠ y.op), core_settle.2 ⟨?_, fun z hz => h.parked z (List.mem_filter.1 hz).1,
    fun z hz => h.older z (List.mem_filter.1 hz).1, h.now, ?_⟩⟩
  · simp only [h.starts, List.filter_append]
    congr 1
    cases now with
    | none => rfl
    | some x =>
      have := Nat.ne_of_gt ((h.older y hm).2 x rfl)
      simpa using this
  · exact h.takes.same rfl rfl rfl rfl rfl rfl rfl rfl (Nat.le_refl _) (fun _ => id)
      (.inl rfl) fun j hj op lane hd => (h.takes.discarded op lane hd).2.2.2 j hj

theorem Core.resyncing (h : Core s old now) {op : Nat}
    (hr : (s.start? op).any (·.stage = .resyncing) = true) :
    ∃ y, y.op = op ∧ y ∈ old ∧ s.start? op = some y := by
  obtain ⟨y, hy, hr'⟩ := (Option.any_eq_true _ _).1 hr
  clear hr
  have hr : y.stage = .resyncing := by simpa using hr'
  obtain ⟨rfl, hm⟩ := h.found hy
  refine ⟨y, rfl, hm.resolve_right ?_, hy⟩
  rintro rfl
  have hn := h.now
  cases hj : s.job with
  | none => rw [hj] at hn; rw [hn.1] at hr; cases hr
  | some j => rw [hj] at hn; rw [hn.2.1] at hr; cases hr

theorem core_resynced (h : Core s old now) (op : Nat) (ok : Bool) :
    ∃ old, Core (step s (.resynced op ok)) old now := by
  simp only [step]
  split
  · rename_i hr
    obtain ⟨y, rfl, hm, hy⟩ := h.resyncing hr
    split
    · exact core_resumed (core_leave h) hy hm
    · exact core_resumed h hy hm
  · split
    · rename_i hx
      obtain ⟨x, hx, hp⟩ := (Option.any_eq_true _ _).1 hx
      have hp : x.op = op ∧ x.stage = .resyncing := by simpa using hp
      refine ⟨old, core_settle.2 (core_stop h hx rfl rfl rfl rfl rfl rfl rfl rfl rfl
        (.inl ⟨rfl, rfl⟩) ?_ h.takes.song)⟩
      intro t
      simp [State.whereabouts, State.landing, hx, hp.2]
    · exact ⟨old, h⟩

theorem core_step (h : Core s old now) (e : Event) : ∃ old now, Core (step s e) old now := by
  have same {s' : State} (h' : Core s' old now) : ∃ old now, Core s' old now := ⟨_, _, h'⟩
  cases e with
  | record => exact core_record h
  | stop => simp only [step]; split <;> first | exact same h | exact same (core_stopTake h)
  | lost => simp only [step]; split <;> first | exact same h | exact same (core_stopTake h)
  | back =>
    simp only [step]
    split
    · exact same h
    · exact same (core_settle.2 ((core_stopTake h).still _ _ _ _))
  | quitCancel => exact same (core_settle.2 ((core_stopTake h).still _ _ _ _))
  | quitStop =>
    simp only [step]
    split
    · rename_i hs
      have := core_stopTake h
      rw [hs] at this
      exact same (core_settle.2 (this.still _ _ _ _))
    · exact same (core_settle.2 h)
  | dispose => exact same (core_dispose h)
  | edit on =>
    simp only [step]
    split
    · exact same h
    · exact same h
    · exact same (h.still _ _ _ _)
  | granted yes => exact same (core_granted h yes)
  | sounds yes => exact same (core_sounds h yes)
  | setUp selected => exact ⟨old, core_setUp h selected⟩
  | started => exact core_started h
  | created ok => exact ⟨old, core_created h ok⟩
  | discarded op => exact ⟨old, core_discarded h op⟩
  | resynced op ok => obtain ⟨old, h⟩ := core_resynced h op ok; exact ⟨old, now, h⟩
  | placed => exact same (core_placed h)
  | retry => exact same (core_retry h)
  | read r there => exact same (core_read h r there)
  | saved ok kept there => exact same (core_saved h ok kept there)

end

theorem Reachable.core {s : State} (h : Reachable s) : ∃ old now, Core s old now := by
  induction h with
  | fresh =>
    refine ⟨[], none, rfl, nofun, nofun, ⟨rfl, rfl⟩, ?_⟩
    constructor <;> simp [Vocara.Recording.fresh, State.whereabouts, State.landing]
  | step _ e ih => obtain ⟨_, _, ih⟩ := ih; exact core_step ih e

/-! ## The lane of a take is chosen once -/

structure Fixed (s : State) : Prop where
  once : (s.aims.map (·.1)).Nodup
  before : ∀ p ∈ s.aims, p.1 < s.nextOp
  notYet : ∀ j, s.job = some j → j.phase = .asking ∨ j.phase = .setup → ∀ p ∈ s.aims, p.1 ≠ j.op

/-- What the end of a start or a stop leaves as it is. -/
structure Same (s s' : State) : Prop where
  aims : s'.aims = s.aims
  nextOp : s'.nextOp = s.nextOp
  job : s'.job = s.job
  records : s'.records = s.records
  recorded : s'.recorded = s.recorded
  song : s'.song = s.song
  left : s'.left = s.left
  dropped : s'.dropped = s.dropped
  editing : s'.editing = s.editing
  disposed : s'.disposed = s.disposed

theorem same_finallyArm (s : State) (op : Nat) : Same s (s.finallyArm op) := by
  unfold State.finallyArm
  split
  · constructor <;> rfl
  · split <;> constructor <;> rfl

theorem same_endFinalize (s : State) (x : Stop) : Same s (s.endFinalize x) := by
  unfold State.endFinalize; split <;> constructor <;> rfl

theorem Fixed.same {s s' : State} (h : Fixed s) (h1 : s'.aims = s.aims)
    (h2 : s.nextOp ≤ s'.nextOp)
    (h3 : ∀ j', s'.job = some j' → j'.phase = .asking ∨ j'.phase = .setup →
      j'.op = s.nextOp ∨ ∃ j, s.job = some j ∧ j.op = j'.op ∧ (j.phase = .asking ∨ j.phase = .setup)) :
    Fixed s' := by
  refine ⟨h1 ▸ h.once, fun p hp => Nat.lt_of_lt_of_le (h.before p (h1 ▸ hp)) h2, ?_⟩
  intro j hj hp p hm
  rw [h1] at hm
  rcases h3 j hj hp with e | ⟨j', hj', e, hp'⟩
  · rw [e]; exact Nat.ne_of_lt (h.before p hm)
  · rw [← e]; exact h.notYet j' hj' hp' p hm

theorem Same.fixed {s s' : State} (h : Same s s') (hf : Fixed s) : Fixed s' :=
  hf.same h.aims (Nat.le_of_eq h.nextOp.symm) fun j hj hp => .inr ⟨j, h.job ▸ hj, rfl, hp⟩

theorem fixed_stopTake {s : State} (h : Fixed s) : Fixed s.stopTake.1 := by
  unfold State.stopTake
  split
  · exact h.same rfl (Nat.le_succ _) fun j hj hp => .inr ⟨j, hj, rfl, hp⟩
  · split
    · refine h.same rfl (Nat.le_refl _) fun j hj hp => .inr ?_
      obtain ⟨j', hj', rfl⟩ := Option.map_eq_some_iff.1 hj
      exact ⟨j', hj', rfl, hp⟩
    · exact h

theorem fixed_finishSetup {s : State} (h : Fixed s) {op : Nat} {c : Bool}
    (hj : s.job = some { op, phase := .setup, cancelled := c }) (hop : op < s.nextOp)
    (lane : Lane) (f g : Start → Start) :
    Fixed (((s.onStart op f).onStart op g).finishSetup op lane) := by
  have hn := h.notYet _ hj (.inr rfl)
  refine ⟨?_, ?_, ?_⟩
  · show (op :: s.aims.map (·.1)).Nodup
    refine List.nodup_cons.2 ⟨?_, h.once⟩
    intro hm
    obtain ⟨p, hp, e⟩ := List.mem_map.1 hm
    exact hn p hp e
  · intro p hp
    rcases List.mem_cons.1 hp with rfl | hp
    · exact hop
    · exact h.before p hp
  · intro j hj' hp
    obtain ⟨j', _, rfl⟩ := Option.map_eq_some_iff.1 hj'
    rcases hp with hp | hp <;> cases hp

theorem fixed_step {s : State} {old : List Start} {now : Option Start} (hc : Core s old now)
    (h : Fixed s) (e : Event) : Fixed (step s e) := by
  have none {s' : State} (h1 : s'.aims = s.aims) (h2 : s'.nextOp = s.nextOp)
      (h3 : ∀ j, s'.job = some j → j.phase ≠ .asking ∧ j.phase ≠ .setup) : Fixed s' :=
    h.same h1 (Nat.le_of_eq h2.symm) fun j hj hp =>
      hp.elim (absurd · (h3 j hj).1) (absurd · (h3 j hj).2)
  have as {s' : State} (h1 : s'.aims = s.aims) (h2 : s'.nextOp = s.nextOp)
      (h3 : s'.job = s.job) : Fixed s' :=
    h.same h1 (Nat.le_of_eq h2.symm) fun j hj hp => .inr ⟨j, h3 ▸ hj, rfl, hp⟩
  have op {o c} (hj : s.job = some { op := o, phase := .setup, cancelled := c }) :
      o < s.nextOp := by
    have hn := hc.now
    rw [hj] at hn
    cases now with
    | none => exact hn.elim
    | some x => obtain ⟨rfl, _, _, hn, _⟩ := hn; exact hn
  cases e with
  | record =>
    simp only [step]
    split
    · exact h
    · exact h.same rfl (Nat.le_succ _) fun j hj _ => .inl (by cases hj; rfl)
  | stop => simp only [step]; split <;> first | exact h | exact fixed_stopTake h
  | lost => simp only [step]; split <;> first | exact h | exact fixed_stopTake h
  | back =>
    simp only [step]
    split
    · exact h
    · have := fixed_stopTake h; exact ⟨this.1, this.2, this.3⟩
  | quitCancel => have := fixed_stopTake h; exact ⟨this.1, this.2, this.3⟩
  | quitStop =>
    simp only [step]
    split
    · rename_i hs
      have := fixed_stopTake h; rw [hs] at this; exact ⟨this.1, this.2, this.3⟩
    · exact as rfl rfl rfl
  | dispose =>
    refine h.same rfl (Nat.le_refl _) fun j hj hp => .inr ?_
    obtain ⟨j', hj', rfl⟩ := Option.map_eq_some_iff.1 hj
    exact ⟨j', hj', rfl, hp⟩
  | edit on => simp only [step]; split <;> first | exact h | exact as rfl rfl rfl
  | granted yes =>
    simp only [step]
    split
    · rename_i o c hj
      refine h.same rfl (Nat.le_refl _) fun j hj' _ => .inr ⟨_, hj, ?_, .inl rfl⟩
      cases hj'; rfl
    · exact h
  | sounds yes =>
    simp only [step]
    split
    · split
      · exact none rfl rfl (by rintro j ⟨⟩; simp)
      · split <;> exact none rfl rfl (by rintro j ⟨⟩; simp)
    · exact h
  | setUp selected =>
    simp only [step]
    split
    · rename_i o c hj
      split
      · exact h
      · split
        · have := fixed_finishSetup h hj (op hj) ‹_› ({ · with setUp := true }) id
          exact ⟨this.1, this.2, this.3⟩
        · exact as rfl rfl rfl
    · exact h
  | created ok =>
    simp only [step]
    split
    · exact h
    · rename_i y hy
      obtain ⟨rfl, _, c, hj⟩ := hc.creating hy
      split
      · exact fixed_finishSetup h hj (op hj) _ _ _
      · refine none rfl rfl fun j hj => ?_
        obtain ⟨j', _, rfl⟩ := Option.map_eq_some_iff.1 hj
        simp
  | started =>
    simp only [step]
    split
    · split
      · exact none rfl rfl nofun
      · exact (same_finallyArm _ _).fixed (none rfl rfl nofun)
    · exact h
  | discarded op => simp only [step]; split <;> first | exact h | exact as rfl rfl rfl
  | resynced op ok =>
    simp only [step]
    split
    · split
      · exact (same_finallyArm _ _).fixed (as rfl rfl rfl)
      · exact (same_finallyArm _ _).fixed h
    · split <;> first | exact h | exact as rfl rfl rfl
  | placed => simp only [step]; split <;> (try split) <;> first | exact h | exact as rfl rfl rfl
  | retry => simp only [step]; split <;> (try split) <;> first | exact h | exact as rfl rfl rfl
  | read r there =>
    simp only [step]
    split
    · split
      · split <;> first | exact as rfl rfl rfl |
          exact (same_endFinalize _ _).fixed (as rfl rfl rfl)
      · exact h
    · exact h
  | saved ok kept there =>
    have verdict (x : Stop) (l : Bool) : Fixed (s.verdict x l) :=
      (same_endFinalize _ _).fixed (as rfl rfl rfl)
    simp only [step]
    split
    · split
      · split <;> first | exact verdict _ _ | exact as rfl rfl rfl
      · split <;> first | exact verdict _ _ | exact as rfl rfl rfl
      · exact verdict _ _
      · exact h
    · exact h

theorem Reachable.fixed {s : State} (h : Reachable s) : Fixed s := by
  induction h with
  | fresh => exact ⟨List.nodup_nil, nofun, nofun⟩
  | step h e ih => obtain ⟨_, _, hc⟩ := h.core; exact fixed_step hc ih e

/-! ## What is once somewhere stays -/

/-- Takes are only ever added to the song, to the files left, to those
deleted. -/
structure Grows (s s' : State) : Prop where
  recorded : s.recorded <:+ s'.recorded
  aims : s.aims <:+ s'.aims
  song : s.song <:+ s'.song
  left : s.left <:+ s'.left
  dropped : s.dropped <:+ s'.dropped

theorem Same.grows {s s' : State} (h : Same s s') : Grows s s' :=
  ⟨h.recorded ▸ List.suffix_refl _, h.aims ▸ List.suffix_refl _, h.song ▸ List.suffix_refl _,
    h.left ▸ List.suffix_refl _, h.dropped ▸ List.suffix_refl _⟩

theorem Grows.trans {a b c : State} (h : Grows a b) (h' : Grows b c) : Grows a c :=
  ⟨h.1.trans h'.1, h.2.trans h'.2, h.3.trans h'.3, h.4.trans h'.4, h.5.trans h'.5⟩

theorem grows_stopTake (s : State) : Grows s s.stopTake.1 := by
  unfold State.stopTake
  split
  · constructor <;> exact List.suffix_refl _
  · split <;> constructor <;> exact List.suffix_refl _

theorem grows_verdict (s : State) (x : Stop) (landed : Bool) : Grows s (s.verdict x landed) := by
  refine Grows.trans ?_ (same_endFinalize _ _).grows
  cases landed <;> constructor <;> first | exact List.suffix_refl _ | exact List.suffix_cons ..

theorem grows_step (s : State) (e : Event) : Grows s (step s e) := by
  have still {s' : State} (h1 : s'.recorded = s.recorded) (h2 : s'.aims = s.aims)
      (h3 : s'.song = s.song) (h4 : s'.left = s.left) (h5 : s'.dropped = s.dropped) :
      Grows s s' :=
    ⟨h1 ▸ List.suffix_refl _, h2 ▸ List.suffix_refl _, h3 ▸ List.suffix_refl _,
      h4 ▸ List.suffix_refl _, h5 ▸ List.suffix_refl _⟩
  have stopped := grows_stopTake s
  cases e with
  | record | edit | granted =>
    simp only [step]; split <;> exact still rfl rfl rfl rfl rfl
  | stop | lost =>
    simp only [step]; split <;> first | exact stopped | exact still rfl rfl rfl rfl rfl
  | back =>
    simp only [step]
    split
    · exact still rfl rfl rfl rfl rfl
    · exact ⟨stopped.1, stopped.2, stopped.3, stopped.4, stopped.5⟩
  | quitCancel => exact ⟨stopped.1, stopped.2, stopped.3, stopped.4, stopped.5⟩
  | quitStop =>
    simp only [step]
    split
    · rename_i hs
      rw [hs] at stopped; exact ⟨stopped.1, stopped.2, stopped.3, stopped.4, stopped.5⟩
    · exact still rfl rfl rfl rfl rfl
  | dispose =>
    exact ⟨List.suffix_refl _, List.suffix_refl _, List.suffix_refl _, List.suffix_append ..,
      List.suffix_refl _⟩
  | sounds yes =>
    simp only [step]
    split
    · split
      · exact still rfl rfl rfl rfl rfl
      · split
        · exact ⟨List.suffix_cons .., List.suffix_refl _, List.suffix_refl _, List.suffix_refl _,
            List.suffix_refl _⟩
        · exact still rfl rfl rfl rfl rfl
    · exact still rfl rfl rfl rfl rfl
  | setUp selected =>
    simp only [step]
    split
    · split
      · exact still rfl rfl rfl rfl rfl
      · split
        · exact ⟨List.suffix_refl _, List.suffix_cons .., List.suffix_refl _, List.suffix_refl _,
            List.suffix_refl _⟩
        · exact still rfl rfl rfl rfl rfl
    · exact still rfl rfl rfl rfl rfl
  | created ok =>
    simp only [step]
    split
    · exact still rfl rfl rfl rfl rfl
    · split
      · exact ⟨List.suffix_refl _, List.suffix_cons .., List.suffix_refl _, List.suffix_refl _,
          List.suffix_refl _⟩
      · exact still rfl rfl rfl rfl rfl
  | started =>
    simp only [step]
    split
    · split
      · exact still rfl rfl rfl rfl rfl
      · refine Grows.trans ?_ (same_finallyArm _ _).grows
        exact still rfl rfl rfl rfl rfl
    · exact still rfl rfl rfl rfl rfl
  | discarded op => simp only [step]; split <;> exact still rfl rfl rfl rfl rfl
  | resynced op ok =>
    simp only [step]
    split
    · split
      · refine Grows.trans ?_ (same_finallyArm _ _).grows
        exact ⟨List.suffix_refl _, List.suffix_refl _, List.suffix_refl _,
          List.suffix_append .., List.suffix_refl _⟩
      · exact (same_finallyArm _ _).grows
    · split <;> exact still rfl rfl rfl rfl rfl
  | placed | retry =>
    simp only [step]; split <;> (try split) <;> exact still rfl rfl rfl rfl rfl
  | read r there =>
    simp only [step]
    split
    · split
      · split
        · exact still rfl rfl rfl rfl rfl
        · exact still rfl rfl rfl rfl rfl
        · refine Grows.trans ?_ (same_endFinalize _ _).grows
          exact ⟨List.suffix_refl _, List.suffix_refl _, List.suffix_refl _,
            List.suffix_refl _, List.suffix_cons ..⟩
        all_goals
          refine Grows.trans ?_ (same_endFinalize _ _).grows
          exact ⟨List.suffix_refl _, List.suffix_refl _, List.suffix_refl _,
            List.suffix_cons .., List.suffix_refl _⟩
      · exact still rfl rfl rfl rfl rfl
    · exact still rfl rfl rfl rfl rfl
  | saved ok kept there =>
    simp only [step]
    split
    · split
      · split <;> first | exact grows_verdict _ _ _ | exact still rfl rfl rfl rfl rfl
      · split <;> first | exact grows_verdict _ _ _ | exact still rfl rfl rfl rfl rfl
      · exact grows_verdict _ _ _
      · exact still rfl rfl rfl rfl rfl
    · exact still rfl rfl rfl rfl rfl

/-! ## Who waits, waits for something -/

/-- What waiter [w] waits for still runs. -/
def Waiting (s : State) : Waiter → Prop
  | .quitStop stop => s.stopRuns (some stop) = true
  | .quitCancel stop _ thenStart =>
    s.stopRuns stop = true ∨ ∃ wait, thenStart = some wait ∧ s.startRuns wait = true
  | .leave stop start => s.stopRuns stop = true ∨ s.startRuns start = true

def leavers (w : List Waiter) : Nat := (w.filter Waiter.isLeave).length

structure Waits (s : State) : Prop where
  each : ∀ w ∈ s.waiters, Waiting s w
  one : leavers s.waiters = s.leaving.toNat

theorem Waiting.mono {s s' : State} (h1 : ∀ op, s.stopRuns op = true → s'.stopRuns op = true)
    (h2 : ∀ op, s.startRuns op = true → s'.startRuns op = true) {w : Waiter}
    (h : Waiting s w) : Waiting s' w := by
  cases w with
  | quitStop stop => exact h1 _ h
  | leave stop start => exact h.imp (h1 _) (h2 _)
  | quitCancel stop start thenStart =>
    exact h.imp (h1 _) fun ⟨wait, e, h⟩ => ⟨wait, e, h2 _ h⟩

theorem look_waits {s : State} {w w' : Waiter} (h : w.look s = some w') :
    Waiting s w' ∧ w'.isLeave = w.isLeave := by
  cases w with
  | quitStop stop =>
    simp only [Waiter.look] at h
    split at h
    · rename_i hr; cases h; exact ⟨hr, rfl⟩
    · cases h
  | leave stop start =>
    simp only [Waiter.look] at h
    split at h
    · rename_i hr; cases h; exact ⟨by simpa using hr, rfl⟩
    · cases h
  | quitCancel stop start thenStart =>
    simp only [Waiter.look] at h
    split at h
    · rename_i hr; cases h; exact ⟨.inl hr, rfl⟩
    · split at h
      · rename_i hr; cases h; exact ⟨.inr ⟨_, rfl, hr⟩, rfl⟩
      · cases h

/-- A Back either waits on or leaves. -/
theorem leavers_look (s : State) (w : List Waiter) :
    leavers (w.filterMap (Waiter.look s)) +
      (w.filter fun w => (w.look s).isNone && w.isLeave).length = leavers w := by
  induction w with
  | nil => rfl
  | cons w ws ih =>
    simp only [leavers] at *
    cases hl : w.look s with
    | none =>
      cases hw : w.isLeave <;> simp [List.filterMap_cons, hl, hw] <;> omega
    | some w' =>
      have := (look_waits hl).2
      cases hw : w.isLeave <;> rw [hw] at this <;>
        simp [List.filterMap_cons, hl, hw, this] <;> omega

theorem waits_settle {s : State} (h : leavers s.waiters = s.leaving.toNat) : Waits s.settle := by
  constructor
  · intro w hw
    obtain ⟨w', _, hl⟩ := List.mem_filterMap.1 hw
    exact (look_waits hl).1
  · have hl := leavers_look s s.waiters
    rw [h] at hl
    simp only [State.settle]
    generalize (s.waiters.filter fun w => (w.look s).isNone && w.isLeave) = gone at *
    cases gone <;> cases hq : s.leaving <;> simp [hq] at * <;> omega

theorem Waits.still {s s' : State} (h : Waits s) (h1 : s'.waiters = s.waiters)
    (h2 : s'.leaving = s.leaving) (h3 : ∀ op, s.stopRuns op = true → s'.stopRuns op = true)
    (h4 : ∀ op, s.startRuns op = true → s'.startRuns op = true) : Waits s' := by
  constructor
  · rw [h1]; exact fun w hw => (h.each w hw).mono h3 h4
  · rw [h1, h2]; exact h.one

theorem startRuns_mem {s : State} {op : Option Nat} :
    s.startRuns op = true ↔ ∃ n, op = some n ∧ ∃ x ∈ s.starts, x.op = n := by
  cases op with
  | none => simp [State.startRuns]
  | some n => simp [State.startRuns, State.start?]

theorem startRuns_onStart (s : State) (n : Nat) (f : Start → Start) (hf : ∀ x, (f x).op = x.op)
    (op : Option Nat) (h : s.startRuns op = true) : (s.onStart n f).startRuns op = true := by
  obtain ⟨m, rfl, x, hx, e⟩ := startRuns_mem.1 h
  refine startRuns_mem.2 ⟨m, rfl, if x.op = n then f x else x, List.mem_map_of_mem hx, ?_⟩
  split
  · rw [hf, e]
  · exact e

theorem waits_finallyArm {s : State} (h : Waits s) (op : Nat) : Waits (s.finallyArm op) := by
  unfold State.finallyArm
  split
  · exact h
  · split
    · exact h.still rfl rfl (fun _ => id) (startRuns_onStart _ _ _ fun _ => rfl)
    · exact waits_settle h.one

theorem waits_stopTo {s : State} (h : Waits s) {x y : Stop} (hx : s.stop = some x)
    (hy : y.op = x.op) (s' : State) (h1 : s'.waiters = s.waiters) (h2 : s'.leaving = s.leaving)
    (h3 : s'.stop = some y) (h4 : s'.starts = s.starts) : Waits s' := by
  refine h.still h1 h2 (fun op => ?_) (fun op => ?_)
  · cases op <;> simp [State.stopRuns, hx, h3, hy]
  · cases op <;> simp [State.startRuns, State.start?, h4]

theorem waits_endFinalize {s : State} (h : Waits s) {x y : Stop} (hx : s.stop = some x)
    (hy : y.op = x.op) : Waits (s.endFinalize y) := by
  unfold State.endFinalize
  split
  · exact waits_stopTo h hx (y := { y with stage := .resyncing }) hy _ rfl rfl rfl rfl
  · exact waits_settle h.one

theorem waits_stopTake {s : State} {old : List Start} {now : Option Start} (hc : Core s old now)
    (h : Waits s) : Waits s.stopTake.1 := by
  unfold State.stopTake
  split
  · rename_i t ht
    refine h.still rfl rfl (fun op => ?_) fun _ => id
    cases op <;> simp [State.stopRuns, hc.no_stop ht]
  · split
    · exact h.still rfl rfl (fun _ => id) fun _ => id
    · exact h

theorem leavers_append (a b : List Waiter) : leavers (a ++ b) = leavers a + leavers b := by
  simp [leavers]

theorem waits_step {s : State} {old : List Start} {now : Option Start} (hc : Core s old now)
    (h : Waits s) (e : Event) : Waits (step s e) := by
  have still {s' : State} (h1 : s'.waiters = s.waiters) (h2 : s'.leaving = s.leaving)
      (h3 : s'.stop = s.stop) (h4 : s'.starts = s.starts) : Waits s' :=
    h.still h1 h2 (fun op => by cases op <;> simp [State.stopRuns, h3])
      (fun op => by cases op <;> simp [State.startRuns, State.start?, h4])
  have stopped := waits_stopTake hc h
  cases e with
  | record =>
    simp only [step]
    split
    · exact h
    · refine h.still rfl rfl (fun _ => id) fun op ho => ?_
      obtain ⟨n, rfl, x, hx, e⟩ := startRuns_mem.1 ho
      exact startRuns_mem.2 ⟨n, rfl, x, List.mem_append_left _ hx, e⟩
  | stop | lost => simp only [step]; split <;> first | exact h | exact stopped
  | back =>
    simp only [step]
    split
    · exact h
    · rename_i hl
      apply waits_settle
      have hl : s.leaving = false := by simp at hl; exact hl.2
      have h1 := stopped.one
      have h2 : s.stopTake.1.leaving = s.leaving := by
        unfold State.stopTake; split <;> (try split) <;> rfl
      rw [h2, hl] at h1
      simp only [leavers_append, h1]
      rfl
  | quitCancel =>
    apply waits_settle
    show leavers (s.stopTake.1.waiters ++ [_]) = s.stopTake.1.leaving.toNat
    rw [leavers_append, stopped.one]
    rfl
  | quitStop =>
    simp only [step]
    split
    · rename_i hs
      rw [hs] at stopped
      apply waits_settle
      simp only [leavers_append, stopped.one]
      rfl
    · exact waits_settle h.one
  | dispose => exact still rfl rfl rfl rfl
  | edit | granted => simp only [step]; split <;> exact still rfl rfl rfl rfl
  | sounds yes =>
    simp only [step]; split <;> (try split) <;> (try split) <;> exact still rfl rfl rfl rfl
  | setUp selected =>
    simp only [step]
    split
    · split
      · exact h
      · split
        · exact h.still rfl rfl (fun _ => id) (startRuns_onStart _ _ _ (by intro _; rfl))
        · exact h.still rfl rfl (fun _ => id) fun op ho =>
            startRuns_onStart _ _ _ (by intro _; rfl) _ (startRuns_onStart _ _ _ (by intro _; rfl) _ ho)
    · exact h
  | created ok =>
    simp only [step]
    split
    · exact h
    · split
      · exact h.still rfl rfl (fun _ => id) fun op ho =>
          startRuns_onStart _ _ _ (by intro _; rfl) _ (startRuns_onStart _ _ _ (by intro _; rfl) _ ho)
      · exact h.still rfl rfl (fun _ => id) (startRuns_onStart _ _ _ (by intro _; rfl))
  | started =>
    simp only [step]
    split
    · split
      · exact h.still rfl rfl (fun _ => id) fun op ho =>
          startRuns_onStart _ _ _ (by intro _; rfl) _ (startRuns_onStart _ _ _ (by intro _; rfl) _ ho)
      · apply waits_finallyArm
        exact h.still rfl rfl (fun _ => id) (startRuns_onStart _ _ _ (by intro _; rfl))
    · exact h
  | discarded op => simp only [step]; split <;> first | exact h | exact waits_settle h.one
  | resynced op ok =>
    simp only [step]
    split
    · split
      · refine waits_finallyArm ?_ _
        exact still rfl rfl rfl rfl
      · exact waits_finallyArm h _
    · split <;> first | exact h | exact waits_settle h.one
  | placed | retry =>
    simp only [step]
    split
    · rename_i x hx
      split
      · exact waits_stopTo h hx (y := _) (by rfl) _ rfl rfl rfl rfl
      · exact h
    · exact h
  | read r there =>
    simp only [step]
    split
    · rename_i x hx
      split
      · split
        · exact waits_stopTo h hx (y := _) (by rfl) _ rfl rfl rfl rfl
        · exact waits_stopTo h hx (y := _) (by rfl) _ rfl rfl rfl rfl
        all_goals
          refine waits_endFinalize ?_ (by exact hx) rfl
          exact still rfl rfl rfl rfl
      · exact h
    · exact h
  | saved ok kept there =>
    simp only [step]
    split
    · rename_i x hx
      have verdict (l : Bool) : Waits (s.verdict x l) := by
        refine waits_endFinalize (x := x) ?_ (by exact hx) rfl
        exact still rfl rfl rfl rfl
      have again (k : Bool) (a : Attempt) :
          Waits { s with stop := some (x.again k there a) } :=
        waits_stopTo h hx (y := x.again k there a) rfl _ rfl rfl rfl rfl
      split
      · split <;> first | exact verdict _ | exact again _ _
      · split <;> first | exact verdict _ | exact again _ _
      · exact verdict _
      · exact h
    · exact h

theorem Reachable.waits {s : State} (h : Reachable s) : Waits s := by
  induction h with
  | fresh => exact ⟨nofun, rfl⟩
  | step h e ih => obtain ⟨_, _, hc⟩ := h.core; exact waits_step hc ih e

/-! ## A Back or a quit waits for the take that it ended -/

def Waiter.stopOp : Waiter → Option Nat
  | .leave stop _ => stop
  | .quitCancel stop _ _ => stop
  | .quitStop stop => some stop

/-- While stop [n] lands its take, somebody waits for it. -/
structure Awaited (n : Nat) (s : State) : Prop where
  before : n < s.nextOp
  waits : s.stopRuns (some n) = true → ∃ w ∈ s.waiters, w.stopOp = some n

theorem Awaited.still {n : Nat} {s s' : State} (h : Awaited n s) (h1 : s.nextOp ≤ s'.nextOp)
    (h2 : ∀ w ∈ s.waiters, w ∈ s'.waiters)
    (h3 : s'.stopRuns (some n) = true → s.stopRuns (some n) = true) : Awaited n s' :=
  ⟨Nat.lt_of_lt_of_le h.before h1, fun hr =>
    let ⟨w, hw, e⟩ := h.waits (h3 hr); ⟨w, h2 w hw, e⟩⟩

theorem awaited_settle {n : Nat} {s : State} (h : Awaited n s) : Awaited n s.settle := by
  refine ⟨h.before, fun hr => ?_⟩
  have hr : s.stopRuns (some n) = true := hr
  obtain ⟨w, hw, e⟩ := h.waits hr
  have : ∃ w', w.look s = some w' ∧ w'.stopOp = some n := by
    cases w with
    | leave stop start =>
      have e : stop = some n := e
      subst e
      exact ⟨_, by simp only [Waiter.look, hr, Bool.true_or, if_true]; rfl, rfl⟩
    | quitCancel stop start thenStart =>
      have e : stop = some n := e
      subst e
      exact ⟨_, by simp only [Waiter.look, hr, if_true]; rfl, rfl⟩
    | quitStop stop =>
      have e : some stop = some n := e
      cases e
      exact ⟨_, by simp only [Waiter.look, hr, if_true]; rfl, rfl⟩
  obtain ⟨w', hl, e⟩ := this
  exact ⟨w', List.mem_filterMap.2 ⟨w, hw, hl⟩, e⟩

theorem awaited_finallyArm {n : Nat} {s : State} (h : Awaited n s) (op : Nat) :
    Awaited n (s.finallyArm op) := by
  unfold State.finallyArm
  split
  · exact h
  · split
    · exact h.still (Nat.le_refl _) (fun _ => id) id
    · refine awaited_settle ?_
      exact h.still (Nat.le_refl _) (fun _ => id) id

theorem awaited_stopTo {n : Nat} {s s' : State} (h : Awaited n s) {x y : Stop}
    (hx : s.stop = some x) (hy : y.op = x.op) (h1 : s'.nextOp = s.nextOp)
    (h2 : s'.waiters = s.waiters) (h3 : s'.stop = some y) : Awaited n s' :=
  h.still (Nat.le_of_eq h1.symm) (fun _ hw => h2 ▸ hw) (by simp [State.stopRuns, hx, h3, hy])

theorem awaited_endFinalize {n : Nat} {s : State} (h : Awaited n s) {x y : Stop}
    (hx : s.stop = some x) (hy : y.op = x.op) : Awaited n (s.endFinalize y) := by
  unfold State.endFinalize
  split
  · exact awaited_stopTo h hx (y := { y with stage := .resyncing }) hy rfl rfl rfl
  · refine awaited_settle ?_
    exact h.still (Nat.le_refl _) (fun _ => id) (by simp [State.stopRuns])

theorem awaited_stopTake {n : Nat} {s : State} (h : Awaited n s) : Awaited n s.stopTake.1 := by
  unfold State.stopTake
  split
  · refine h.still (Nat.le_succ _) (fun _ => id) ?_
    simp [State.stopRuns, Ne.symm (Nat.ne_of_lt h.before)]
  · split
    · exact h.still (Nat.le_refl _) (fun _ => id) id
    · exact h

theorem awaited_step {n : Nat} {s : State} (h : Awaited n s) (e : Event) :
    Awaited n (step s e) := by
  have still {s' : State} (h1 : s'.nextOp = s.nextOp) (h2 : s'.waiters = s.waiters)
      (h3 : s'.stop = s.stop) : Awaited n s' :=
    h.still (Nat.le_of_eq h1.symm) (fun _ hw => h2 ▸ hw) (by simp [State.stopRuns, h3])
  have stopped := awaited_stopTake h
  have joined {s' : State} (h' : Awaited n s') (l : Bool) (w : Waiter) :
      Awaited n { s' with leaving := l, waiters := s'.waiters ++ [w] } :=
    h'.still (Nat.le_refl _) (fun _ hw => List.mem_append_left _ hw) id
  cases e with
  | record =>
    simp only [step]
    split
    · exact h
    · exact h.still (Nat.le_succ _) (fun _ => id) id
  | stop | lost => simp only [step]; split <;> first | exact h | exact stopped
  | back =>
    simp only [step]
    split
    · exact h
    · exact awaited_settle (joined stopped _ _)
  | quitCancel => exact awaited_settle (joined stopped _ _)
  | quitStop =>
    simp only [step]
    split
    · rename_i hs
      rw [hs] at stopped
      exact awaited_settle (joined stopped _ _)
    · exact awaited_settle h
  | dispose => exact still rfl rfl rfl
  | edit | granted => simp only [step]; split <;> exact still rfl rfl rfl
  | sounds | setUp | created =>
    simp only [step]; split <;> (try split) <;> (try split) <;> exact still rfl rfl rfl
  | started =>
    simp only [step]
    split
    · split
      · exact still rfl rfl rfl
      · refine awaited_finallyArm ?_ _
        exact still rfl rfl rfl
    · exact h
  | discarded op =>
    simp only [step]
    split
    · refine awaited_settle ?_
      exact still rfl rfl rfl
    · exact h
  | resynced op ok =>
    simp only [step]
    split
    · split
      · refine awaited_finallyArm ?_ _
        exact still rfl rfl rfl
      · exact awaited_finallyArm h _
    · split
      · refine awaited_settle ?_
        exact h.still (Nat.le_refl _) (fun _ => id) (by simp [State.stopRuns])
      · exact h
  | placed | retry =>
    simp only [step]
    split
    · rename_i x hx
      split
      · exact awaited_stopTo h hx (y := _) (by rfl) rfl rfl rfl
      · exact h
    · exact h
  | read r there =>
    simp only [step]
    split
    · rename_i x hx
      split
      · split
        · exact awaited_stopTo h hx (y := _) (by rfl) rfl rfl rfl
        · exact awaited_stopTo h hx (y := _) (by rfl) rfl rfl rfl
        all_goals
          refine awaited_endFinalize ?_ (by exact hx) rfl
          exact still rfl rfl rfl
      · exact h
    · exact h
  | saved ok kept there =>
    simp only [step]
    split
    · rename_i x hx
      have verdict (l : Bool) : Awaited n (s.verdict x l) := by
        refine awaited_endFinalize (x := x) ?_ (by exact hx) rfl
        exact still rfl rfl rfl
      have again (k : Bool) (a : Attempt) :
          Awaited n { s with stop := some (x.again k there a) } :=
        awaited_stopTo h hx (y := x.again k there a) rfl rfl rfl rfl
      split
      · split <;> first | exact verdict _ | exact again _ _
      · split <;> first | exact verdict _ | exact again _ _
      · exact verdict _
      · exact h
    · exact h

/-- A stop keeps its take, and no take records twice. -/
structure Near (s s' : State) : Prop where
  stop : ∀ x', s'.stop = some x' →
    (∃ x, s.stop = some x ∧ x'.op = x.op ∧ x'.take = x.take) ∨
      (s.records = some x'.take ∧ x'.op = s.nextOp)
  records : ∀ t, s'.records = some t → s.records = some t ∨ t ∉ s.recorded

theorem Near.still {s s' : State} (h1 : s'.stop = s.stop ∨ s'.stop = none)
    (h2 : s'.records = s.records ∨ s'.records = none) : Near s s' := by
  constructor
  · intro x hx
    rcases h1 with h | h <;> rw [h] at hx
    · exact .inl ⟨x, hx, rfl, rfl⟩
    · cases hx
  · intro t ht
    rcases h2 with h | h <;> rw [h] at ht
    · exact .inl ht
    · cases ht

theorem Near.stopTo {s s' : State} {x y : Stop} (hx : s.stop = some x) (h1 : s'.stop = some y)
    (h2 : y.op = x.op) (h3 : y.take = x.take) (h4 : s'.records = s.records) : Near s s' := by
  refine ⟨fun x' hx' => .inl ⟨x, hx, ?_⟩, fun t ht => .inl (h4 ▸ ht)⟩
  rw [h1] at hx'; cases hx'; exact ⟨h2, h3⟩

theorem stop_finallyArm (s : State) (op : Nat) : (s.finallyArm op).stop = s.stop := by
  unfold State.finallyArm; split <;> (try split) <;> rfl

theorem near_endFinalize {s s' : State} {x y : Stop} (hx : s.stop = some x) (h2 : y.op = x.op)
    (h3 : y.take = x.take) (h4 : s'.records = s.records) : Near s (s'.endFinalize y) := by
  unfold State.endFinalize
  split
  · exact .stopTo hx (y := { y with stage := .resyncing }) rfl h2 h3 h4
  · exact .still (.inr rfl) (.inl h4)

theorem near_stopTake (s : State) : Near s s.stopTake.1 := by
  unfold State.stopTake
  split
  · rename_i t ht
    refine ⟨?_, nofun⟩
    rintro x ⟨⟩
    exact .inr ⟨ht, rfl⟩
  · split <;> exact .still (.inl rfl) (.inl rfl)

theorem near_step {s : State} {old : List Start} {now : Option Start} (hc : Core s old now)
    (e : Event) : Near s (step s e) := by
  have stopped := near_stopTake s
  have on {s'' : State} (h : Near s s'') {s' : State} (h1 : s'.stop = s''.stop)
      (h2 : s'.records = s''.records) : Near s s' :=
    ⟨fun x hx => h.stop x (h1 ▸ hx), fun t ht => h.records t (h2 ▸ ht)⟩
  have arm {s' : State} (op : Nat) (h : Near s s') : Near s (s'.finallyArm op) :=
    on h (stop_finallyArm _ _) (same_finallyArm _ _).records
  cases e with
  | record | edit | granted | discarded =>
    simp only [step]; split <;> exact .still (.inl rfl) (.inl rfl)
  | stop | lost =>
    simp only [step]; split <;> first | exact stopped | exact .still (.inl rfl) (.inl rfl)
  | back =>
    simp only [step]
    split
    · exact .still (.inl rfl) (.inl rfl)
    · exact on stopped rfl rfl
  | quitCancel => exact on stopped rfl rfl
  | quitStop =>
    simp only [step]
    split
    · rename_i hs
      rw [hs] at stopped; exact on stopped rfl rfl
    · exact .still (.inl rfl) (.inl rfl)
  | dispose => exact .still (.inl rfl) (.inr rfl)
  | sounds yes =>
    simp only [step]
    split
    · rename_i op c hj
      split
      · exact .still (.inl rfl) (.inl rfl)
      · split
        · refine ⟨fun x hx => .inl ⟨x, hx, rfl, rfl⟩, ?_⟩
          rintro t ⟨⟩
          have hn := hc.now
          rw [hj] at hn
          cases now with
          | none => exact hn.elim
          | some x => obtain ⟨rfl, _, _, _, _, _, _, hq, _⟩ := hn; exact .inr hq.2.2
        · exact .still (.inl rfl) (.inl rfl)
    · exact .still (.inl rfl) (.inl rfl)
  | setUp | created =>
    simp only [step]; split <;> (try split) <;> (try split) <;> exact .still (.inl rfl) (.inl rfl)
  | started =>
    simp only [step]
    split
    · split
      · exact .still (.inl rfl) (.inl rfl)
      · exact arm _ (.still (.inl rfl) (.inl rfl))
    · exact .still (.inl rfl) (.inl rfl)
  | resynced op ok =>
    simp only [step]
    split
    · split
      · exact arm _ (.still (.inl rfl) (.inr rfl))
      · exact arm _ (.still (.inl rfl) (.inl rfl))
    · split
      · exact .still (.inr rfl) (.inl rfl)
      · exact .still (.inl rfl) (.inl rfl)
  | placed | retry =>
    simp only [step]
    split
    · rename_i x hx
      split
      · exact .stopTo hx (y := _) rfl (by rfl) (by rfl) rfl
      · exact .still (.inl rfl) (.inl rfl)
    · exact .still (.inl rfl) (.inl rfl)
  | read r there =>
    simp only [step]
    split
    · rename_i x hx
      split
      · split
        · exact .stopTo hx (y := _) rfl (by rfl) (by rfl) rfl
        · exact .stopTo hx (y := _) rfl (by rfl) (by rfl) rfl
        all_goals exact near_endFinalize hx rfl rfl rfl
      · exact .still (.inl rfl) (.inl rfl)
    · exact .still (.inl rfl) (.inl rfl)
  | saved ok kept there =>
    simp only [step]
    split
    · rename_i x hx
      have verdict (l : Bool) : Near s (s.verdict x l) :=
        near_endFinalize hx rfl rfl rfl
      have again (k : Bool) (a : Attempt) :
          Near s { s with stop := some (x.again k there a) } :=
        .stopTo hx (y := x.again k there a) rfl rfl rfl rfl
      split
      · split <;> first | exact verdict _ | exact again _ _
      · split <;> first | exact verdict _ | exact again _ _
      · exact verdict _
      · exact .still (.inl rfl) (.inl rfl)
    · exact .still (.inl rfl) (.inl rfl)

/-! ## Whose take it is, by its generation

A start whose resync fails ends the take that records, if that is its own: it
goes by the generation, which each setup makes a new one of. -/

structure Gens (s : State) : Prop where
  old : ∀ y ∈ s.starts, ∀ g, y.gen = some g → g ≤ s.generation
  opening : ∀ j, s.job = some j → j.phase = .opening →
    ∀ y ∈ s.starts, ∀ g, y.gen = some g → g < s.generation
  own : ∀ t, s.records = some t → ∀ y ∈ s.starts, y.gen = some s.generation → y.op = t

theorem Gens.still {s s' : State} (h : Gens s)
    (h1 : ∀ y' ∈ s'.starts, y'.gen = none ∨ ∃ y ∈ s.starts, y'.gen = y.gen ∧ y'.op = y.op)
    (h2 : s'.generation = s.generation) (h3 : s'.records = s.records ∨ s'.records = none)
    (h4 : ∀ j', s'.job = some j' → j'.phase = .opening → ∃ j, s.job = some j ∧ j.phase = .opening) :
    Gens s' := by
  refine ⟨fun y' hy' g hg => ?_, fun j' hj' hp y' hy' g hg => ?_, fun t ht y' hy' hg => ?_⟩
  · rcases h1 y' hy' with e | ⟨y, hy, e, _⟩
    · rw [e] at hg; cases hg
    · rw [h2]; exact h.old y hy g (e ▸ hg)
  · rcases h1 y' hy' with e | ⟨y, hy, e, _⟩
    · rw [e] at hg; cases hg
    · obtain ⟨j, hj, hp'⟩ := h4 j' hj' hp
      rw [h2]; exact h.opening j hj hp' y hy g (e ▸ hg)
  · rcases h1 y' hy' with e | ⟨y, hy, e, e'⟩
    · rw [e] at hg; cases hg
    · rcases h3 with h3 | h3 <;> rw [h3] at ht
      · rw [e']; exact h.own t ht y hy (by rw [← e, hg, h2])
      · cases ht

theorem mem_onStart {s : State} {op : Nat} {f : Start → Start} {y' : Start}
    (h : y' ∈ (s.onStart op f).starts) : ∃ y ∈ s.starts, y' = if y.op = op then f y else y := by
  obtain ⟨y, hy, rfl⟩ := List.mem_map.1 h
  exact ⟨y, hy, rfl⟩

/-- A change that leaves generations and numbers alone. -/
theorem gens_onStart {s : State} (op : Nat) {f : Start → Start}
    (hf : ∀ y, (f y).gen = y.gen ∧ (f y).op = y.op) (y' : Start)
    (h : y' ∈ (s.onStart op f).starts) :
    y'.gen = none ∨ ∃ y ∈ s.starts, y'.gen = y.gen ∧ y'.op = y.op := by
  obtain ⟨y, hy, rfl⟩ := mem_onStart h
  refine .inr ⟨y, hy, ?_⟩
  split
  · exact hf y
  · exact ⟨rfl, rfl⟩

theorem gens_finallyArm {s : State} (h : Gens s) (op : Nat) : Gens (s.finallyArm op) := by
  unfold State.finallyArm
  split
  · exact h
  · split
    · exact h.still (gens_onStart op fun _ => ⟨rfl, rfl⟩) rfl (.inl rfl) fun j hj hp => ⟨j, hj, hp⟩
    · exact h.still (fun y hy => .inr ⟨y, (List.mem_filter.1 hy).1, rfl, rfl⟩) rfl (.inl rfl)
        fun j hj hp => ⟨j, hj, hp⟩

theorem gens_finishSetup {s : State} (h : Gens s) (hr : s.records = none) (op : Nat)
    (lane : Lane) (f g : Start → Start) (hf : ∀ y, (f y).gen = y.gen ∧ (f y).op = y.op)
    (hg : ∀ y, (g y).gen = y.gen ∧ (g y).op = y.op) :
    Gens (((s.onStart op f).onStart op g).finishSetup op lane) := by
  have old : ∀ y' ∈ ((s.onStart op f).onStart op g).starts, ∀ n, y'.gen = some n →
      n < s.generation + 1 := by
    intro y' hy' n hn
    rcases gens_onStart op hg y' hy' with e | ⟨y, hy, e, _⟩
    · rw [e] at hn; cases hn
    · rcases gens_onStart op hf y hy with e' | ⟨z, hz, e', _⟩
      · rw [e, e'] at hn; cases hn
      · rw [e, e'] at hn
        exact Nat.lt_succ_of_le (h.old z hz n hn)
  refine ⟨fun y hy n hn => Nat.le_of_lt (old y hy n hn), fun _ _ _ => old, fun t ht => ?_⟩
  have ht : s.records = some t := ht
  rw [hr] at ht; cases ht

theorem gens_step {s : State} {old : List Start} {now : Option Start} (hc : Core s old now)
    (h : Gens s) (e : Event) : Gens (step s e) := by
  have same {s' : State} (h1 : s'.starts = s.starts) (h2 : s'.generation = s.generation)
      (h3 : s'.records = s.records ∨ s'.records = none) (h4 : s'.job = s.job) : Gens s' :=
    h.still (fun y hy => .inr ⟨y, h1 ▸ hy, rfl, rfl⟩) h2 h3 fun j hj hp => ⟨j, h4 ▸ hj, hp⟩
  have cancelled {j : Job} (hj : s.job.map ({ · with cancelled := true }) = some j)
      (hp : j.phase = .opening) : ∃ j, s.job = some j ∧ j.phase = .opening := by
    obtain ⟨j', hj', rfl⟩ := Option.map_eq_some_iff.1 hj
    exact ⟨j', hj', hp⟩
  have stopped : Gens s.stopTake.1 := by
    unfold State.stopTake
    split
    · exact same rfl rfl (.inr rfl) rfl
    · split
      · exact h.still (fun y hy => .inr ⟨y, hy, rfl, rfl⟩) rfl (.inl rfl) fun _ => cancelled
      · exact h
  have resting {op c} (hj : s.job = some { op, phase := .setup, cancelled := c }) :
      s.records = none := by
    have hn := hc.now
    rw [hj] at hn
    cases now with
    | none => exact hn.elim
    | some x => obtain ⟨_, _, _, _, _, _, _, hq, _⟩ := hn; exact hq
  cases e with
  | record =>
    simp only [step]
    split
    · exact h
    · refine h.still ?_ rfl (.inl rfl) ?_
      · intro y hy
        rcases List.mem_append.1 hy with hy | hy
        · exact .inr ⟨y, hy, rfl, rfl⟩
        · rw [List.mem_singleton.1 hy]; exact .inl rfl
      · rintro j ⟨⟩ hp; cases hp
  | stop | lost => simp only [step]; split <;> first | exact h | exact stopped
  | back =>
    simp only [step]
    split
    · exact h
    · exact ⟨stopped.1, stopped.2, stopped.3⟩
  | quitCancel => exact ⟨stopped.1, stopped.2, stopped.3⟩
  | quitStop =>
    simp only [step]
    split
    · rename_i hs
      rw [hs] at stopped; exact ⟨stopped.1, stopped.2, stopped.3⟩
    · exact same rfl rfl (.inl rfl) rfl
  | dispose =>
    exact h.still (fun y hy => .inr ⟨y, hy, rfl, rfl⟩) rfl (.inr rfl) fun _ => cancelled
  | edit on => simp only [step]; split <;> exact same rfl rfl (.inl rfl) rfl
  | granted yes =>
    simp only [step]
    split
    · refine h.still (fun y hy => .inr ⟨y, hy, rfl, rfl⟩) rfl (.inl rfl) ?_
      rintro j ⟨⟩ hp
      dsimp only at hp
      split at hp
      · cases hp
      · split at hp <;> cases hp
    · exact h
  | sounds yes =>
    simp only [step]
    split
    · rename_i op c hj
      have ended (o : Outcome) :
          Gens { s with job := some { op, phase := .ended o, cancelled := c } } := by
        refine h.still (fun y hy => .inr ⟨y, hy, rfl, rfl⟩) rfl (.inl rfl) ?_
        rintro j ⟨⟩ hp
        cases hp
      split
      · exact ended _
      · split
        · refine ⟨h.old, ?_, ?_⟩
          · rintro j ⟨⟩ hp; cases hp
          · intro t _ y hy hg
            exact absurd (h.opening _ hj rfl y hy _ hg) (Nat.lt_irrefl _)
        · exact ended _
    · exact h
  | setUp selected =>
    simp only [step]
    split
    · rename_i op c hj
      split
      · exact h
      · split
        · have := gens_finishSetup h (resting hj) op ‹_› ({ · with setUp := true }) id
            (fun _ => ⟨rfl, rfl⟩) fun _ => ⟨rfl, rfl⟩
          have e : (s.onStart op ({ · with setUp := true })).onStart op id =
              s.onStart op ({ · with setUp := true }) := by
            simp [State.onStart]
          rwa [e] at this
        · have h1 := h.still (s' := s.onStart op ({ · with setUp := true }))
            (gens_onStart op fun _ => ⟨rfl, rfl⟩) rfl (.inl rfl) fun j hj hp => ⟨j, hj, hp⟩
          exact h1.still (gens_onStart op fun _ => ⟨rfl, rfl⟩) rfl (.inl rfl)
            fun j hj hp => ⟨j, hj, hp⟩
    · exact h
  | created ok =>
    simp only [step]
    split
    · exact h
    · rename_i y hy
      obtain ⟨rfl, _, c, hj⟩ := hc.creating hy
      split
      · exact gens_finishSetup h (resting hj) _ _ _ _ (fun _ => ⟨rfl, rfl⟩) fun _ => ⟨rfl, rfl⟩
      · refine h.still (gens_onStart _ fun _ => ⟨rfl, rfl⟩) rfl (.inl rfl) fun j hj hp => ?_
        obtain ⟨j', _, rfl⟩ := Option.map_eq_some_iff.1 hj
        cases hp
  | started =>
    simp only [step]
    split
    · rename_i op o c hj
      have h1 : Gens { s.onStart op ({ · with awaitingMic := false }) with
          job := none, cancelling := false, held := false } :=
        h.still (gens_onStart op fun _ => ⟨rfl, rfl⟩) rfl (.inl rfl) nofun
      split
      · rename_i ho
        subst ho
        refine ⟨?_, nofun, ?_⟩
        · intro y' hy' g hg
          obtain ⟨y, hy, rfl⟩ := mem_onStart hy'
          split at hg
          · cases hg; exact Nat.le_refl _
          · exact h1.old y hy g hg
        · intro t ht y' hy' hg
          obtain ⟨y, hy, rfl⟩ := mem_onStart hy'
          split
          · rename_i e
            have hn := hc.now
            rw [hj] at hn
            cases now with
            | none => exact hn.elim
            | some x =>
              obtain ⟨rfl, _, _, _, _, _, _, hq, _⟩ := hn
              exact e.trans (hq t ht).symm
          · rename_i e
            rw [if_neg e] at hg
            exact h1.own t ht y hy hg
      · exact gens_finallyArm h1 _
    · exact h
  | discarded op =>
    simp only [step]
    split
    · exact h.still (fun y hy => .inr ⟨y, (List.mem_filter.1 hy).1, rfl, rfl⟩) rfl (.inl rfl)
        fun j hj hp => ⟨j, hj, hp⟩
    · exact h
  | resynced op ok =>
    simp only [step]
    split
    · split
      · refine gens_finallyArm ?_ _
        exact same rfl rfl (.inr rfl) rfl
      · exact gens_finallyArm h _
    · split
      · exact same rfl rfl (.inl rfl) rfl
      · exact h
  | placed | retry =>
    simp only [step]; split <;> (try split) <;> exact same rfl rfl (.inl rfl) rfl
  | read r there =>
    simp only [step, State.endFinalize]
    repeat' split
    all_goals exact same rfl rfl (.inl rfl) rfl
  | saved ok kept there =>
    simp only [step, State.verdict, State.endFinalize]
    repeat' split
    all_goals exact same rfl rfl (.inl rfl) rfl

theorem Reachable.gens {s : State} (h : Reachable s) : Gens s := by
  induction h with
  | fresh => exact ⟨nofun, nofun, nofun⟩
  | step h e ih => obtain ⟨_, _, hc⟩ := h.core; exact gens_step hc ih e

/-! ## No page leaves over a take

From a Back on, no start is made, and the one under way is cancelled or has
its answer. -/

/-- Nothing records, and nothing will before the next REC. -/
def Silent (s : State) : Prop :=
  s.records = none ∧ ∀ j, s.job = some j → j.cancelled = true ∨ ∃ o, j.phase = .ended o

theorem Silent.same {s s' : State} (h : Silent s) (h1 : s'.records = s.records)
    (h2 : s'.job = s.job) : Silent s' := ⟨h1 ▸ h.1, h2 ▸ h.2⟩

theorem silent_stopTake {s : State} {old : List Start} {now : Option Start}
    (hc : Core s old now) : Silent s.stopTake.1 := by
  unfold State.stopTake
  split
  · rename_i t ht
    refine ⟨rfl, fun j hj => .inr ?_⟩
    have hj : s.job = some j := hj
    rcases hc.now.busy (.inl (by simp [ht])) with ⟨_, h, _⟩ | ⟨_, _, _, h, _⟩
    · rw [h] at hj; cases hj
    · rw [h] at hj; cases hj; exact ⟨_, rfl⟩
  · rename_i ht
    split
    · refine ⟨ht, fun j hj => .inl ?_⟩
      obtain ⟨j', _, rfl⟩ := Option.map_eq_some_iff.1 hj
      rfl
    · rename_i hm
      refine ⟨ht, fun j hj => ?_⟩
      obtain ⟨op, phase, c⟩ := j
      cases c with
      | true => exact .inl rfl
      | false =>
        refine .inr ?_
        match phase with
        | .ended o => exact ⟨o, rfl⟩
        | .asking | .setup | .opening =>
          have hj : s.job = _ := hj
          simp [State.micStarting, hj] at hm

theorem silent_step {s : State} {old : List Start} {now : Option Start} (hc : Core s old now)
    (hl : s.leaving = true) (h : Silent s) (e : Event) : Silent (step s e) := by
  have cancelled {op phase c} (hj : s.job = some { op, phase, cancelled := c })
      (hp : ∀ o, phase ≠ .ended o) : c = true := by
    rcases h.2 _ hj with h | ⟨o, h⟩
    · exact h
    · exact absurd h (hp o)
  cases e with
  | record => simp only [step, hl]; simpa using h
  | stop | lost => simp only [step]; split <;> first | exact h | exact silent_stopTake hc
  | back => simp only [step, hl]; simpa using h
  | quitCancel => exact (silent_stopTake hc).same rfl rfl
  | quitStop => simp only [step, h.1]; exact h.same rfl rfl
  | dispose =>
    refine ⟨rfl, fun j hj => .inl ?_⟩
    obtain ⟨j', _, rfl⟩ := Option.map_eq_some_iff.1 hj
    rfl
  | edit on => simp only [step]; split <;> exact h.same rfl rfl
  | granted yes =>
    simp only [step]
    split
    · rename_i op c hj
      refine ⟨h.1, ?_⟩
      rintro j ⟨⟩
      exact .inl (cancelled hj (by simp))
    · exact h
  | sounds yes =>
    simp only [step]
    split
    · rename_i op c hj
      have hc' := cancelled hj (by simp)
      subst hc'
      refine ⟨h.1, ?_⟩
      rintro j ⟨⟩
      exact .inl rfl
    · exact h
  | setUp selected =>
    simp only [step]
    split
    · split
      · exact h
      · split
        · refine ⟨h.1, fun j hj => .inl ?_⟩
          obtain ⟨j', hj', rfl⟩ := Option.map_eq_some_iff.1 hj
          rename_i op c hj'' _ _ _ _
          have hj' : s.job = some j' := hj'
          rw [hj''] at hj'; cases hj'
          exact cancelled hj'' (by simp)
        · exact h.same rfl rfl
    · exact h
  | created ok =>
    simp only [step]
    split
    · exact h
    · rename_i y hy
      obtain ⟨rfl, _, c, hj⟩ := hc.creating hy
      split
      · refine ⟨h.1, fun j hk => .inl ?_⟩
        obtain ⟨j', hj', rfl⟩ := Option.map_eq_some_iff.1 hk
        have hj' : s.job = some j' := hj'
        rw [hj] at hj'; cases hj'
        exact cancelled hj (by simp)
      · refine ⟨h.1, fun j hj' => .inr ?_⟩
        obtain ⟨j', _, rfl⟩ := Option.map_eq_some_iff.1 hj'
        exact ⟨_, rfl⟩
  | started =>
    simp only [step]
    split
    · split
      · exact ⟨h.1, nofun⟩
      · refine Silent.same (s := { s with job := none }) ⟨h.1, nofun⟩ ?_ ?_
        · rw [(same_finallyArm _ _).records]; rfl
        · rw [(same_finallyArm _ _).job]
    · exact h
  | discarded op => simp only [step]; split <;> exact h.same rfl rfl
  | resynced op ok =>
    simp only [step]
    split
    · split
      · refine Silent.same (s := { s with records := none }) ⟨rfl, h.2⟩ ?_ ?_
        · rw [(same_finallyArm _ _).records]
        · rw [(same_finallyArm _ _).job]
      · exact h.same (same_finallyArm _ _).records (same_finallyArm _ _).job
    · split <;> exact h.same rfl rfl
  | placed | retry =>
    simp only [step]; split <;> (try split) <;> exact h.same rfl rfl
  | read r there =>
    simp only [step]
    split
    · split
      · split <;> first
          | exact h.same rfl rfl
          | exact h.same (same_endFinalize _ _).records (same_endFinalize _ _).job
      · exact h
    · exact h
  | saved ok kept there =>
    simp only [step, State.verdict]
    repeat' split
    all_goals first
      | exact h.same rfl rfl
      | exact h.same (same_endFinalize _ _).records (same_endFinalize _ _).job

theorem settle_here {s : State} (h : leavers s.waiters = 0) :
    s.settle.leaves = s.leaves ∧ s.settle.leaving = s.leaving := by
  have hl := leavers_look s s.waiters
  rw [h] at hl
  simp only [State.settle]
  generalize (s.waiters.filter fun w => (w.look s).isNone && w.isLeave) = gone at *
  cases gone with
  | nil => simp
  | cons => simp at hl

/-- Without a Back the page stays. -/
theorem stays_open {s : State} (hw : Waits s) (hl : s.leaving = false) (e : Event)
    (he : e ≠ .back) : (step s e).leaves = s.leaves ∧ (step s e).leaving = false := by
  have h0 : leavers s.waiters = 0 := by rw [hw.one, hl]; rfl
  have settled {s' : State} (h1 : s'.waiters = s.waiters) (h2 : s'.leaves = s.leaves)
      (h3 : s'.leaving = s.leaving) : s'.settle.leaves = s.leaves ∧ s'.settle.leaving = false := by
    have := settle_here (s := s') (by rw [h1, h0])
    exact ⟨this.1.trans h2, this.2.trans (h3.trans hl)⟩
  have arm {s' : State} (op : Nat) (h1 : s'.waiters = s.waiters) (h2 : s'.leaves = s.leaves)
      (h3 : s'.leaving = s.leaving) :
      (s'.finallyArm op).leaves = s.leaves ∧ (s'.finallyArm op).leaving = false := by
    unfold State.finallyArm
    split
    · exact ⟨h2, h3.trans hl⟩
    · split
      · exact ⟨h2, h3.trans hl⟩
      · exact settled h1 h2 h3
  have finalize {s' : State} (x : Stop) (h1 : s'.waiters = s.waiters) (h2 : s'.leaves = s.leaves)
      (h3 : s'.leaving = s.leaving) :
      (s'.endFinalize x).leaves = s.leaves ∧ (s'.endFinalize x).leaving = false := by
    unfold State.endFinalize
    split
    · exact ⟨h2, h3.trans hl⟩
    · exact settled h1 h2 h3
  have stopped : s.stopTake.1.waiters = s.waiters ∧ s.stopTake.1.leaves = s.leaves ∧
      s.stopTake.1.leaving = s.leaving := by
    unfold State.stopTake; split <;> (try split) <;> exact ⟨rfl, rfl, rfl⟩
  have quit {s' : State} (w : Waiter) (hq : w.isLeave = false) (h1 : s'.waiters = s.waiters)
      (h2 : s'.leaves = s.leaves) (h3 : s'.leaving = s.leaving) :
      ({ s' with waiters := s'.waiters ++ [w] } : State).settle.leaves = s.leaves ∧
        ({ s' with waiters := s'.waiters ++ [w] } : State).settle.leaving = false := by
    have := settle_here (s := { s' with waiters := s'.waiters ++ [w] })
      (by rw [leavers_append, h1, h0]; simp [leavers, hq])
    exact ⟨this.1.trans h2, this.2.trans (h3.trans hl)⟩
  cases e with
  | back => exact absurd rfl he
  | stop | lost =>
    simp only [step]
    split <;> first | exact ⟨rfl, hl⟩ | exact ⟨stopped.2.1, stopped.2.2.trans hl⟩
  | quitCancel => exact quit _ rfl stopped.1 stopped.2.1 stopped.2.2
  | quitStop =>
    simp only [step]
    split
    · rename_i hs
      rw [hs] at stopped
      exact quit _ rfl stopped.1 stopped.2.1 stopped.2.2
    · exact settled rfl rfl rfl
  | started =>
    simp only [step]
    split
    · split
      · exact ⟨rfl, hl⟩
      · exact arm _ rfl rfl rfl
    · exact ⟨rfl, hl⟩
  | discarded op =>
    simp only [step]; split <;> first | exact ⟨rfl, hl⟩ | exact settled rfl rfl rfl
  | resynced op ok =>
    simp only [step]
    split
    · split <;> exact arm _ rfl rfl rfl
    · split <;> first | exact ⟨rfl, hl⟩ | exact settled rfl rfl rfl
  | _ =>
    simp only [step, State.verdict]
    repeat' split
    all_goals first | exact ⟨rfl, hl⟩ | exact ⟨trivial, hl⟩ | exact finalize _ rfl rfl rfl

theorem silent_back {s : State} {old : List Start} {now : Option Start} (hc : Core s old now)
    (hl : (step s .back).leaving = true ∨ (step s .back).leaves ≠ s.leaves)
    (hq : s.leaving = false) : Silent (step s .back) := by
  simp only [step] at hl ⊢
  split
  · rename_i hd
    rw [if_pos hd, hq] at hl
    rcases hl with hl | hl
    · cases hl
    · exact absurd rfl hl
  · exact (silent_stopTake hc).same rfl rfl

theorem Reachable.silent {s : State} (h : Reachable s) (hl : s.leaving = true) : Silent s := by
  induction h with
  | fresh => cases hl
  | step h e ih =>
    obtain ⟨_, _, hc⟩ := h.core
    cases hq : State.leaving _ with
    | true => exact silent_step hc hq (ih hq) e
    | false =>
      by_cases he : e = .back
      · subst he; exact silent_back hc (.inl hl) hq
      · rw [(stays_open h.waits hq e he).2] at hl; cases hl

/-! ## Every answer brings the end nearer -/

theorem start_weight (x : Start) : 0 < x.weight := by
  unfold Start.weight; split <;> (try split) <;> decide

theorem sum_filter {l : List Start} (op : Nat) :
    ((l.filter (·.op ≠ op)).map (·.weight)).sum ≤ (l.map (·.weight)).sum := by
  induction l with
  | nil => exact Nat.le_refl _
  | cons x xs ih => rw [List.filter_cons]; split <;> simp <;> simp at ih <;> omega

theorem sum_filter_lt {l : List Start} {x : Start} (hx : x ∈ l) :
    ((l.filter (·.op ≠ x.op)).map (·.weight)).sum < (l.map (·.weight)).sum := by
  induction l with
  | nil => cases hx
  | cons y ys ih =>
    have := sum_filter (l := ys) x.op
    have hy := start_weight y
    simp at this
    rcases List.mem_cons.1 hx with rfl | hx
    · simp; omega
    · have := ih hx
      simp at this
      rw [List.filter_cons]; split <;> simp <;> omega

theorem weight_startFinished {s : State} {x : Start} (hx : x ∈ s.starts) :
    (s.startFinished x.op).weight < s.weight := by
  have := sum_filter_lt hx
  show (s.job.map (·.weight)).getD 0 + ((s.starts.filter (·.op ≠ x.op)).map (·.weight)).sum +
    (s.stop.map (·.weight)).getD 0 < s.weight
  unfold State.weight
  omega

theorem weight_finallyArm {s : State} {x : Start} (hx : s.start? x.op = some x)
    (hc : x.created = none) : (s.finallyArm x.op).weight < s.weight := by
  unfold State.finallyArm
  rw [hx]
  dsimp only
  rw [hc]
  exact weight_startFinished (List.mem_of_find?_eq_some hx)

theorem weight_endFinalize (s : State) (x : Stop) :
    (s.endFinalize x).weight ≤ (s.job.map (·.weight)).getD 0 + (s.starts.map (·.weight)).sum + 1 := by
  unfold State.endFinalize
  split
  · exact Nat.le_refl _
  · show (s.job.map (·.weight)).getD 0 + (s.starts.map (·.weight)).sum + 0 ≤ _
    omega

section
variable {s : State} {old : List Start} {now : Option Start}

theorem sum_last (l : List Start) (x : Start) :
    ((l ++ [x]).map (·.weight)).sum = (l.map (·.weight)).sum + x.weight := by
  induction l with
  | nil => simp
  | cons y ys ih => simp at ih ⊢; omega

theorem weight_last {s' : State} {x : Start} {j : Option Job} (h : s'.starts = old ++ [x])
    (hj : s'.job = j) (hs : s'.stop = s.stop) : s'.weight =
    (j.map (·.weight)).getD 0 + ((old.map (·.weight)).sum + x.weight) +
      (s.stop.map (·.weight)).getD 0 := by
  unfold State.weight; rw [h, hj, hs, sum_last]

theorem Core.job_start (h : Core s old now) {j : Job} (hj : s.job = some j) :
    ∃ x, now = some x ∧ x.op = j.op ∧ x.stage = .arming := by
  have hn := h.now
  rw [hj] at hn
  cases now with
  | none => exact hn.elim
  | some x => exact ⟨x, rfl, hn.1, hn.2.1⟩

theorem lighter_setUp (h : Core s old now) (l : Option Lane) (ho : owes s (.setUp l) = true) :
    (step s (.setUp l)).weight < s.weight := by
  simp only [owes, Bool.and_eq_true] at ho
  obtain ⟨hj, hc⟩ := ho
  obtain ⟨⟨op, phase, c⟩, hj, hp⟩ := (Option.any_eq_true _ _).1 hj
  have hp : phase = .setup := by simpa using hp
  subst hp
  have hc : s.starts.any (·.creating) = false := by simpa using hc
  obtain ⟨x, rfl, rfl, hs⟩ := h.job_start hj
  have hxc : x.creating = false := by rw [h.any_creating] at hc; simpa using hc
  have hw : x.weight = 2 := by simp [Start.weight, hs, hxc]
  rw [weight_last (s := s) h.starts hj rfl, hw]
  simp only [step, hj, hc]
  rw [if_neg (by simp)]
  split
  · refine Nat.lt_of_le_of_lt (Nat.le_of_eq (weight_last (s := s) (by exact h.onStart rfl _)
      (congrArg (Option.map _) hj) rfl)) ?_
    simp [Job.weight, Start.weight, hs, hxc]
  · rw [onStart_onStart (hf := ?hf)]
    case hf => exact fun _ => rfl
    refine Nat.lt_of_le_of_lt (Nat.le_of_eq (weight_last (s := s) (by exact h.onStart rfl _)
      hj rfl)) ?_
    simp [Job.weight, Start.weight, hs]

theorem lighter_created (h : Core s old now) (ok : Bool)
    (ho : owes s (.created ok) = true) : (step s (.created ok)).weight < s.weight := by
  simp only [owes, List.any_eq_true] at ho
  simp only [step]
  split
  · rename_i hn
    obtain ⟨x, hx, hc⟩ := ho
    exact absurd hc (by simpa using List.find?_eq_none.1 hn x hx)
  · rename_i y hy
    obtain ⟨rfl, hc, c, hj⟩ := h.creating hy
    obtain ⟨x, e, _, hs⟩ := h.job_start hj
    cases e
    have hw : y.weight = 1 := by simp [Start.weight, hs, hc]
    rw [weight_last (s := s) h.starts hj rfl, hw]
    split
    · rw [onStart_onStart (hf := ?hf)]
      case hf => exact fun _ => rfl
      refine Nat.lt_of_le_of_lt (Nat.le_of_eq (weight_last (s := s) (by exact h.onStart rfl _)
        (congrArg (Option.map _) hj) rfl)) ?_
      simp [Job.weight, Start.weight, hs]; omega
    · refine Nat.lt_of_le_of_lt (Nat.le_of_eq (weight_last (s := s) (by exact h.onStart rfl _)
        (congrArg (Option.map _) hj) rfl)) ?_
      simp [Job.weight, Start.weight, hs]; omega

theorem lighter_started (h : Core s old now) (ho : owes s .started = true) :
    (step s .started).weight < s.weight := by
  simp only [owes] at ho
  obtain ⟨⟨op, phase, c⟩, hj, hp⟩ := (Option.any_eq_true _ _).1 ho
  match phase, hp with
  | .ended o, _ =>
    obtain ⟨x, rfl, rfl, hs⟩ := h.job_start hj
    have hc : x.creating = false := by
      have hn := h.now
      rw [hj] at hn
      cases o <;> exact hn.2.2.2.2.2.1
    have hw : x.weight = 2 := by simp [Start.weight, hs, hc]
    have hf := h.onStart rfl ({ · with awaitingMic := false })
    have ho := fun y hy => (h.older y hy).2 x rfl
    rw [weight_last (s := s) h.starts hj rfl, hw]
    have moved (x' : Start) (s' : State) (h1 : s'.starts = old ++ [x']) (h2 : s'.job = none)
        (h3 : s'.stop = s.stop) (h4 : x'.weight ≤ 2) :
        s'.weight < 1 + ((old.map (·.weight)).sum + 2) + (s.stop.map (·.weight)).getD 0 := by
      rw [weight_last h1 h2 h3]
      simp; omega
    show _ < 1 + ((old.map (·.weight)).sum + 2) + (s.stop.map (·.weight)).getD 0
    simp only [step, hj]
    split
    · refine moved { x with
        awaitingMic := false, created := none, gen := some s.generation, stage := .resyncing }
        _ ?_ rfl rfl (by simp [Start.weight])
      simp only [State.onStart, h.starts, List.map_append, map_older (h.old_op rfl),
        Option.toList_some, List.map_cons, List.map_nil, if_true]
    · have found : ({ s.onStart x.op ({ · with awaitingMic := false }) with
          job := none, cancelling := false, held := false } : State).start? x.op =
            some { x with awaitingMic := false } :=
        find_last (x := { x with awaitingMic := false }) hf ho
      unfold State.finallyArm
      rw [found]
      dsimp only
      split
      · refine moved { x with awaitingMic := false, created := none, stage := .discarding }
          _ ?_ rfl rfl (by simp [Start.weight])
        simp only [State.onStart, h.starts, List.map_append, map_older (h.old_op rfl),
          Option.toList_some, List.map_cons, List.map_nil, if_true]
      · refine Nat.lt_trans (weight_startFinished (x := { x with awaitingMic := false })
          (by show _ ∈ (State.onStart _ _ _).starts; rw [hf]; simp)) ?_
        exact moved _ _ hf rfl rfl (by simp [Start.weight, hs, hc])
  | .asking, hp | .setup, hp | .opening, hp => cases hp

/-- Each answer that is awaited leaves fewer to come. -/
theorem lighter (h : Core s old now) (e : Event) (ho : owes s e = true)
    (he : e = .retry → s.editing = false) : (step s e).weight < s.weight := by
  cases e with
  | setUp l => exact lighter_setUp h l ho
  | created ok => exact lighter_created h ok ho
  | started => exact lighter_started h ho
  | granted yes =>
    obtain ⟨⟨op, phase, c⟩, hj, hp⟩ := (Option.any_eq_true _ _).1 ho
    have hp : phase = .asking := by simpa using hp
    subst hp
    simp only [step, hj, State.weight]
    cases yes <;> cases c <;> simp [Job.weight]
  | sounds yes =>
    obtain ⟨⟨op, phase, c⟩, hj, hp⟩ := (Option.any_eq_true _ _).1 ho
    have hp : phase = .opening := by simpa using hp
    subst hp
    simp only [step, hj, State.weight]
    cases yes <;> cases c <;> simp [Job.weight]
  | discarded op =>
    simp only [owes] at ho
    obtain ⟨y, hy, _⟩ := (Option.any_eq_true _ _).1 ho
    obtain ⟨rfl, _⟩ := h.found hy
    simp only [step, ho, if_true]
    exact weight_startFinished (List.mem_of_find?_eq_some hy)
  | resynced op ok =>
    simp only [owes] at ho
    cases hr : (s.start? op).any (·.stage = .resyncing) with
    | true =>
      obtain ⟨y, rfl, hm, hy⟩ := h.resyncing hr
      simp only [step, hr, if_true]
      split
      · exact weight_finallyArm hy (h.parked y hm).2.2.2
      · exact weight_finallyArm hy (h.parked y hm).2.2.2
    | false =>
      rw [hr, Bool.false_or] at ho
      obtain ⟨x, hx, hp⟩ := (Option.any_eq_true _ _).1 ho
      have hp : x.op = op ∧ x.stage = .resyncing := by simpa using hp
      simp only [step, hr, ho, if_true]
      show (s.job.map (·.weight)).getD 0 + (s.starts.map (·.weight)).sum + 0 < s.weight
      simp [State.weight, hx, Stop.weight, hp.2]
  | placed =>
    obtain ⟨x, hx, hp⟩ := (Option.any_eq_true _ _).1 ho
    have hp : x.stage = .placing := by simpa using hp
    simp only [step, hx, hp, if_true, State.weight, State.tryFinalize]
    cases s.editing <;> simp [Stop.weight, hp]
  | retry =>
    obtain ⟨x, hx, hp⟩ := (Option.any_eq_true _ _).1 ho
    have hp : x.stage = .awaitingGate := by simpa using hp
    simp only [step, hx, hp, if_true, State.weight, State.tryFinalize, he rfl]
    simp [Stop.weight, hp]
  | read r there =>
    obtain ⟨x, hx, hp⟩ := (Option.any_eq_true _ _).1 ho
    have hp : x.stage = .reading := by simpa using hp
    have hw : s.weight = (s.job.map (·.weight)).getD 0 + (s.starts.map (·.weight)).sum + 5 := by
      simp [State.weight, hx, Stop.weight, hp]
    simp only [step, hx, hp, if_true]
    have staged : ({ s with stop := some { x with
        staged := if there then x.target else none, stage := .saving .first } } : State).weight <
        s.weight := by rw [hw]; simp [State.weight, Stop.weight]
    cases r with
    | clean => exact staged
    | partly => exact staged
    | unreadable | held | threw =>
      rw [hw]
      exact Nat.lt_of_le_of_lt (weight_endFinalize _ _) (Nat.add_lt_add_left (by decide) _)
  | saved ok kept there =>
    obtain ⟨x, hx, hp⟩ := (Option.any_eq_true _ _).1 ho
    have hw : s.weight = (s.job.map (·.weight)).getD 0 + (s.starts.map (·.weight)).sum +
        x.weight := by simp [State.weight, hx]
    have verdict (l : Bool) (h : 1 < x.weight) : (s.verdict x l).weight < s.weight := by
      rw [hw]
      exact Nat.lt_of_le_of_lt (weight_endFinalize _ _) (Nat.add_lt_add_left h _)
    have again (k : Bool) (a : Attempt) (h : (x.again k there a).weight < x.weight) :
        ({ s with stop := some (x.again k there a) } : State).weight < s.weight := by
      rw [hw]
      simpa [State.weight] using h
    simp only [step, hx]
    split
    · rename_i hp
      split
      · exact verdict _ (by simp [Stop.weight, hp])
      · exact again _ _ (by simp [Stop.weight, Stop.again, hp])
    · rename_i hp
      split
      · exact again _ _ (by simp [Stop.weight, Stop.again, hp])
      · exact verdict _ (by simp [Stop.weight, hp])
    · rename_i hp; exact verdict _ (by simp [Stop.weight, hp])
    · rename_i h1 h2 h3
      match hq : x.stage, hp with
      | .saving .first, _ => exact absurd hq h1
      | .saving .retry, _ => exact absurd hq h2
      | .saving .last, _ => exact absurd hq h3
  | _ => cases ho

/-- Whatever is not over waits for an answer. -/
theorem awaits (h : Core s old now) (hn : s.starts ≠ [] ∨ s.stop ≠ none ∨ s.job ≠ none) :
    ∃ e, owes s e = true := by
  cases hj : s.job with
  | some j =>
    obtain ⟨op, phase, c⟩ := j
    match phase with
    | .asking => exact ⟨.granted true, by simp [owes, hj]⟩
    | .setup =>
      cases hc : s.starts.any (·.creating) with
      | true => exact ⟨.created true, by simpa [owes] using hc⟩
      | false => exact ⟨.setUp none, by simp only [owes, hj, hc]; rfl⟩
    | .opening => exact ⟨.sounds true, by simp [owes, hj]⟩
    | .ended o => exact ⟨.started, by simp [owes, hj]⟩
  | none =>
    cases hx : s.stop with
    | some x =>
      match hp : x.stage with
      | .placing => exact ⟨.placed, by simp [owes, hx, hp]⟩
      | .awaitingGate => exact ⟨.retry, by simp [owes, hx, hp]⟩
      | .reading => exact ⟨.read .clean true, by simp [owes, hx, hp]⟩
      | .saving a => exact ⟨.saved true true true, by simp [owes, hx, hp]⟩
      | .resyncing => exact ⟨.resynced x.op true, by simp [owes, hx, hp]⟩
    | none =>
      have hs : s.starts ≠ [] := by simpa [hj, hx] using hn
      obtain ⟨x, xs, hs⟩ := List.exists_cons_of_ne_nil hs
      have hr : (s.start? x.op).isSome := by simp [State.start?, hs]
      obtain ⟨y, hy⟩ := Option.isSome_iff_exists.1 hr
      obtain ⟨_, hm⟩ := h.found hy
      rcases hm with hm | rfl
      · exact ⟨.resynced x.op true, by simp [owes, hy, (h.parked y hm).1]⟩
      · have hn := h.now
        rw [hj] at hn
        exact ⟨.discarded x.op, by simp [owes, hy, hn.1]⟩

end

/-! # What a singer relies on -/

/-- The controller after these presses and answers. -/
def run (s : State) (es : List Event) : State := es.foldl step s

theorem Reachable.run {s : State} (h : Reachable s) (es : List Event) :
    Reachable (run s es) := by
  induction es generalizing s with
  | nil => exact h
  | cons e es ih => exact ih (h.step e)

/-- Never two takes at once: while one records, none lands, no start but its
own is at the microphone, and REC does nothing. -/
theorem never_two_takes {s : State} (h : Reachable s) {t : Nat} (ht : s.records = some t) :
    s.stop = none ∧ (∀ x ∈ s.starts, x.awaitingMic = true → x.op = t) ∧ step s .record = s := by
  obtain ⟨old, now, h⟩ := h.core
  refine ⟨h.no_stop ht, fun x hx ha => ?_, by simp [step, ht]⟩
  rw [h.starts] at hx
  rcases List.mem_append.1 hx with hx | hx
  · rw [(h.parked x hx).2.1] at ha; cases ha
  · rcases h.now.busy (.inl (by simp [ht])) with ⟨rfl, _⟩ |
      ⟨z, _, rfl, _, _, _, _, _, _, _, hz, _⟩
    · cases hx
    · rw [List.mem_singleton.1 hx, hz t ht]

/-- REC waits for the last take: until that has landed, and while a start is
under way or being cancelled, it does nothing. -/
theorem record_waits {s : State} (h : Reachable s) (hb : s.stop ≠ none ∨ s.starting = true) :
    step s .record = s := by
  obtain ⟨_, _, h⟩ := h.core
  have : s.stopping = true ∨ s.starting = true := hb.imp_left fun hs => by
    rw [h.takes.stopping]; exact Option.isSome_iff_ne_none.2 hs
  rcases this with hs | hs <;> simp [step, hs]

/-- Every take that ever recorded is in exactly one place: it records, it
lands, it is in the song, its file is left for the next start of Vocara, or
its file was deleted. -/
theorem no_take_is_lost {s : State} (h : Reachable s) {t : Nat} (ht : t ∈ s.recorded) :
    s.records.toList.count t + s.landing.toList.count t + (s.song.map (·.1)).count t +
      s.left.count t + s.dropped.count t = 1 := by
  obtain ⟨_, _, h⟩ := h.core
  have h1 := h.takes.one t
  have h2 := h.takes.once t
  have h3 := List.count_pos_iff.2 ht
  unfold State.whereabouts at h1
  omega

/-- Once a take neither records nor lands, it is in the song or its file is
there, or that was deleted. -/
theorem every_take_ends_somewhere {s : State} (h : Reachable s) {t : Nat} (ht : t ∈ s.recorded)
    (hr : s.records ≠ some t) (hs : s.landing ≠ some t) :
    t ∈ s.song.map (·.1) ∨ t ∈ s.left ∨ t ∈ s.dropped := by
  have h1 := no_take_is_lost h ht
  have none {o : Option Nat} (ho : o ≠ some t) : o.toList.count t = 0 := by
    rw [List.count_eq_zero]
    intro hm
    exact ho (by simpa using hm)
  rw [none hr, none hs] at h1
  rcases Nat.eq_zero_or_pos ((s.song.map (·.1)).count t) with h4 | h4
  · rcases Nat.eq_zero_or_pos (s.left.count t) with h5 | h5
    · exact .inr (.inr (List.count_pos_iff.1 (by omega)))
    · exact .inr (.inl (List.count_pos_iff.1 h5))
  · exact .inl (List.count_pos_iff.1 h4)

/-- A file is deleted only when it was read and holds no recording. -/
theorem deleted_only_without_a_recording (s : State) (e : Event) {t : Nat}
    (ht : t ∈ (step s e).dropped) (hn : t ∉ s.dropped) :
    ∃ there, e = .read .unreadable there ∧ s.landing = some t := by
  have no {s' : State} (h : s'.dropped = s.dropped) (hm : t ∈ s'.dropped) : False := hn (h ▸ hm)
  have verdict (x : Stop) (l : Bool) (hm : t ∈ (s.verdict x l).dropped) : False := by
    unfold State.verdict at hm
    rw [(same_endFinalize _ _).dropped] at hm
    exact hn hm
  have stopped : s.stopTake.1.dropped = s.dropped := by
    unfold State.stopTake; split <;> (try split) <;> rfl
  cases e with
  | read r there =>
    simp only [step] at ht
    split at ht
    · rename_i x hx
      split at ht
      · rename_i hp
        cases r with
        | clean | partly => exact (no rfl ht).elim
        | held | threw =>
          dsimp only at ht
          rw [(same_endFinalize _ _).dropped] at ht
          exact (hn ht).elim
        | unreadable =>
          dsimp only at ht
          rw [(same_endFinalize _ _).dropped] at ht
          rcases List.mem_cons.1 ht with rfl | ht
          · exact ⟨there, rfl, by simp [State.landing, hx, hp]⟩
          · exact absurd ht hn
      · exact (hn ht).elim
    · exact (hn ht).elim
  | saved ok kept there =>
    exfalso
    simp only [step] at ht
    split at ht
    · split at ht
      · split at ht <;> first | exact verdict _ _ ht | exact no rfl ht
      · split at ht <;> first | exact verdict _ _ ht | exact no rfl ht
      · exact verdict _ _ ht
      · exact hn ht
    · exact hn ht
  | stop | lost =>
    simp only [step] at ht; split at ht <;> first | exact (hn ht).elim | exact (no stopped ht).elim
  | back =>
    simp only [step] at ht
    split at ht
    · exact (hn ht).elim
    · exact (no stopped ht).elim
  | quitCancel => exact (no stopped ht).elim
  | quitStop =>
    simp only [step] at ht
    split at ht
    · rename_i hs; rw [hs] at stopped; exact (no stopped ht).elim
    · exact (hn ht).elim
  | started =>
    simp only [step] at ht
    split at ht
    · split at ht
      · exact (no rfl ht).elim
      · rw [(same_finallyArm _ _).dropped] at ht; exact (no rfl ht).elim
    · exact (hn ht).elim
  | resynced op ok =>
    simp only [step] at ht
    split at ht
    · split at ht <;> rw [(same_finallyArm _ _).dropped] at ht <;> exact (no rfl ht).elim
    · split at ht <;> exact (no rfl ht).elim
  | _ =>
    simp only [step] at ht
    exfalso
    repeat' split at ht
    all_goals exact no rfl ht

/-- A take in the song stays there, and a file that is left stays, whatever
comes. -/
theorem stays (s : State) (es : List Event) :
    s.song <:+ (run s es).song ∧ s.left <:+ (run s es).left := by
  have : Grows s (run s es) := by
    induction es generalizing s with
    | nil => exact (Same.grows ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩)
    | cons e es ih => exact (grows_step s e).trans (ih _)
  exact ⟨this.song, this.left⟩

/-- Stop, a Back, a quit and a lost microphone all end the take that records in
the same way: it lands. -/
theorem every_end_lands_the_take {s : State} (h : Reachable s) {t : Nat}
    (ht : s.records = some t) (hd : s.disposed = false) (e : Event)
    (he : e = .stop ∨ e = .back ∨ e = .quitCancel ∨ e = .quitStop ∨ e = .lost) :
    (step s e).landing = some t := by
  have hl : s.leaving = false := by
    cases hl : s.leaving with
    | false => rfl
    | true => rw [(h.silent hl).1] at ht; cases ht
  rcases he with rfl | rfl | rfl | rfl | rfl <;>
    simp [step, State.stopTake, State.landing, State.settle, *]

/-- Nothing else ends a take: only those, the page's end, and the failure of the
players to come in step for this very take. That of an earlier one, which can
come as late, doesn't. -/
theorem nothing_else_ends_a_take {s : State} (h : Reachable s) {t : Nat}
    (ht : s.records = some t) (e : Event) (hn : (step s e).records ≠ some t) :
    (e = .stop ∨ e = .back ∨ e = .quitCancel ∨ e = .quitStop ∨ e = .lost ∨ e = .dispose) ∨
      e = .resynced t false := by
  obtain ⟨_, _, hc⟩ := h.core
  cases e with
  | stop | back | quitCancel | quitStop | lost | dispose => simp
  | resynced op ok =>
    refine .inr ?_
    simp only [step] at hn
    split at hn
    · rename_i hr
      split at hn
      · rename_i hg
        obtain ⟨y, rfl, _, hy⟩ := hc.resyncing hr
        rw [hy] at hg
        simp only [Bool.not_eq_true', Bool.and_eq_true, decide_eq_true_eq] at hg
        obtain ⟨⟨h1, _⟩, h2⟩ := hg
        rw [h.gens.own t ht y (List.mem_of_find?_eq_some hy) h2, h1]
      · rw [(same_finallyArm _ _).records] at hn; exact absurd ht hn
    · split at hn <;> exact absurd ht hn
  | started =>
    refine absurd ?_ hn
    simp only [step]
    split
    · split
      · exact ht
      · rw [(same_finallyArm _ _).records]; exact ht
    · exact ht
  | sounds yes =>
    refine absurd ?_ hn
    rcases hc.now.busy (.inl (by simp [ht])) with ⟨_, hj, _⟩ | ⟨_, _, _, hj, _⟩ <;>
      simp only [step, hj] <;> exact ht
  | read r there =>
    refine absurd ?_ hn
    simp only [step, hc.no_stop ht]; exact ht
  | saved ok kept there =>
    refine absurd ?_ hn
    simp only [step, hc.no_stop ht]; exact ht
  | _ =>
    refine absurd ?_ hn
    simp only [step]
    repeat' split
    all_goals exact ht

/-- A second press of REC or Stop does nothing more. -/
theorem a_second_press_does_nothing {s : State} (h : Reachable s) :
    step (step s .record) .record = step s .record ∧
      step (step s .stop) .stop = step s .stop := by
  constructor
  · by_cases hg : (s.disposed || s.records.isSome || s.starting || s.stopping || s.leaving ||
        s.editing) = true
    · simp only [step, hg, if_true]
    · have : step s .record = { s with
        nextOp := s.nextOp + 1
        starts := s.starts ++ [{ op := s.nextOp }]
        latest := some s.nextOp
        job := some { op := s.nextOp } } := by simp only [step]; rw [if_neg hg]
      rw [this]
      simp [step, State.starting]
  · have again (s' : State) (h1 : s'.records = none) (h2 : s'.micStarting = false) :
        step s' .stop = s' := by simp [step, State.stopTake, h1, h2]
    by_cases hd : s.disposed = true
    · simp [step, hd]
    · have e : step s .stop = s.stopTake.1 := by simp only [step]; rw [if_neg hd]
      rw [e]
      obtain ⟨old, now, h⟩ := h.core
      unfold State.stopTake
      split
      · rename_i t ht
        refine again _ rfl ?_
        rcases h.now.busy (.inl (by simp [ht])) with ⟨_, hj, _⟩ | ⟨_, _, _, hj, _⟩ <;>
          simp [State.micStarting, hj]
      · rename_i ht
        split
        · refine again _ ht ?_
          cases hj : s.job <;> simp [State.micStarting, hj]
        · rename_i hm
          exact again _ ht (by simpa using hm)

/-- A take goes into the lane of its setup, whatever is selected since; and
that lane is fixed once. -/
theorem lands_in_its_own_lane {s : State} (h : Reachable s) {t : Nat} {lane : Lane}
    (hs : (t, some lane) ∈ s.song) :
    (t, lane) ∈ s.aims ∧ ∀ lane', (t, lane') ∈ s.aims → lane' = lane := by
  obtain ⟨_, _, hc⟩ := h.core
  have hl := hc.takes.song t lane hs
  refine ⟨hl, fun lane' hl' => ?_⟩
  have := h.fixed.once
  generalize s.aims = l at *
  induction l with
  | nil => cases hl
  | cons p ps ih =>
    obtain ⟨hn, hd⟩ := List.nodup_cons.1 this
    rcases List.mem_cons.1 hl with e | hm <;> rcases List.mem_cons.1 hl' with e' | hm'
    · rw [← e] at e'; exact (Prod.mk.inj e').2
    · exact absurd (List.mem_map_of_mem (f := (·.1)) hm') (by rw [← e] at hn; exact hn)
    · exact absurd (List.mem_map_of_mem (f := (·.1)) hm) (by rw [← e'] at hn; exact hn)
    · exact ih hm hm' hd

/-- The lane of a take is the one selected at its setup; with none selected, one
made for it. -/
theorem aimed_at_its_setup {s : State} (h : Reachable s) {op : Nat} {c : Bool}
    (hj : s.job = some { op, phase := .setup, cancelled := c }) :
    (s.starts.any (·.creating) = false → ∀ selected, (step s (.setUp selected)).aims =
      selected.toList.map (op, ·) ++ s.aims) ∧
    (s.starts.any (·.creating) = true →
      (step s (.created true)).aims = (op, .made op) :: s.aims) := by
  obtain ⟨old, now, h⟩ := h.core
  obtain ⟨x, rfl, rfl, _⟩ := h.job_start hj
  constructor
  · intro hc selected
    have hn := h.now
    rw [hj] at hn
    obtain ⟨_, _, _, _, _, _, hh, hr, _⟩ := hn
    have hc' : (s.onStart x.op ({ · with setUp := true })).starts.any (·.creating) = false := by
      rw [h.any_creating] at hc
      rw [h.onStart rfl, List.any_append, any_older fun x hx => (h.parked x hx).2.2.1]
      simpa using hc
    have ht : (s.onStart x.op ({ · with setUp := true })).recordTarget selected = selected := by
      unfold State.recordTarget
      rw [hc']
      simp [State.onStart, hh, hr]
    simp only [step, hj, hc]
    rw [if_neg (by simp), ht]
    cases selected <;> rfl
  · intro hc
    obtain ⟨y, hy⟩ := Option.isSome_iff_exists.1 (List.find?_isSome.2
      (by simpa using hc : ∃ x, x ∈ s.starts ∧ x.creating = true))
    obtain ⟨e, _⟩ := h.creating hy
    cases e
    simp only [step, hy, if_true]
    rfl

/-- Only a lane that was made for a start is taken back, and only when that
start never got a take: it is empty. -/
theorem takes_back_only_an_empty_lane {s : State} (h : Reachable s) {op : Nat} {lane : Lane}
    (hd : (op, lane) ∈ s.discarded) : lane = .made op ∧ op ∉ s.recorded := by
  obtain ⟨_, _, h⟩ := h.core
  exact ⟨(h.takes.discarded op lane hd).1, (h.takes.discarded op lane hd).2.1⟩

/-- When the page leaves, nothing records, and no start is under way that could
still begin to. -/
theorem never_leaves_over_a_take {s : State} (h : Reachable s) (e : Event)
    (hl : (step s e).leaves ≠ s.leaves) :
    (step s e).records = none ∧
      ∀ j, (step s e).job = some j → j.cancelled = true ∨ ∃ o, j.phase = .ended o := by
  obtain ⟨_, _, hc⟩ := h.core
  cases hq : s.leaving with
  | true => exact silent_step hc hq (h.silent hq) e
  | false =>
    by_cases he : e = .back
    · subst he; exact silent_back hc (.inr hl) hq
    · exact absurd (stays_open h.waits hq e he).1 hl

/-- A Back or a quit that ended a take goes on only once that is in the song, or
its file left (or deleted, as no recording): whatever comes, until then it
waits. -/
theorem a_back_or_a_quit_waits_for_its_take {s : State} (h : Reachable s) {t : Nat}
    (ht : s.records = some t) (hd : s.disposed = false) (e : Event)
    (he : e = .back ∨ e = .quitCancel ∨ e = .quitStop) (es : List Event) :
    (∃ w ∈ (run (step s e) es).waiters, w.stopOp = some s.nextOp) ∨
      t ∈ (run (step s e) es).song.map (·.1) ∨ t ∈ (run (step s e) es).left ∨
      t ∈ (run (step s e) es).dropped := by
  have hl : s.leaving = false := by
    cases hl : s.leaving with
    | false => rfl
    | true => rw [(h.silent hl).1] at ht; cases ht
  -- The stop that lands it is the one that the press made.
  have after : ∀ s' : State, Reachable s' → Awaited s.nextOp s' → t ∈ s'.recorded →
      s'.records ≠ some t → (∀ x, s'.stop = some x → x.take = t → x.op = s.nextOp) →
      (∃ w ∈ (run s' es).waiters, w.stopOp = some s.nextOp) ∨
        t ∈ (run s' es).song.map (·.1) ∨ t ∈ (run s' es).left ∨ t ∈ (run s' es).dropped := by
    induction es with
    | nil =>
      intro s' h' ha hr h1 h2
      by_cases hs : s'.stopRuns (some s.nextOp) = true
      · exact .inl (ha.waits hs)
      · refine .inr (every_take_ends_somewhere h' hr h1 fun hx => hs ?_)
        unfold State.landing at hx
        split at hx
        · rename_i x hx'
          split at hx
          · cases hx
          · simp [State.stopRuns, hx', h2 x hx' (Option.some.inj hx)]
        · cases hx
    | cons e' es ih =>
      intro s' h' ha hr h1 h2
      obtain ⟨_, _, hc'⟩ := h'.core
      have hn := near_step hc' e'
      refine ih (step s' e') (h'.step e') (awaited_step ha e')
        ((grows_step s' e').recorded.subset hr) ?_ ?_
      · intro ht'
        rcases hn.records t ht' with h3 | h3
        · exact h1 h3
        · exact h3 hr
      · intro x' hx' ht'
        rcases hn.stop x' hx' with ⟨x, hx, e1, e2⟩ | ⟨h3, _⟩
        · rw [e1]; exact h2 x hx (e2 ▸ ht')
        · rw [ht'] at h3; exact absurd h3 h1
  obtain ⟨_, _, hc⟩ := h.core
  have hr := (hc.takes.records t ht).2.1
  have hst : s.stopTake = ({ s with
      records := none
      stopping := true
      nextOp := s.nextOp + 1
      stop := some { op := s.nextOp, take := t } }, some s.nextOp) := by
    simp only [State.stopTake, ht]
  have waits (l : Bool) (w : Waiter) (hw : w.stopOp = some s.nextOp) :
      Awaited s.nextOp { s.stopTake.1 with leaving := l, waiters := s.waiters ++ [w] } := by
    refine ⟨by rw [hst]; exact Nat.lt_succ_self _, fun _ => ⟨w, ?_, hw⟩⟩
    simp
  refine after (step s e) (h.step e) ?_ ?_ ?_ ?_
  · rcases he with rfl | rfl | rfl
    · simp only [step, hd, hl]
      have := awaited_settle (waits true (.leave (some s.nextOp) s.latest) rfl)
      simpa [hst] using this
    · have := awaited_settle (waits s.leaving (.quitCancel (some s.nextOp) s.latest none) rfl)
      simpa [step, hst] using this
    · have := awaited_settle (waits s.leaving (.quitStop s.nextOp) rfl)
      simpa [step, hst, ht] using this
  · exact (grows_step s e).recorded.subset hr
  · rcases he with rfl | rfl | rfl <;> simp [step, hst, hd, hl, ht, State.settle]
  · rcases he with rfl | rfl | rfl <;> simp [step, hst, hd, hl, ht, State.settle]

/-- Answers as they are awaited, whatever each of them says. -/
def Answers : State → List Event → Prop
  | _, [] => True
  | s, e :: es => owes s e = true ∧ Answers (step s e) es

/-- Nothing is under way (a take may be recording), and nobody waits. -/
structure AtRest (s : State) : Prop where
  starts : s.starts = []
  job : s.job = none
  stop : s.stop = none
  waiters : s.waiters = []
  leaving : s.leaving = false
  stopping : s.stopping = false
  starting : s.starting = false

theorem at_rest {s : State} (h : Reachable s) (hn : ∀ e, owes s e = false) : AtRest s := by
  have hw := h.waits
  obtain ⟨old, now, h⟩ := h.core
  have : s.starts = [] ∧ s.stop = none ∧ s.job = none := by
    refine ⟨?_, ?_, ?_⟩
    all_goals
      apply Classical.byContradiction
      intro hc
      obtain ⟨e, he⟩ := awaits h (by simp [hc])
      rw [hn] at he; cases he
  obtain ⟨h1, h2, h3⟩ := this
  have hwaiters : s.waiters = [] := by
    apply List.eq_nil_iff_forall_not_mem.2
    intro w hm
    have run (op) : s.stopRuns op = false ∧ s.startRuns op = false := by
      cases op <;> simp [State.stopRuns, State.startRuns, State.start?, h1, h2]
    have := hw.each w hm
    cases w <;> simp [Waiting, run] at this
  have hl : s.leaving = false := by
    have := hw.one
    rw [hwaiters] at this
    cases hq : s.leaving <;> simp [hq, leavers] at this ⊢
  have hnow := h.now
  rw [h3] at hnow
  have hs := h.starts
  rw [h1] at hs
  cases now with
  | some x => simp at hs
  | none =>
    refine ⟨h1, h3, h2, hwaiters, hl, by rw [h.takes.stopping, h2]; rfl, ?_⟩
    simp [State.starting, State.micStarting, h1, h3, hnow.2]

theorem editing_step {s : State} {e : Event} (ho : owes s e = true) :
    (step s e).editing = s.editing := by
  cases e with
  | started =>
    simp only [step]
    split
    · split
      · rfl
      · rw [(same_finallyArm _ _).editing]; rfl
    · rfl
  | resynced op ok =>
    simp only [step]
    split
    · split <;> rw [(same_finallyArm _ _).editing]
    · split <;> rfl
  | read r there =>
    simp only [step]
    split
    · split
      · split <;> first | rfl | rw [(same_endFinalize _ _).editing]
      · rfl
    · rfl
  | saved ok kept there =>
    simp only [step, State.verdict]
    repeat' split
    all_goals first | rfl | rw [(same_endFinalize _ _).editing]
  | record | stop | back | quitCancel | quitStop | lost | dispose | edit => cases ho
  | _ =>
    simp only [step]
    repeat' split
    all_goals rfl

/-- No state from which nothing goes on: however the answers come and whatever
they say (a disk that fails, a microphone that never sounds), they are few, and
after the last nothing is under way, and every Back and quit has gone on. (A
stopped take waits for an edit's end first.) -/
theorem comes_to_rest {s : State} (h : Reachable s) (he : s.editing = false) {es : List Event}
    (ha : Answers s es) :
    es.length ≤ s.weight ∧ ((∀ e, owes (run s es) e = false) → AtRest (run s es)) := by
  refine ⟨?_, at_rest (h.run es)⟩
  induction es generalizing s with
  | nil => exact Nat.zero_le _
  | cons e es ih =>
    obtain ⟨old, now, hc⟩ := h.core
    have h1 := lighter hc e ha.1 fun _ => he
    have h2 := ih (h.step e) (by rw [editing_step ha.1, he]) ha.2
    simp only [List.length_cons]; omega

/-- And whatever is not at rest awaits an answer. -/
theorem goes_on {s : State} (h : Reachable s) (hn : ¬ AtRest s) : ∃ e, owes s e = true := by
  apply Classical.byContradiction
  intro hc
  exact hn (at_rest h fun e => by simpa using fun he => hc ⟨e, he⟩)

/-- At rest, REC opens the microphone. -/
theorem rec_works_again {s : State} (h : AtRest s) (hr : s.records = none)
    (he : s.editing = false) (hd : s.disposed = false) :
    (step s .record).job = some { op := s.nextOp } := by
  simp [step, h.starting, h.stopping, h.leaving, hr, he, hd]

/-! ## Courses, for each of them -/

/-- REC with no lane selected, until the take records: start [op]. -/
def armed (op : Nat) : List Event :=
  [.record, .granted true, .setUp none, .created true, .sounds true, .started, .resynced op true]

/-- And a stopped take's way into the song. -/
def landed : List Event := [.placed, .read .clean true, .saved true true true]

/-- A take: while it records, while it lands, and in its lane at the end. -/
example : (run fresh (armed 1)).records = some 1 ∧
    (run fresh (armed 1 ++ [.stop])).landing = some 1 ∧
    (run fresh (armed 1 ++ [.stop] ++ landed)).song = [(1, some (.made 1))] := by decide

example : let s := run fresh (armed 1 ++ [.stop] ++ landed)
    AtRest s ∧ s.records = none ∧ (step s .record).job = some { op := s.nextOp } :=
  ⟨⟨rfl, rfl, rfl, rfl, rfl, rfl, by decide⟩, rfl, by decide⟩

/-- Every answer of it is awaited, and there are no more. -/
example : Answers (run fresh (armed 1 ++ [.stop])) landed ∧
    (run fresh (armed 1 ++ [.stop])).weight = 7 := by
  simp only [Answers, landed]; decide

/-- Another lane is selected after the setup: the take goes where it was to. -/
example : (run fresh ([.record, .granted true, .setUp (some (.had 1)), .setUp (some (.had 2)),
    .sounds true, .started, .stop, .setUp (some (.had 2))] ++ landed)).song =
      [(1, some (.had 1))] := by decide

/-- Stop while the lane is being made: it is taken back, and a Back pressed
then leaves once that is done. -/
example : let s := run fresh [.record, .granted true, .setUp none, .stop, .back, .created true,
      .sounds true, .started]
    s.discarded = [(1, .made 1)] ∧ s.leaves = 0 ∧ (step s (.discarded 1)).leaves = 1 ∧
      AtRest (step s (.discarded 1)) :=
  ⟨by decide, by decide, by decide, ⟨by decide, by decide, by decide, by decide, by decide,
    by decide, by decide⟩⟩

/-- The song can't be saved, three times over; the take can't be read; it holds
no recording; the page goes while it records. -/
example : (run fresh (armed 1 ++ [.stop, .placed, .read .clean true, .saved false false true,
      .saved true false true, .saved false false true])).left = [1] ∧
    (run fresh (armed 1 ++ [.stop, .placed, .read .threw true])).left = [1] ∧
    (run fresh (armed 1 ++ [.stop, .placed, .read .unreadable true])).dropped = [1] ∧
    (run fresh (armed 1 ++ [.dispose])).left = [1] := by decide

/-- A quit while a take records waits until it is in the song. -/
example : (run fresh (armed 1 ++ [.quitStop] ++ landed.dropLast)).waiters = [.quitStop 2] ∧
    (run fresh (armed 1 ++ [.quitStop] ++ landed)).waiters = [] := by decide

/-- A take is stopped while its start still waits for the players, and the next
is being started when that comes to its end: the first leaves the lane made
for the second alone, and a quit still waits for the second's end. (Before
this was proved, start 1 took that lane back.) -/
def acrossAStop : State :=
  run fresh ([.record, .granted true, .setUp (some (.had 1)), .sounds true, .started, .stop] ++
    landed ++ [.record, .granted true, .setUp none, .created true, .resynced 1 true])

example : acrossAStop.discarded = [] ∧ (acrossAStop.start? 3).isSome ∧
    (run acrossAStop ([.sounds true, .started, .resynced 3 true, .stop] ++ landed)).song =
      [(3, some (.made 3)), (1, some (.had 1))] ∧
    (step acrossAStop .quitCancel).waiters = [.quitCancel none (some 3) (some (some 3))] := by
  decide

/-- The players fail to come in step for a stopped take while the next one
records: that one goes on. Its own failure ends it, and its file is left. -/
example : let s := run fresh ([.record, .granted true, .setUp (some (.had 1)), .sounds true,
      .started, .stop] ++ landed ++ [.record, .granted true, .setUp (some (.had 1)), .sounds true,
      .started])
    (step s (.resynced 1 false)).records = some 3 ∧
      (step s (.resynced 3 false)).records = none ∧ (step s (.resynced 3 false)).left = [3] := by
  decide

/-- REC while a Back still waits for the last take's start does nothing. (It
began a take, and the page then left over it.) -/
example : let s := run fresh ([.record, .granted true, .setUp (some (.had 1)), .sounds true,
      .started, .back] ++ landed)
    s.leaving = true ∧ s.leaves = 0 ∧ step s .record = s ∧
      (step s (.resynced 1 true)).leaves = 1 := by decide

end Vocara.Recording
