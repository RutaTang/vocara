/-!
# Solo keeps the way to the master open, and no routing feeds itself

Mirrors `vocara_app`'s `mixer_controller.rs`: `compute_audible`,
`reachable_buses`, `resolve_solo`, `bus_route_would_cycle` and the routing
edits that ask it. A take or a bus goes on to the bus its output names (the
master, where it names none or one that is not there) and to those it sends
to.

* `walk_ends`, `guard_ends`: both walks through the buses end, whatever loops
  the routing has (a merge of two devices' edits can make one).
* `mem_reachable`: the first finds the buses reached by any chain of outputs
  and sends, and no other.
* `nothing_soloed`, `track_heard_iff`, `bus_heard_iff`: what a solo leaves.
* `track_to_master`, `bus_to_master`: where no bus feeds itself, whatever a
  solo leaves is heard on to the master.
* `guard_iff`: the guard refuses the routes that close a loop, and no other.
* `edit_acyclic`, `made_acyclic`: no routing made in the app has a loop.

Not modelled: the sound (gains, inserts, the engine's own order of the buses),
the mutes on top of a solo but for `audible_iff`, and the walk that measures
the loudest way to a bus for the lanes' drawings (`route_gain_to_bus`), whose
gains are floating point; a test runs it on looped routings.
-/

namespace Vocara.Mixer

/-! ## The model -/

/-- `SEND_OFF_DB`: a send at this level or below routes nothing. -/
def sendOff : Int := -120

/-- `TrackSend`, its level in whole dB. -/
structure Send where
  to : Nat
  level : Int
  deriving Repr, DecidableEq

/-- `FxBus`, as far as routing goes. -/
structure Bus where
  id : Nat
  soloed : Bool
  output : Option Nat
  sends : List Send
  deriving Repr, DecidableEq

/-- `AudioTrack`, as far as routing goes. -/
structure Track where
  id : Nat
  soloed : Bool
  output : Option Nat
  sends : List Send
  deriving Repr, DecidableEq

/-- `compute_audible`. -/
def computeAudible (soloed muted anySolo : Bool) : Bool :=
  (if anySolo then soloed else true) && !muted

/-- `buses_by_id`: a later bus wins a duplicate id. -/
def byId (buses : List Bus) (id : Nat) : Option Bus := buses.reverse.find? (·.id == id)

/-- Where a source goes on to: its output, and its sends that are not off. -/
def ways (output : Option Nat) (sends : List Send) : List Nat :=
  output.toList ++ (sends.filter fun s => decide (s.level > sendOff)).map (·.to)

/-- The buses found, and of them those whose own ways are still to be
followed (the last found first). -/
structure Walk where
  seen : List Nat
  queue : List Nat
  deriving Repr, DecidableEq

/-- `visit`: a bus that is there and was not found yet. -/
def visit (buses : List Bus) (w : Walk) (id : Nat) : Walk :=
  if (byId buses id).isSome ∧ id ∉ w.seen then ⟨id :: w.seen, id :: w.queue⟩ else w

/-- One round of `while let Some(id) = queue.pop()`. -/
def round (buses : List Bus) (w : Walk) : Walk :=
  match w.queue with
  | [] => w
  | id :: rest =>
    match byId buses id with
    | some b => (ways b.output b.sends).foldl (visit buses) ⟨w.seen, rest⟩
    | none => ⟨w.seen, rest⟩

def rounds (buses : List Bus) : Nat → Walk → Walk
  | 0, w => w
  | n + 1, w => rounds buses n (round buses w)

def startWalk (buses : List Bus) (output : Option Nat) (sends : List Send) : Walk :=
  (ways output sends).foldl (visit buses) ⟨[], []⟩

/-- `reachable_buses`: the loop runs until nothing is queued, which it is
after as many rounds as there are buses (`walk_ends`). -/
def reachable (buses : List Bus) (output : Option Nat) (sends : List Send) : List Nat :=
  (rounds buses buses.length (startWalk buses output sends)).seen

/-- `SoloResolution`. -/
structure Solo where
  anySolo : Bool
  tracks : List Nat
  buses : List Nat
  deriving Repr, DecidableEq

def Solo.trackIn (s : Solo) (id : Nat) : Bool := !s.anySolo || s.tracks.contains id
def Solo.busIn (s : Solo) (id : Nat) : Bool := !s.anySolo || s.buses.contains id

/-- `resolve_solo`. -/
def resolveSolo (tracks : List Track) (buses : List Bus) : Solo :=
  let soloedBuses := (buses.filter (·.soloed)).map (·.id)
  if !(tracks.any (·.soloed) || !soloedBuses.isEmpty) then ⟨false, [], []⟩
  else
    let heard := tracks.filter fun t =>
      let feeds := (reachable buses t.output t.sends).any soloedBuses.contains
      computeAudible (t.soloed || feeds) false true
    { anySolo := true
      tracks := heard.map (·.id)
      buses := heard.flatMap (fun t => reachable buses t.output t.sends) ++
        soloedBuses.flatMap fun id => id ::
          match byId buses id with
          | some b => reachable buses b.output b.sends
          | none => [] }

/-! ## What it is to reach a bus -/

/-- Bus `a` passes what it plays on to bus `b`. -/
def Feeds (buses : List Bus) (a b : Nat) : Prop :=
  ∃ bus, byId buses a = some bus ∧ b ∈ ways bus.output bus.sends ∧ (byId buses b).isSome

/-- By any chain of outputs and sends, or none: from `a` to `b`. -/
inductive Carries (buses : List Bus) : Nat → Nat → Prop
  | here (a) : Carries buses a a
  | on {a b c} : Feeds buses a b → Carries buses b c → Carries buses a c

/-- A source with this output and these sends is heard in bus `b`. -/
def Reaches (buses : List Bus) (output : Option Nat) (sends : List Send) (b : Nat) : Prop :=
  ∃ a ∈ ways output sends, (byId buses a).isSome ∧ Carries buses a b

theorem Carries.then {buses : List Bus} {a b c : Nat} (h : Carries buses a b)
    (hb : Feeds buses b c) : Carries buses a c := by
  induction h with
  | here a => exact .on hb (.here c)
  | on h _ ih => exact .on h (ih hb)

/-! ## The walk -/

theorem byId_id {buses : List Bus} {id : Nat} {b : Bus} (h : byId buses id = some b) :
    b.id = id ∧ b ∈ buses := by
  have h1 := List.find?_some h
  have h2 := List.mem_of_find?_eq_some h
  simp only [beq_iff_eq] at h1
  exact ⟨h1, List.mem_reverse.mp h2⟩

theorem byId_isSome {buses : List Bus} {id : Nat} :
    (byId buses id).isSome ↔ ∃ b ∈ buses, b.id = id := by
  simp [byId]

/-- What every walk keeps to: it finds each bus once, all of them there; the
queued ones are found; and of `n` rounds, each followed one of the found. -/
structure Sound (buses : List Bus) (n : Nat) (w : Walk) : Prop where
  once : w.seen.Nodup
  there : ∀ id ∈ w.seen, (byId buses id).isSome
  queued : ∀ id ∈ w.queue, id ∈ w.seen
  count : n + w.queue.length = w.seen.length

theorem visit_sound {buses : List Bus} {n : Nat} {w : Walk} (h : Sound buses n w) (id : Nat) :
    Sound buses n (visit buses w id) := by
  unfold visit
  split
  · rename_i hv
    refine ⟨List.nodup_cons.mpr ⟨hv.2, h.once⟩, ?_, ?_, ?_⟩
    · intro x hx
      rcases List.mem_cons.mp hx with rfl | hx
      · exact hv.1
      · exact h.there x hx
    · intro x hx
      rcases List.mem_cons.mp hx with rfl | hx
      · exact List.mem_cons_self ..
      · exact List.mem_cons_of_mem _ (h.queued x hx)
    · have := h.count
      simp only [List.length_cons]; omega
  · exact h

theorem visits_sound {buses : List Bus} {n : Nat} (ids : List Nat) {w : Walk}
    (h : Sound buses n w) : Sound buses n (ids.foldl (visit buses) w) := by
  induction ids generalizing w with
  | nil => exact h
  | cons id ids ih => exact ih (visit_sound h id)

theorem round_sound {buses : List Bus} {n : Nat} {w : Walk} (h : Sound buses n w)
    (hq : w.queue ≠ []) : Sound buses (n + 1) (round buses w) := by
  obtain ⟨seen, queue⟩ := w
  cases queue with
  | nil => exact absurd rfl hq
  | cons id rest =>
    have popped : Sound buses (n + 1) ⟨seen, rest⟩ := by
      refine ⟨h.once, h.there, fun x hx => h.queued x (List.mem_cons_of_mem _ hx), ?_⟩
      have := h.count
      simp only [List.length_cons] at this ⊢; omega
    simp only [round]
    split
    · exact visits_sound _ popped
    · exact popped

/-- A list of distinct numbers, all in another, is no longer than it. -/
theorem nodup_length_le (l m : List Nat) (hl : l.Nodup) (h : ∀ x ∈ l, x ∈ m) :
    l.length ≤ m.length := by
  induction l generalizing m with
  | nil => simp
  | cons x xs ih =>
    obtain ⟨hx, hxs⟩ := List.nodup_cons.mp hl
    have hm := h x (List.mem_cons_self ..)
    have := ih (m.erase x) hxs (fun y hy => (List.mem_erase_of_ne
      (by rintro rfl; exact hx hy)).mpr (h y (List.mem_cons_of_mem _ hy)))
    rw [List.length_erase_of_mem hm] at this
    have := List.length_pos_of_mem hm
    simp only [List.length_cons]; omega

theorem sound_bound {buses : List Bus} {n : Nat} {w : Walk} (h : Sound buses n w) :
    w.seen.length ≤ buses.length := by
  have := nodup_length_le w.seen (buses.map (·.id)) h.once (by
    intro x hx
    obtain ⟨b, hb, rfl⟩ := byId_isSome.mp (h.there x hx)
    exact List.mem_map_of_mem hb)
  simpa using this

theorem round_empty (buses : List Bus) (w : Walk) (h : w.queue = []) : round buses w = w := by
  simp [round, h]

theorem rounds_empty (buses : List Bus) (n : Nat) (w : Walk) (h : w.queue = []) :
    rounds buses n w = w := by
  induction n with
  | zero => rfl
  | succ n ih => rw [rounds, round_empty buses w h, ih]

theorem startWalk_sound (buses : List Bus) (output : Option Nat) (sends : List Send) :
    Sound buses 0 (startWalk buses output sends) :=
  visits_sound _ ⟨List.nodup_nil, by simp, by simp, rfl⟩

/-- **The walk ends, cycles or not**: after as many rounds as there are buses
nothing is queued any more, and what it found stays as it is. -/
theorem walk_ends (buses : List Bus) (output : Option Nat) (sends : List Send) :
    (rounds buses buses.length (startWalk buses output sends)).queue = [] := by
  -- After `n` more rounds nothing is queued, or `n` more buses were followed.
  have go : ∀ (n m : Nat) (w : Walk), Sound buses m w →
      (rounds buses n w).queue = [] ∨ Sound buses (m + n) (rounds buses n w) := by
    intro n
    induction n with
    | zero => intro m w h; exact Or.inr h
    | succ n ih =>
      intro m w h
      by_cases hq : w.queue = []
      · left; rw [rounds_empty buses _ w hq]; exact hq
      · have := ih (m + 1) (round buses w) (round_sound h hq)
        rw [show m + (n + 1) = m + 1 + n by omega]
        exact this
  rcases go buses.length 0 _ (startWalk_sound buses output sends) with h | h
  · exact h
  · have h1 := sound_bound h
    have h2 := h.count
    exact List.eq_nil_of_length_eq_zero (by omega)

/-! ### What the walk finds -/

/-- Everything found is reached from the start; and every way of a bus found
is found too, or the bus is still queued. -/
structure Exact (buses : List Bus) (starts : List Nat) (w : Walk) : Prop where
  reached : ∀ x ∈ w.seen, ∃ a ∈ starts, (byId buses a).isSome ∧ Carries buses a x
  closed : ∀ x ∈ w.seen, x ∉ w.queue → ∀ y, Feeds buses x y → y ∈ w.seen

theorem mem_visits (buses : List Bus) (ids : List Nat) (w : Walk) (x : Nat) :
    x ∈ (ids.foldl (visit buses) w).seen ↔ x ∈ w.seen ∨ (x ∈ ids ∧ (byId buses x).isSome) := by
  induction ids generalizing w with
  | nil => simp
  | cons id ids ih =>
    rw [List.foldl_cons, ih]
    unfold visit
    split
    · rename_i h
      simp only [List.mem_cons]
      constructor
      · rintro ((rfl | h1) | h1)
        · exact Or.inr ⟨Or.inl rfl, h.1⟩
        · exact Or.inl h1
        · exact Or.inr ⟨Or.inr h1.1, h1.2⟩
      · rintro (h1 | ⟨rfl | h1, h2⟩)
        · exact Or.inl (Or.inr h1)
        · exact Or.inl (Or.inl rfl)
        · exact Or.inr ⟨h1, h2⟩
    · rename_i h
      simp only [List.mem_cons]
      constructor
      · rintro (h1 | h1)
        · exact Or.inl h1
        · exact Or.inr ⟨Or.inr h1.1, h1.2⟩
      · rintro (h1 | ⟨rfl | h1, h2⟩)
        · exact Or.inl h1
        · exact Or.inl (Classical.byContradiction fun hn => h ⟨h2, hn⟩)
        · exact Or.inr ⟨h1, h2⟩

/-- What a visit adds is queued; what was queued stays so. -/
theorem queue_visits (buses : List Bus) (ids : List Nat) (w : Walk) (x : Nat) :
    x ∈ (ids.foldl (visit buses) w).seen → x ∈ (ids.foldl (visit buses) w).queue ∨ x ∈ w.seen := by
  induction ids generalizing w with
  | nil => exact Or.inr
  | cons id ids ih =>
    intro h
    rw [List.foldl_cons] at h ⊢
    rcases ih _ h with h | h
    · exact Or.inl h
    · unfold visit at h ⊢
      split at h
      · rename_i hv
        rw [if_pos hv]
        rcases List.mem_cons.mp h with rfl | h
        · left; exact stays _ _ _ (List.mem_cons_self ..)
        · exact Or.inr h
      · exact Or.inr h
where
  stays (ids : List Nat) (w : Walk) (x : Nat) (h : x ∈ w.queue) :
      x ∈ (ids.foldl (visit buses) w).queue := by
    induction ids generalizing w with
    | nil => exact h
    | cons id ids ih =>
      refine ih _ ?_
      unfold visit
      split
      · exact List.mem_cons_of_mem _ h
      · exact h

theorem startWalk_exact (buses : List Bus) (output : Option Nat) (sends : List Send) :
    Exact buses (ways output sends) (startWalk buses output sends) := by
  constructor
  · intro x hx
    rcases (mem_visits ..).mp hx with h | h
    · simp at h
    · exact ⟨x, h.1, h.2, .here x⟩
  · intro x hx hq
    rcases queue_visits _ _ _ _ hx with h | h
    · exact absurd h hq
    · simp at h

theorem round_exact {buses : List Bus} {n : Nat} {starts : List Nat} {w : Walk}
    (hs : Sound buses n w) (h : Exact buses starts w) : Exact buses starts (round buses w) := by
  obtain ⟨seen, queue⟩ := w
  cases queue with
  | nil => exact h
  | cons id rest =>
    have hid := hs.queued id (List.mem_cons_self ..)
    obtain ⟨b, hb⟩ := Option.isSome_iff_exists.mp (hs.there id hid)
    simp only [round, hb]
    constructor
    · intro x hx
      rcases (mem_visits ..).mp hx with hx | ⟨hx, hx'⟩
      · exact h.reached x hx
      · obtain ⟨a, ha, ha', hc⟩ := h.reached id hid
        exact ⟨a, ha, ha', hc.then ⟨b, hb, hx, hx'⟩⟩
    · intro x hx hq y hy
      rw [mem_visits]
      rcases queue_visits _ _ _ _ hx with hx' | hx'
      · exact absurd hx' hq
      · by_cases e : x = id
        · subst e
          obtain ⟨b', hb', hy1, hy2⟩ := hy
          rw [hb] at hb'; cases hb'
          exact Or.inr ⟨hy1, hy2⟩
        · refine Or.inl (h.closed x hx' ?_ y hy)
          intro hm
          rcases List.mem_cons.mp hm with hm | hm
          · exact e hm
          · exact hq (queue_visits.stays buses _ _ _ hm)

/-- **The walk finds exactly the buses the source reaches**, by any chain of
outputs and sends that are not turned off. -/
theorem mem_reachable (buses : List Bus) (output : Option Nat) (sends : List Send) (x : Nat) :
    x ∈ reachable buses output sends ↔ Reaches buses output sends x := by
  have go : ∀ (n m : Nat) (w : Walk), Sound buses m w → Exact buses (ways output sends) w →
      Exact buses (ways output sends) (rounds buses n w) := by
    intro n
    induction n with
    | zero => intro m w _ h; exact h
    | succ n ih =>
      intro m w hs h
      by_cases hq : w.queue = []
      · rw [rounds_empty buses _ w hq]; exact h
      · exact ih (m + 1) _ (round_sound hs hq) (round_exact hs h)
  have done := go buses.length 0 _ (startWalk_sound buses output sends)
    (startWalk_exact buses output sends)
  have none_left := walk_ends buses output sends
  constructor
  · exact done.reached x
  · rintro ⟨a, ha, ha', hc⟩
    have start : a ∈ reachable buses output sends := by
      -- Found at the start, and never forgotten.
      have keep : ∀ (n : Nat) (w : Walk), a ∈ w.seen → a ∈ (rounds buses n w).seen := by
        intro n
        induction n with
        | zero => intro w h; exact h
        | succ n ih =>
          intro w h
          refine ih _ ?_
          unfold round
          split
          · exact h
          · split
            · exact (mem_visits ..).mpr (Or.inl h)
            · exact h
      exact keep _ _ ((mem_visits ..).mpr (Or.inr ⟨ha, ha'⟩))
    -- And every bus found by the end had its ways followed.
    have on : ∀ {a b : Nat}, Carries buses a b → a ∈ reachable buses output sends →
        b ∈ reachable buses output sends := by
      intro a b hc
      induction hc with
      | here a => exact id
      | on hf _ ih =>
        exact fun h => ih (done.closed _ h (by rw [none_left]; simp) _ hf)
    exact on hc start

/-! ## Solo -/

/-- **A muted source is never heard**, soloed or not; one that is not muted is
heard if it is soloed, or nothing is. -/
theorem audible_iff (soloed muted anySolo : Bool) :
    computeAudible soloed muted anySolo = true ↔
      muted = false ∧ (anySolo = true → soloed = true) := by
  cases soloed <;> cases muted <;> cases anySolo <;> decide

/-- Whether a track is soloed itself or is heard in a soloed bus, by any chain
of outputs and sends. -/
def Wanted (buses : List Bus) (t : Track) : Prop :=
  t.soloed = true ∨ ∃ b ∈ buses, b.soloed = true ∧ Reaches buses t.output t.sends b.id

theorem anySolo_iff (tracks : List Track) (buses : List Bus) :
    (resolveSolo tracks buses).anySolo = true ↔
      (∃ t ∈ tracks, t.soloed = true) ∨ ∃ b ∈ buses, b.soloed = true := by
  unfold resolveSolo
  simp only
  split
  · rename_i h
    simp only [Bool.not_eq_true', Bool.or_eq_false_iff, List.any_eq_false,
      Bool.not_eq_false', List.isEmpty_iff, List.map_eq_nil_iff, List.filter_eq_nil_iff] at h
    simp only [Bool.false_eq_true, false_iff, not_or, not_exists, not_and]
    exact ⟨h.1, h.2⟩
  · rename_i h
    simp only [true_iff]
    simp only [Bool.not_eq_true', Bool.not_eq_false, Bool.or_eq_true, List.any_eq_true] at h
    rcases h with h | h
    · exact Or.inl h
    · right
      apply Classical.byContradiction
      intro hn
      have : (buses.filter (·.soloed)).map (·.id) = [] := by
        rw [List.map_eq_nil_iff, List.filter_eq_nil_iff]
        intro b hb hs; exact hn ⟨b, hb, hs⟩
      rw [this] at h; simp at h

/-- **Nothing soloed, everything is heard.** -/
theorem nothing_soloed (tracks : List Track) (buses : List Bus)
    (ht : ∀ t ∈ tracks, t.soloed = false) (hb : ∀ b ∈ buses, b.soloed = false) (id : Nat) :
    (resolveSolo tracks buses).trackIn id = true ∧ (resolveSolo tracks buses).busIn id = true := by
  have : (resolveSolo tracks buses).anySolo = false := by
    rw [← Bool.not_eq_true, anySolo_iff]
    rintro (⟨t, h, h'⟩ | ⟨b, h, h'⟩)
    · rw [ht t h] at h'; cases h'
    · rw [hb b h] at h'; cases h'
  simp [Solo.trackIn, Solo.busIn, this]

theorem mem_heard (buses : List Bus) (tracks : List Track) (t : Track) :
    t ∈ tracks.filter (fun t =>
      computeAudible (t.soloed || (reachable buses t.output t.sends).any
        ((buses.filter (·.soloed)).map (·.id)).contains) false true) ↔
      t ∈ tracks ∧ Wanted buses t := by
  rw [List.mem_filter]
  refine and_congr_right fun _ => ?_
  simp only [computeAudible, Bool.not_false, Bool.and_true, if_true, Bool.or_eq_true,
    List.any_eq_true, List.contains_iff_mem, List.mem_map, List.mem_filter, Wanted, mem_reachable]
  constructor
  · rintro (h | ⟨x, hx, b, ⟨hb, hs⟩, rfl⟩)
    · exact Or.inl h
    · exact Or.inr ⟨b, hb, hs, hx⟩
  · rintro (h | ⟨b, hb, hs, hx⟩)
    · exact Or.inl h
    · exact Or.inr ⟨b.id, hx, b, ⟨hb, hs⟩, rfl⟩

/-- **With something soloed, a track is heard exactly if it is soloed or
feeds a soloed bus** by any chain of outputs and sends. -/
theorem track_heard_iff (tracks : List Track) (buses : List Bus)
    (some_solo : (resolveSolo tracks buses).anySolo = true) (t : Track) (ht : t ∈ tracks)
    (own_id : ∀ u ∈ tracks, u.id = t.id → u = t) :
    (resolveSolo tracks buses).trackIn t.id = true ↔ Wanted buses t := by
  simp only [Solo.trackIn, some_solo, Bool.not_true, Bool.false_or, List.contains_iff_mem]
  unfold resolveSolo at some_solo ⊢
  simp only at some_solo ⊢
  split at some_solo
  · cases some_solo
  · rename_i h
    rw [if_neg h]
    simp only [List.mem_map]
    constructor
    · rintro ⟨u, hu, e⟩
      obtain ⟨hu, hw⟩ := (mem_heard buses tracks u).mp hu
      exact own_id u hu e ▸ hw
    · exact fun hw => ⟨t, (mem_heard buses tracks t).mpr ⟨ht, hw⟩, rfl⟩

/-- **And a bus exactly if it carries on what a heard track plays, or is
soloed or reached from a soloed one.** -/
theorem bus_heard_iff (tracks : List Track) (buses : List Bus)
    (some_solo : (resolveSolo tracks buses).anySolo = true) (id : Nat) :
    (resolveSolo tracks buses).busIn id = true ↔
      (∃ t ∈ tracks, Wanted buses t ∧ Reaches buses t.output t.sends id) ∨
      ∃ b ∈ buses, b.soloed = true ∧ Carries buses b.id id := by
  simp only [Solo.busIn, some_solo, Bool.not_true, Bool.false_or, List.contains_iff_mem]
  unfold resolveSolo at some_solo ⊢
  simp only at some_solo ⊢
  split at some_solo
  · cases some_solo
  · rename_i h
    rw [if_neg h]
    simp only [List.mem_append, List.mem_flatMap, mem_reachable]
    refine or_congr ?_ ?_
    · constructor
      · rintro ⟨t, ht, hr⟩
        obtain ⟨ht, hw⟩ := (mem_heard buses tracks t).mp ht
        exact ⟨t, ht, hw, hr⟩
      · rintro ⟨t, ht, hw, hr⟩
        exact ⟨t, (mem_heard buses tracks t).mpr ⟨ht, hw⟩, hr⟩
    · simp only [List.mem_map, List.mem_filter, List.mem_cons]
      constructor
      · rintro ⟨_, ⟨b, ⟨hb, hs⟩, rfl⟩, h⟩
        refine ⟨b, hb, hs, ?_⟩
        rcases h with rfl | h
        · exact .here _
        · split at h
          · rename_i b' hb'
            obtain ⟨a, ha, ha', hc⟩ := (mem_reachable ..).mp h
            exact .on ⟨b', hb', ha, ha'⟩ hc
          · simp at h
      · rintro ⟨b, hb, hs, hc⟩
        refine ⟨b.id, ⟨b, ⟨hb, hs⟩, rfl⟩, ?_⟩
        cases hc with
        | here => exact Or.inl rfl
        | on hf hc =>
          obtain ⟨b', hb', h1, h2⟩ := hf
          right
          rw [hb']
          exact (mem_reachable ..).mpr ⟨_, h1, h2, hc⟩

/-! ## The guard against feedback -/

/-- Every bus a bus's routing names, whatever the level of a send: the guard
counts a send that is off, which a fader could turn up. -/
def links (b : Bus) : List Nat := b.output.toList ++ b.sends.map (·.to)

/-- `while let Some(id) = queue.pop()` in `bus_route_would_cycle`; `none` if
`fuel` rounds were not enough, which they are (`guard_ends`). -/
def guardLoop (buses : List Bus) (from' : Nat) : Nat → List Nat → List Nat → Option Bool
  | 0, _, _ => none
  | _ + 1, _, [] => some false
  | fuel + 1, seen, id :: rest =>
    if id = from' then some true
    else if id ∈ seen then guardLoop buses from' fuel seen rest
    else match byId buses id with
      | none => guardLoop buses from' fuel (id :: seen) rest
      | some b => guardLoop buses from' fuel (id :: seen) ((links b).reverse ++ rest)

/-- All links there are, and a round for each. -/
def linkCount (buses : List Bus) : Nat := (buses.map fun b => (links b).length).sum

/-- `bus_route_would_cycle`. -/
def wouldCycle (buses : List Bus) (from' to : Nat) : Bool :=
  if to = from' then true
  else guardLoop buses from' (linkCount buses + 2) [] [to] == some true

/-- Bus `a`'s routing names bus `b`. -/
def Links (buses : List Bus) (a b : Nat) : Prop := ∃ bus, byId buses a = some bus ∧ b ∈ links bus

/-- `a` leads to `b` by any chain of links, or is it. -/
inductive Leads (buses : List Bus) : Nat → Nat → Prop
  | here (a) : Leads buses a a
  | on {a b c} : Links buses a b → Leads buses b c → Leads buses a c

/-- **No bus feeds itself**, by any chain of outputs and sends. -/
def Acyclic (buses : List Bus) : Prop := ∀ a b, Links buses a b → ¬ Leads buses b a

theorem Leads.trans {buses : List Bus} {a b c : Nat} (h : Leads buses a b)
    (h' : Leads buses b c) : Leads buses a c := by
  induction h with
  | here => exact h'
  | on l _ ih => exact .on l (ih h')

/-- The links of the buses not seen yet: what may still be queued. -/
def left (buses : List Bus) (seen : List Nat) : Nat :=
  ((buses.filter fun b => decide (b.id ∉ seen)).map fun b => (links b).length).sum

theorem left_none (buses : List Bus) : left buses [] = linkCount buses := by
  unfold left linkCount
  rw [List.filter_eq_self.mpr (by simp)]

theorem left_seen_le (buses : List Bus) (id : Nat) (seen : List Nat) :
    left buses (id :: seen) ≤ left buses seen := by
  induction buses with
  | nil => simp [left]
  | cons c cs ih =>
    unfold left at ih ⊢
    by_cases h1 : c.id ∈ seen
    · rw [List.filter_cons_of_neg (by simp [h1]), List.filter_cons_of_neg (by simp [h1])]
      exact ih
    · rw [List.filter_cons_of_pos (a := c) (l := cs) (p := fun b => decide (b.id ∉ seen))
        (by simp [h1])]
      by_cases h2 : c.id = id
      · rw [List.filter_cons_of_neg (by simp [h2])]
        simp only [List.map_cons, List.sum_cons]; omega
      · rw [List.filter_cons_of_pos (by simp [h1, h2])]
        simp only [List.map_cons, List.sum_cons]; omega

theorem left_seen (buses : List Bus) (seen : List Nat) (b : Bus) (hb : b ∈ buses)
    (hs : b.id ∉ seen) : left buses (b.id :: seen) + (links b).length ≤ left buses seen := by
  induction buses with
  | nil => cases hb
  | cons c cs ih =>
    have le := left_seen_le cs b.id seen
    unfold left at ih le ⊢
    by_cases h1 : c.id ∈ seen
    · have hc : b ∈ cs := by
        rcases List.mem_cons.mp hb with rfl | h
        · exact absurd h1 hs
        · exact h
      rw [List.filter_cons_of_neg (by simp [h1]), List.filter_cons_of_neg (by simp [h1])]
      exact ih hc
    · rw [List.filter_cons_of_pos (a := c) (l := cs) (p := fun b => decide (b.id ∉ seen))
        (by simp [h1])]
      by_cases h2 : c.id = b.id
      · rw [List.filter_cons_of_neg (by simp [h2])]
        simp only [List.map_cons, List.sum_cons]
        rcases List.mem_cons.mp hb with rfl | hc
        · omega
        · have := ih hc; omega
      · rw [List.filter_cons_of_pos (by simp [h1, h2])]
        have hc : b ∈ cs := by
          rcases List.mem_cons.mp hb with rfl | h
          · exact absurd rfl h2
          · exact h
        have := ih hc
        simp only [List.map_cons, List.sum_cons]; omega

/-- What the loop answers, and that it answers: `true` exactly if a queued bus
leads to `from'`. `seen` holds buses followed before, none of them `from'`,
whose links are seen or queued. -/
theorem guardLoop_spec (buses : List Bus) (from' : Nat) (fuel : Nat) :
    ∀ (seen queue : List Nat), queue.length + left buses seen < fuel → from' ∉ seen →
      (∀ x ∈ seen, ∀ y, Links buses x y → y ∈ seen ∨ y ∈ queue) →
      ∃ r, guardLoop buses from' fuel seen queue = some r ∧
        (r = true ↔ ∃ x ∈ queue, Leads buses x from') := by
  induction fuel with
  | zero => intro _ _ h; omega
  | succ fuel ih =>
    intro seen queue hf hn hc
    cases queue with
    | nil => exact ⟨false, rfl, by simp⟩
    | cons id rest =>
      simp only [guardLoop]
      by_cases h1 : id = from'
      · rw [if_pos h1]
        exact ⟨true, rfl, by simp only [true_iff]; exact ⟨id, List.mem_cons_self .., h1 ▸ .here id⟩⟩
      rw [if_neg h1]
      -- From a bus seen or queued one gets to `from'` only by a queued one.
      have out : ∀ (seen queue : List Nat), from' ∉ seen →
          (∀ x ∈ seen, ∀ y, Links buses x y → y ∈ seen ∨ y ∈ queue) →
          ∀ x, Leads buses x from' → x ∈ seen → ∃ y ∈ queue, Leads buses y from' := by
        intro seen queue hn hc x hx
        generalize he : from' = t at hx hn ⊢
        induction hx with
        | here a => exact fun h => absurd h hn
        | on hl hr ih' =>
          intro h
          rcases hc _ h _ hl with h' | h'
          · exact ih' he hn h'
          · exact ⟨_, h', hr⟩
      simp only [List.length_cons] at hf
      by_cases h2 : id ∈ seen
      · rw [if_pos h2]
        have hc' : ∀ x ∈ seen, ∀ y, Links buses x y → y ∈ seen ∨ y ∈ rest := by
          intro x hx y hy
          rcases hc x hx y hy with h | h
          · exact Or.inl h
          · rcases List.mem_cons.mp h with rfl | h
            · exact Or.inl h2
            · exact Or.inr h
        obtain ⟨r, hr, hr'⟩ := ih seen rest (by omega) hn hc'
        refine ⟨r, hr, hr'.trans ⟨?_, ?_⟩⟩
        · rintro ⟨x, hx, h⟩; exact ⟨x, List.mem_cons_of_mem _ hx, h⟩
        · rintro ⟨x, hx, h⟩
          rcases List.mem_cons.mp hx with rfl | hx
          · exact out seen rest hn hc' _ h h2
          · exact ⟨x, hx, h⟩
      rw [if_neg h2]
      have hn' : from' ∉ id :: seen := by
        simp only [List.mem_cons, not_or]; exact ⟨fun e => h1 e.symm, hn⟩
      cases hb : byId buses id with
      | none =>
        have hc' : ∀ x ∈ id :: seen, ∀ y, Links buses x y → y ∈ id :: seen ∨ y ∈ rest := by
          intro x hx y hy
          rcases List.mem_cons.mp hx with rfl | hx
          · obtain ⟨b, h, _⟩ := hy; rw [hb] at h; cases h
          · rcases hc x hx y hy with h | h
            · exact Or.inl (List.mem_cons_of_mem _ h)
            · rcases List.mem_cons.mp h with rfl | h
              · exact Or.inl (List.mem_cons_self ..)
              · exact Or.inr h
        have := left_seen_le buses id seen
        obtain ⟨r, hr, hr'⟩ := ih (id :: seen) rest (by omega) hn' hc'
        refine ⟨r, hr, hr'.trans ⟨?_, ?_⟩⟩
        · rintro ⟨x, hx, h⟩; exact ⟨x, List.mem_cons_of_mem _ hx, h⟩
        · rintro ⟨x, hx, h⟩
          rcases List.mem_cons.mp hx with rfl | hx
          · exact out _ rest hn' hc' _ h (List.mem_cons_self ..)
          · exact ⟨x, hx, h⟩
      | some b =>
        obtain ⟨hid, hmem⟩ := byId_id hb
        have hc' : ∀ x ∈ id :: seen, ∀ y, Links buses x y →
            y ∈ id :: seen ∨ y ∈ (links b).reverse ++ rest := by
          intro x hx y hy
          rcases List.mem_cons.mp hx with rfl | hx
          · obtain ⟨b', h, h'⟩ := hy
            rw [hb] at h; cases h
            exact Or.inr (List.mem_append_left _ (List.mem_reverse.mpr h'))
          · rcases hc x hx y hy with h | h
            · exact Or.inl (List.mem_cons_of_mem _ h)
            · rcases List.mem_cons.mp h with rfl | h
              · exact Or.inl (List.mem_cons_self ..)
              · exact Or.inr (List.mem_append_right _ h)
        have hl := left_seen buses seen b hmem (hid ▸ h2)
        rw [hid] at hl
        obtain ⟨r, hr, hr'⟩ := ih (id :: seen) ((links b).reverse ++ rest)
          (by rw [List.length_append, List.length_reverse]; omega) hn' hc'
        refine ⟨r, hr, hr'.trans ⟨?_, ?_⟩⟩
        · rintro ⟨x, hx, h⟩
          rcases List.mem_append.mp hx with hx | hx
          · exact ⟨id, List.mem_cons_self .., .on ⟨b, hb, List.mem_reverse.mp hx⟩ h⟩
          · exact ⟨x, List.mem_cons_of_mem _ hx, h⟩
        · rintro ⟨x, hx, h⟩
          rcases List.mem_cons.mp hx with rfl | hx
          · exact out _ _ hn' hc' _ h (List.mem_cons_self ..)
          · exact ⟨x, List.mem_append_right _ hx, h⟩

/-- **The guard ends, cycles or not**, within a round for each output and send
there is, and two. -/
theorem guard_ends (buses : List Bus) (from' to : Nat) :
    guardLoop buses from' (linkCount buses + 2) [] [to] ≠ none := by
  obtain ⟨r, hr, _⟩ := guardLoop_spec buses from' (linkCount buses + 2) [] [to]
    (by rw [left_none]; simp only [List.length_singleton]; omega) (by simp) (by simp)
  rw [hr]; simp

/-- **The guard refuses exactly the routes that close a loop**: those to a
bus that is, or leads to, the bus routed. -/
theorem guard_iff (buses : List Bus) (from' to : Nat) :
    wouldCycle buses from' to = true ↔ Leads buses to from' := by
  unfold wouldCycle
  split
  · rename_i h; subst h; simp only [true_iff]; exact .here _
  · obtain ⟨r, hr, hr'⟩ := guardLoop_spec buses from' (linkCount buses + 2) [] [to]
      (by rw [left_none]; simp only [List.length_singleton]; omega) (by simp) (by simp)
    rw [hr]
    simpa using hr'

/-! ## The routing edits -/

/-- `MAX_SENDS`. -/
def maxSends : Nat := 4

/-- What a user does to the buses' routing. A copy and a new bus have a fresh
id (`new_id`). -/
inductive Edit where
  | output (bus : Nat) (to : Option Nat)
  | addSend (bus to : Nat)
  | retarget (bus slot to : Nat)
  | removeSend (bus slot : Nat)
  | create (new : Nat)
  | duplicate (bus copy : Nat)
  | delete (bus : Nat)
  deriving Repr, DecidableEq

/-- `SongPractice::bus_by_id`: the first bus of that id. -/
def firstById (buses : List Bus) (id : Nat) : Option Bus := buses.find? (·.id == id)

/-- `with_bus`. -/
def withBus (buses : List Bus) (id : Nat) (update : Bus → Bus) : List Bus :=
  buses.map fun b => if b.id = id then update b else b

/-- `list.insert(at, copy)`, just after the first bus of that id. -/
def insertAfter (id : Nat) (copy : Bus) : List Bus → List Bus
  | [] => []
  | b :: bs => if b.id = id then b :: copy :: bs else b :: insertAfter id copy bs

/-- The edits of `MixerController`: `set_bus_output`, `add_bus_send`,
`set_bus_send_target`, `remove_bus_send`, `create_bus`, `duplicate_bus` and
`delete_bus`; `none` where one is refused. -/
def Edit.run (buses : List Bus) : Edit → Option (List Bus)
  | .output bus to =>
    if some bus = to then none
    else if (match to with | some t => wouldCycle buses bus t | none => false) then none
    else some (withBus buses bus fun b =>
      { b with output := to, sends := b.sends.filter fun s => decide (some s.to ≠ to) })
  | .addSend bus to =>
    match firstById buses bus with
    | none => none
    | some b =>
      if bus = to ∨ b.sends.length ≥ maxSends ∨ (b.sends.any fun s => s.to == to) ∨
          b.output = some to then none
      else if wouldCycle buses bus to then none
      else some (withBus buses bus fun b => { b with sends := b.sends ++ [⟨to, 0⟩] })
  | .retarget bus slot to =>
    match firstById buses bus with
    | none => none
    | some b =>
      if bus = to ∨ slot ≥ b.sends.length then none
      else if (b.sends.any fun s => s.to == to) ∨ b.output = some to then none
      else if wouldCycle buses bus to then none
      else some (withBus buses bus fun b =>
        { b with sends := b.sends.modify slot fun s => { s with to } })
  | .removeSend bus slot =>
    match firstById buses bus with
    | none => none
    | some b =>
      if slot ≥ b.sends.length then none
      else some (withBus buses bus fun b => { b with sends := b.sends.eraseIdx slot })
  | .create new => some (buses ++ [⟨new, false, none, []⟩])
  | .duplicate bus copy =>
    match firstById buses bus with
    | none => none
    | some b => some (insertAfter bus { b with id := copy } buses)
  | .delete bus =>
    some ((buses.filter fun b => decide (b.id ≠ bus)).map fun b =>
      { b with
        output := if b.output = some bus then none else b.output
        sends := b.sends.filter fun s => decide (s.to ≠ bus) })

/-- No bus has the id yet, and none is routed to it. -/
def Fresh (buses : List Bus) (id : Nat) : Prop := ∀ b ∈ buses, b.id ≠ id ∧ id ∉ links b

/-- The id an edit gives a new bus is fresh. -/
def Edit.New (buses : List Bus) : Edit → Prop
  | .create new => Fresh buses new
  | .duplicate _ copy => Fresh buses copy
  | _ => True

/-- Links that are among the old ones, and one more that closes no loop. -/
theorem acyclic_with {old new : List Bus} (h : Acyclic old) (from' to : Nat)
    (open' : ¬ Leads old to from')
    (sub : ∀ a b, Links new a b → Links old a b ∨ (a = from' ∧ b = to)) : Acyclic new := by
  have path : ∀ {a b}, Leads new a b →
      Leads old a b ∨ (Leads old a from' ∧ Leads old to b) := by
    intro a b hp
    induction hp with
    | here a => exact Or.inl (.here a)
    | on l _ ih =>
      rcases sub _ _ l with l | ⟨rfl, rfl⟩
      · rcases ih with p | ⟨p, q⟩
        · exact Or.inl (.on l p)
        · exact Or.inr ⟨.on l p, q⟩
      · rcases ih with p | ⟨_, q⟩
        · exact Or.inr ⟨.here _, p⟩
        · exact Or.inr ⟨.here _, q⟩
  intro a b l p
  rcases sub _ _ l with l | ⟨rfl, rfl⟩
  · rcases path p with p | ⟨p, q⟩
    · exact h a b l p
    · exact open' (q.trans (.on l p))
  · rcases path p with p | ⟨p, _⟩
    · exact open' p
    · exact open' p

theorem acyclic_sub {old new : List Bus} (h : Acyclic old)
    (sub : ∀ a b, Links new a b → Links old a b) : Acyclic new := by
  have path : ∀ {a b}, Leads new a b → Leads old a b := by
    intro a b hp
    induction hp with
    | here a => exact .here a
    | on l _ ih => exact .on (sub _ _ l) ih
  exact fun a b l p => h a b (sub _ _ l) (path p)

theorem byId_withBus (buses : List Bus) (id : Nat) (f : Bus → Bus) (hf : ∀ b, (f b).id = b.id)
    (x : Nat) :
    byId (withBus buses id f) x =
      (byId buses x).map fun b => if b.id = id then f b else b := by
  unfold byId withBus
  rw [← List.map_reverse, List.find?_map]
  congr 1
  congr 1
  funext b
  simp only [Function.comp]
  split
  · rw [hf]
  · rfl

/-- What the links of a bus's new routing are, if all others stay. -/
theorem links_withBus {buses : List Bus} {id : Nat} {f : Bus → Bus} (hf : ∀ b, (f b).id = b.id)
    {a b : Nat} (h : Links (withBus buses id f) a b) :
    Links buses a b ∨ (a = id ∧ ∃ bus ∈ buses, byId buses a = some bus ∧ b ∈ links (f bus)) := by
  obtain ⟨bus, hb, hl⟩ := h
  rw [byId_withBus buses id f hf, Option.map_eq_some_iff] at hb
  obtain ⟨o, ho, rfl⟩ := hb
  obtain ⟨hid, hm⟩ := byId_id ho
  split at hl
  · rename_i e
    exact Or.inr ⟨hid ▸ e, o, hm, ho, hl⟩
  · exact Or.inl ⟨o, ho, hl⟩

theorem byId_append_one (buses : List Bus) (c : Bus) (x : Nat) :
    byId (buses ++ [c]) x = if c.id = x then some c else byId buses x := by
  unfold byId
  rw [List.reverse_append]
  by_cases h : c.id = x <;> simp [h]

theorem byId_cons (b : Bus) (bs : List Bus) (x : Nat) :
    byId (b :: bs) x = (byId bs x).or (if b.id = x then some b else none) := by
  unfold byId
  rw [List.reverse_cons, List.find?_append]
  congr 1
  by_cases h : b.id = x <;> simp [h]

theorem byId_insertAfter (id : Nat) (copy : Bus) (buses : List Bus) (x : Nat) (hx : copy.id ≠ x) :
    byId (insertAfter id copy buses) x = byId buses x := by
  induction buses with
  | nil => rfl
  | cons b bs ih =>
    unfold insertAfter
    split
    · rw [byId_cons, byId_cons, byId_cons, if_neg hx, Option.or_none]
    · rw [byId_cons, byId_cons, ih]

theorem byId_insertAfter_copy (id : Nat) (copy : Bus) (buses : List Bus)
    (new : ∀ b ∈ buses, b.id ≠ copy.id) (b : Bus)
    (h : byId (insertAfter id copy buses) copy.id = some b) : b = copy := by
  have : b ∈ insertAfter id copy buses ∧ b.id = copy.id := ⟨(byId_id h).2, (byId_id h).1⟩
  have mem : ∀ bs : List Bus, b ∈ insertAfter id copy bs → b = copy ∨ b ∈ bs := by
    intro bs
    induction bs with
    | nil => exact Or.inr
    | cons c cs ih =>
      unfold insertAfter
      split
      · intro h
        simp only [List.mem_cons] at h ⊢
        rcases h with h | h | h
        · exact Or.inr (Or.inl h)
        · exact Or.inl h
        · exact Or.inr (Or.inr h)
      · intro h
        simp only [List.mem_cons] at h ⊢
        rcases h with h | h
        · exact Or.inr (Or.inl h)
        · rcases ih h with h | h
          · exact Or.inl h
          · exact Or.inr (Or.inr h)
  rcases mem buses this.1 with h | h
  · exact h
  · exact absurd this.2 (new b h)

/-- A new bus nobody is routed to closes no loop, whatever it is routed to. -/
theorem acyclic_new {old new : List Bus} (h : Acyclic old) (c : Nat)
    (sub : ∀ a b, Links new a b → b ≠ c ∧ (a = c ∨ Links old a b)) : Acyclic new := by
  have path : ∀ {a b}, Leads new a b → a ≠ c → Leads old a b := by
    intro a b hp
    induction hp with
    | here a => exact fun _ => .here a
    | on l _ ih =>
      intro ha
      obtain ⟨hb, hl⟩ := sub _ _ l
      exact .on (hl.resolve_left ha) (ih hb)
  have last : ∀ {a b}, Leads new a b → a ≠ c → b ≠ c := by
    intro a b hp
    induction hp with
    | here a => exact id
    | on l _ ih => exact fun _ => ih (sub _ _ l).1
  intro a b l p
  obtain ⟨hb, hl⟩ := sub _ _ l
  exact h a b (hl.resolve_left (last p hb)) (path p hb)

/-- **No edit makes a loop**: whatever the guard lets through, the buses'
routing stays free of feedback. -/
theorem edit_acyclic {buses next : List Bus} (e : Edit) (h : Acyclic buses) (new : e.New buses)
    (ran : e.run buses = some next) : Acyclic next := by
  cases e with
  | output bus to =>
    cases to with
    | none =>
      simp only [Edit.run, reduceCtorEq, if_false, Bool.false_eq_true, Option.some.injEq] at ran
      subst ran
      refine acyclic_sub h fun a b l => ?_
      rcases links_withBus (by simp) l with l | ⟨_, o, _, ho, hl⟩
      · exact l
      · refine ⟨o, ho, ?_⟩
        simp only [links, Option.toList_none, List.nil_append, List.mem_map, List.mem_filter] at hl
        obtain ⟨s, ⟨hs, _⟩, rfl⟩ := hl
        exact List.mem_append_right _ (List.mem_map_of_mem hs)
    | some t =>
      simp only [Edit.run] at ran
      split at ran
      · cases ran
      split at ran
      · cases ran
      rename_i hc
      cases ran
      refine acyclic_with h bus t (fun p => hc ((guard_iff ..).mpr p)) fun a b l => ?_
      rcases links_withBus (by simp) l with l | ⟨ha, o, _, ho, hl⟩
      · exact Or.inl l
      · simp only [links, Option.toList_some, List.singleton_append, List.mem_cons, List.mem_map,
          List.mem_filter] at hl
        rcases hl with rfl | ⟨s, ⟨hs, _⟩, rfl⟩
        · exact Or.inr ⟨ha, rfl⟩
        · exact Or.inl ⟨o, ho, List.mem_append_right _ (List.mem_map_of_mem hs)⟩
  | addSend bus to =>
    simp only [Edit.run] at ran
    split at ran
    · cases ran
    split at ran
    · cases ran
    split at ran
    · cases ran
    rename_i hc
    cases ran
    refine acyclic_with h bus to (fun p => hc ((guard_iff ..).mpr p)) fun a b l => ?_
    rcases links_withBus (by simp) l with l | ⟨ha, o, _, ho, hl⟩
    · exact Or.inl l
    · simp only [links, List.map_append, List.map_cons, List.map_nil, ← List.append_assoc] at hl
      rcases List.mem_append.mp hl with hl | hl
      · exact Or.inl ⟨o, ho, hl⟩
      · exact Or.inr ⟨ha, by simpa using hl⟩
  | retarget bus slot to =>
    simp only [Edit.run] at ran
    split at ran
    · cases ran
    split at ran
    · cases ran
    split at ran
    · cases ran
    split at ran
    · cases ran
    rename_i hc
    cases ran
    refine acyclic_with h bus to (fun p => hc ((guard_iff ..).mpr p)) fun a b l => ?_
    rcases links_withBus (by simp) l with l | ⟨ha, o, _, ho, hl⟩
    · exact Or.inl l
    · rcases List.mem_append.mp hl with hl | hl
      · exact Or.inl ⟨o, ho, List.mem_append_left _ hl⟩
      · obtain ⟨s, hs, rfl⟩ := List.mem_map.mp hl
        obtain ⟨i, hi, e⟩ := List.mem_iff_getElem.mp hs
        rw [List.getElem_modify] at e
        split at e
        · subst e; exact Or.inr ⟨ha, rfl⟩
        · rw [← e]
          exact Or.inl ⟨o, ho, List.mem_append_right _ (List.mem_map_of_mem (List.getElem_mem ..))⟩
  | removeSend bus slot =>
    simp only [Edit.run] at ran
    split at ran
    · cases ran
    split at ran
    · cases ran
    cases ran
    refine acyclic_sub h fun a b l => ?_
    rcases links_withBus (by simp) l with l | ⟨_, o, _, ho, hl⟩
    · exact l
    · refine ⟨o, ho, ?_⟩
      rcases List.mem_append.mp hl with hl | hl
      · exact List.mem_append_left _ hl
      · obtain ⟨s, hs, rfl⟩ := List.mem_map.mp hl
        exact List.mem_append_right _ (List.mem_map_of_mem (List.mem_of_mem_eraseIdx hs))
  | create c =>
    cases ran
    refine acyclic_new h c fun a b l => ?_
    obtain ⟨o, ho, hl⟩ := l
    rw [byId_append_one] at ho
    split at ho
    · cases ho; simp [links] at hl
    · obtain ⟨_, hm⟩ := byId_id ho
      exact ⟨fun e => (new o hm).2 (e ▸ hl), Or.inr ⟨o, ho, hl⟩⟩
  | duplicate bus c =>
    simp only [Edit.run] at ran
    split at ran
    · cases ran
    rename_i src hs
    cases ran
    have hm : src ∈ buses := List.mem_of_find?_eq_some hs
    refine acyclic_new h c fun a b l => ?_
    obtain ⟨o, ho, hl⟩ := l
    by_cases hac : c = a
    · subst hac
      have := byId_insertAfter_copy bus { src with id := c } buses (fun b hb => (new b hb).1) o ho
      subst this
      exact ⟨fun e => (new src hm).2 (e ▸ hl), Or.inl rfl⟩
    · rw [byId_insertAfter _ _ _ _ hac] at ho
      obtain ⟨_, hm⟩ := byId_id ho
      exact ⟨fun e => (new o hm).2 (e ▸ hl), Or.inr ⟨o, ho, hl⟩⟩
  | delete bus =>
    cases ran
    refine acyclic_sub h fun a b l => ?_
    obtain ⟨o, ho, hl⟩ := l
    unfold byId at ho
    rw [← List.map_reverse, List.find?_map, Option.map_eq_some_iff] at ho
    obtain ⟨o', ho, rfl⟩ := ho
    have hid : o'.id = a := by have := List.find?_some ho; simpa using this
    have hne : a ≠ bus := by
      have := List.mem_of_find?_eq_some ho
      simp only [List.mem_reverse, List.mem_filter, decide_eq_true_eq] at this
      exact hid ▸ this.2
    refine ⟨o', ?_, ?_⟩
    · unfold byId
      rw [← List.filter_reverse, List.find?_filter] at ho
      rw [← ho]
      congr 1
      funext x
      simp only [Function.comp]
      by_cases hx : x.id = a
      · simp [hx, hne]
      · simp [hx]
    · simp only [links] at hl ⊢
      rcases List.mem_append.mp hl with hl | hl
      · refine List.mem_append_left _ ?_
        split at hl
        · simp at hl
        · exact hl
      · obtain ⟨s, hs, rfl⟩ := List.mem_map.mp hl
        exact List.mem_append_right _ (List.mem_map_of_mem (List.mem_filter.mp hs).1)

/-- The buses a user can come to from none, by any edits one after another.
(A send's level, a solo or a name is no part of what the guard goes by.) -/
inductive Made : List Bus → Prop
  | none : Made []
  | edit {buses next} (e : Edit) : Made buses → e.New buses → e.run buses = some next → Made next

/-- **However the buses are routed by the app, none feeds itself.** -/
theorem made_acyclic {buses : List Bus} (h : Made buses) : Acyclic buses := by
  induction h with
  | none => rintro a b ⟨_, h, _⟩; simp [byId] at h
  | edit e _ new ran ih => exact edit_acyclic e ih new ran

/-! ## The way to the master -/

/-- By main outputs alone, through buses that are heard, to the master: where
an output names none, or a bus that is not there. -/
inductive ToMaster (buses : List Bus) (heard : Nat → Bool) : Option Nat → Prop
  | master (out) : (∀ id, out = some id → byId buses id = none) → ToMaster buses heard out
  | through {id b} : byId buses id = some b → heard id = true →
      ToMaster buses heard b.output → ToMaster buses heard (some id)

theorem to_master {buses : List Bus} (h : Acyclic buses) {heard : Nat → Bool}
    (on : ∀ a b, heard a = true → Feeds buses a b → heard b = true) :
    ∀ (out : Option Nat), (∀ id, out = some id → (byId buses id).isSome → heard id = true) →
      ToMaster buses heard out := by
  -- The buses come through are distinct, or one would feed itself.
  have go : ∀ (n : Nat) (past : List Nat) (out : Option Nat), past.Nodup →
      (∀ x ∈ past, (byId buses x).isSome) →
      (∀ x ∈ past, ∀ id, out = some id → ∃ y, Links buses x y ∧ Leads buses y id) →
      buses.length < past.length + n →
      (∀ id, out = some id → (byId buses id).isSome → heard id = true) →
      ToMaster buses heard out := by
    intro n
    induction n with
    | zero =>
      intro past out hp hk _ hn _
      have := nodup_length_le past (buses.map (·.id)) hp (by
        intro x hx
        obtain ⟨b, hb, rfl⟩ := byId_isSome.mp (hk x hx)
        exact List.mem_map_of_mem hb)
      rw [List.length_map] at this; omega
    | succ n ih =>
      intro past out hp hk hl hn hh
      cases out with
      | none => exact .master _ (by simp)
      | some id =>
        cases hb : byId buses id with
        | none => exact .master _ (by simpa using hb)
        | some b =>
          have hid := hh id rfl (by rw [hb]; rfl)
          refine .through hb hid (ih (id :: past) b.output ?_ ?_ ?_ ?_ ?_)
          · refine List.nodup_cons.mpr ⟨fun hx => ?_, hp⟩
            obtain ⟨y, l, p⟩ := hl id hx id rfl
            exact h id y l p
          · intro x hx
            rcases List.mem_cons.mp hx with rfl | hx
            · rw [hb]; rfl
            · exact hk x hx
          · intro x hx id' e
            have l : Links buses id id' := ⟨b, hb, by simp [links, e]⟩
            rcases List.mem_cons.mp hx with rfl | hx
            · exact ⟨id', l, .here _⟩
            · obtain ⟨y, l', p⟩ := hl x hx id rfl
              exact ⟨y, l', p.trans (.on l (.here _))⟩
          · simp only [List.length_cons]; omega
          · intro id' e hs
            exact on id id' hid ⟨b, hb, by simp [ways, e], hs⟩
  exact fun out hh => go (buses.length + 1) [] out List.nodup_nil (by simp) (by simp)
    (by simp) hh

theorem busIn_onward (tracks : List Track) (buses : List Bus) (a b : Nat)
    (h : (resolveSolo tracks buses).busIn a = true) (f : Feeds buses a b) :
    (resolveSolo tracks buses).busIn b = true := by
  by_cases s : (resolveSolo tracks buses).anySolo = true
  · rw [bus_heard_iff tracks buses s] at h ⊢
    rcases h with ⟨t, ht, hw, c, hc, hc', p⟩ | ⟨c, hc, hs, p⟩
    · exact Or.inl ⟨t, ht, hw, c, hc, hc', p.then f⟩
    · exact Or.inr ⟨c, hc, hs, p.then f⟩
  · simp [Solo.busIn, s]

/-- **What is heard is heard to the end**: from every track the solo keeps,
its outputs go through buses the solo keeps too, on to the master. -/
theorem track_to_master (tracks : List Track) (buses : List Bus) (free : Acyclic buses)
    (t : Track) (ht : t ∈ tracks) (own_id : ∀ u ∈ tracks, u.id = t.id → u = t)
    (h : (resolveSolo tracks buses).trackIn t.id = true) :
    ToMaster buses (resolveSolo tracks buses).busIn t.output := by
  refine to_master free (busIn_onward tracks buses) _ fun id e hs => ?_
  by_cases s : (resolveSolo tracks buses).anySolo = true
  · rw [track_heard_iff tracks buses s t ht own_id] at h
    rw [bus_heard_iff tracks buses s]
    exact Or.inl ⟨t, ht, h, id, by simp [ways, e], hs, .here _⟩
  · simp [Solo.busIn, s]

/-- And from every bus it keeps. -/
theorem bus_to_master (tracks : List Track) (buses : List Bus) (free : Acyclic buses)
    (id : Nat) (h : (resolveSolo tracks buses).busIn id = true) :
    ToMaster buses (resolveSolo tracks buses).busIn (some id) :=
  to_master free (busIn_onward tracks buses) _ fun _ e _ => by cases e; exact h

/-! ## Examples -/

/-- Two takes, the second through a chorus bus (1) into a vocal bus (2), both
sending to a reverb (3), the first at a level that is off. -/
def exampleTracks : List Track :=
  [⟨10, false, none, [⟨3, -120⟩]⟩, ⟨11, false, some 1, [⟨3, -12⟩]⟩]

def exampleBuses (soloed : Nat) : List Bus :=
  [⟨1, soloed == 1, some 2, []⟩, ⟨2, soloed == 2, none, []⟩, ⟨3, soloed == 3, none, []⟩]

/-- Nothing soloed: `nothing_soloed` applies. -/
example : (∀ t ∈ exampleTracks, t.soloed = false) ∧
    (∀ b ∈ exampleBuses 0, b.soloed = false) ∧
    (resolveSolo exampleTracks (exampleBuses 0)).trackIn 10 = true := by decide

/-- The vocal bus soloed keeps the take that feeds it through the chorus, the
chorus, and the reverb of that take; the other take is silent. -/
example : resolveSolo exampleTracks (exampleBuses 2) = ⟨true, [11], [2, 3, 1, 2]⟩ := by decide

/-- The reverb soloed keeps the take whose send is on, not the one whose send
is off (`track_heard_iff` both ways, its assumptions met). -/
example : (resolveSolo exampleTracks (exampleBuses 3)).anySolo = true ∧
    (∀ t ∈ exampleTracks, ∀ u ∈ exampleTracks, u.id = t.id → u = t) ∧
    (resolveSolo exampleTracks (exampleBuses 3)).trackIn 11 = true ∧
    (resolveSolo exampleTracks (exampleBuses 3)).trackIn 10 = false := by decide

/-- Two buses that feed one another: the walk ends all the same. -/
example : reachable [⟨1, false, some 2, []⟩, ⟨2, false, none, [⟨1, 0⟩]⟩] (some 1) [] = [2, 1] ∧
    wouldCycle [⟨1, false, some 2, []⟩, ⟨2, false, none, [⟨1, 0⟩]⟩] 3 1 = false := by decide

/-- The guard: the reverb may not go into itself, nor the vocal bus into the
chorus that feeds it; the chorus may send to the reverb. -/
example : wouldCycle (exampleBuses 0) 3 3 = true ∧ wouldCycle (exampleBuses 0) 2 1 = true ∧
    wouldCycle (exampleBuses 0) 1 3 = false := by decide

/-- A send counts though it is turned all the way down. -/
example : wouldCycle [⟨1, false, none, [⟨2, -120⟩]⟩, ⟨2, false, none, []⟩] 2 1 = true := by decide

/-- The example's buses are made by edits, so none feeds itself, and the takes
heard with the vocal bus soloed are heard on to the master. -/
theorem example_made : Made (exampleBuses 0) :=
  .edit (.output 1 (some 2)) (.edit (.create 3) (.edit (.create 2) (.edit (.create 1) .none
    (by simp [Edit.New, Fresh]) rfl) (by simp [Edit.New, Fresh, links]) rfl)
    (by simp [Edit.New, Fresh, links]) rfl) trivial rfl

example : ToMaster (exampleBuses 0) (resolveSolo exampleTracks (exampleBuses 0)).busIn (some 1) :=
  track_to_master exampleTracks (exampleBuses 0) (made_acyclic example_made)
    ⟨11, false, some 1, [⟨3, -12⟩]⟩ (by decide) (by decide) (by decide)

/-- An output moved onto a bus takes the send into it along. -/
example : (Edit.output 1 (some 2)).run [⟨1, false, none, [⟨2, 0⟩]⟩, ⟨2, false, none, []⟩] =
    some [⟨1, false, some 2, []⟩, ⟨2, false, none, []⟩] := by decide

end Vocara.Mixer
