import VocaraVerify.Lanes

/-!
# A split changes nothing that is heard, and a merge gives it back

Mirrors the take edits of `vocara_app`'s `edits.rs` (`split_at`,
`split_placed`, `split_halves`, `merge_refusal`, `merge_placed`) and the WAV
edits under them in `vocara_services::audio_edit_service` (`split_wav`,
`splices`, `concat_wav`, `trim_wav_head_in_place`), on files of `q` whole
frames a millisecond: 48 for all the app records and imports.

* `play_is_played`: `play`, what the theorems say is heard, is what the lane's
  pieces play (`Lanes`).
* `split_plays_the_same`, `split_keeps_every_frame`, `split_keeps_the_fades`:
  a split changes neither the sound nor the fades, loses no frame and doubles
  none.
* `merge_plays_both`, `merge_undoes_the_split`, `joined_halves`: a merge plays
  what both takes did; that of a split's two takes plays what the lane did;
  halves joined are the clip again.
* `marks_stay_with_their_sound`, `split_keeps_the_marks`,
  `merge_keeps_the_marks`, `no_mark_past_the_cut`: notes and technique markers.
* `trim_takes_just_the_head`: a take that would begin before the song's start.
* `end_within_a_millisecond`, `ends_where_the_clip_did`: files at 44.1 kHz.

Taken for granted: that every clip is as long as its file measures
(`Measured`; an early build stored some up to 10 ms short); that reading and
writing the files succeeds; that `frames_at` in floating point is the whole
number it stands for (a test asks it at every millisecond of an hour).
Not modelled: a clip dragged, or a note written, while the files are cut
(both takes are then made of the take as it is by then); that the pairs
`split_halves` finds are all of a split's halves: unpaired they stay two clips
that abut, and sound the same.
-/

namespace Vocara.Split

open Vocara.Lanes (Span Stretch Piece Covers Topmost visible lanePieces spanOf)

/-! ## The model -/

/-- `AudioClip`, with the frames of its file. `id` stands for the clip a half
is a part of, too (`made`). -/
structure Clip (α : Type) where
  id : Nat
  start : Int
  dur : Int
  frames : List α
  deriving Repr, DecidableEq

def Clip.stop (c : Clip α) : Int := c.start + c.dur

/-- The clip covers millisecond `t`. -/
def Clip.on (c : Clip α) (t : Int) : Bool := c.start ≤ t && t < c.stop

/-- The clip of a lane heard at `t`: the topmost one there (`top_plays`). -/
def top : List (Clip α) → Int → Option (Clip α)
  | [], _ => none
  | c :: above, t => (top above t).or (if c.on t then some c else none)

/-- What a clip plays in millisecond `t`: the frames of its file there. -/
def Clip.sound (q : Nat) (c : Clip α) (t : Int) : List α :=
  (c.frames.drop (q * (t - c.start).toNat)).take q

/-- **What is heard of a lane in millisecond `t`**, `none` for silence. -/
def play (q : Nat) (lane : List (Clip α)) (t : Int) : Option (List α) :=
  (top lane t).map (·.sound q t)

/-- `exact_duration_ms`: a file's length to the nearest millisecond. -/
def measure (q frames : Nat) : Int := ((2 * frames + q) / (2 * q) : Nat)

/-! ### The files -/

/-- `split_wav` at `ms` into the file: `none` for one below two frames, a
frame on each side at least. (`frames_at` is `q * ms` exactly here.) -/
def splitFrames (q : Nat) (frames : List α) (ms : Int) : Option (List α × List α) :=
  if frames.length < 2 then none
  else
    let cut := max 1 (min (q * ms) (frames.length - 1 : Nat))
    some (frames.take cut.toNat, frames.drop cut.toNat)

/-- `trim_wav_head_in_place`. -/
def trimHead (q : Nat) (frames : List α) (ms : Int) : List α :=
  if ms ≤ 0 then frames else frames.drop (max 0 (min (q * ms) frames.length)).toNat

/-- `splices`: the second file begins where the first ends, `apart` later. -/
def splices (q : Nat) (first : List α) (apart : Int) : Bool :=
  decide ((first.length : Int) - q * apart = 0)

/-! ### Where a lane is split -/

def cutClear : Int := 7
def cutShift : Nat := 20
def minLoop : Int := 150

def isCut (c : Clip α) (at' : Int) : Bool := c.start < at' && at' < c.stop

/-- `(from - at).abs() >= CUT_CLEAR_MS`, of both ends. -/
def clear (at' start stop : Int) : Bool :=
  decide (start - at' ≥ cutClear ∨ at' - start ≥ cutClear) &&
  decide (stop - at' ≥ cutClear ∨ at' - stop ≥ cutClear)

/-- The stretches heard up to or over `at` of the clips cut there. -/
def there (lane : List (Clip α)) (at' : Int) : List (Stretch × Clip α) :=
  (visible (lane.map fun c => (c.start, c.stop))).filterMap fun v =>
    match lane[v.clip]? with
    | some c => if v.start ≤ at' ∧ at' ≤ v.stop ∧ isCut c at' then some (v, c) else none
    | none => none

def long (lane : List (Clip α)) (at' least : Int) : Bool :=
  (there lane at').all fun (_, c) => decide (at' - c.start > least ∧ c.stop - at' > least)

def sides (lane : List (Clip α)) (at' : Int) : Bool :=
  lane.any (fun c => c.start < at') && lane.any (fun c => c.stop > at')

def asItSounded (lane : List (Clip α)) (at' : Int) : Bool :=
  sides lane at' &&
  (lane.filter (isCut · at')).all (fun c => decide (at' - c.start > 1 ∧ c.stop - at' > 1)) &&
  long lane at' (minLoop - cutShift) &&
  (there lane at').all fun (v, _) => clear at' v.start v.stop

def clearOfAll (lane : List (Clip α)) (at' : Int) : Bool :=
  !lane.any (isCut · at') || lane.all fun c => clear at' c.start c.stop

/-- `split_at`: where a lane is cut with the playhead at `playhead`. -/
def splitAt (lane : List (Clip α)) (playhead : Int) : Option Int :=
  if !sides lane playhead || !long lane playhead minLoop then none
  else
    let near := ((List.range (cutShift + 1)).flatMap fun (n : Nat) =>
      [playhead - n, playhead + n]).filter (asItSounded lane)
    (near.find? (clearOfAll lane)).or near.head?

/-- `split_placed`: the clips before the cut and those after it, each clip
that runs over it cut in two; `none` if a file is not cut. -/
def halves (q : Nat) (at' : Int) : List (Clip α) → Option (List (Clip α) × List (Clip α))
  | [] => some ([], [])
  | c :: rest =>
    match halves q at' rest with
    | none => none
    | some (firsts, seconds) =>
      if isCut c at' then
        match splitFrames q c.frames (at' - c.start) with
        | none => none
        | some (a, b) =>
          some (⟨c.id, c.start, measure q a.length, a⟩ :: firsts,
            ⟨c.id, c.start + (at' - c.start), measure q b.length, b⟩ :: seconds)
      else if c.start < at' then some (c :: firsts, seconds)
      else some (firsts, c :: seconds)

/-- "Split take at playhead". -/
def splitLane (q : Nat) (lane : List (Clip α)) (playhead : Int) :
    Option (List (Clip α) × List (Clip α)) :=
  (splitAt lane playhead).bind (halves q · lane)

/-! ### Merging -/

/-- Whether a clip of `a` lies over one of `b` (`clips_overlap_at`). -/
def overlap (a b : List (Clip α)) : Bool :=
  a.any fun x => b.any fun y => max x.start y.start < min x.stop y.stop

def lengthSlack : Int := 20

/-- `MAX_PLAYBACK_DURATION`, an hour. -/
def maxLength : Int := 3600000

/-- A clip of the upper take, one of the lower, and whether the upper is the
earlier. -/
structure Pair where
  upper : Nat
  lower : Nat
  topFirst : Bool
  deriving Repr, DecidableEq

/-- How far apart two clips may be: not at all, then a little. -/
def meets (slack topFirst : Bool) (t b : Clip α) : Bool :=
  let (first, second) := if topFirst then (t, b) else (b, t)
  let apart := second.start - first.stop
  if slack then 1 ≤ apart && apart ≤ lengthSlack else apart == 0

/-- One turn of `split_halves`' loops. -/
def pairOne (upper lower : List (Clip α)) (slack : Bool) (i : Nat) (topFirst : Bool)
    (pairs : List Pair) : List Pair :=
  if pairs.any (·.upper == i) then pairs
  else
    match upper[i]? with
    | none => pairs
    | some t =>
      let below := (List.range lower.length).filter fun n =>
        !pairs.any (·.lower == n) && (lower[n]?).any (meets slack topFirst t)
      match below.head?.bind (lower[·]?) with
      | none => pairs
      | some met =>
        let over := (List.range upper.length).filter fun n =>
          !pairs.any (·.upper == n) && (upper[n]?).any (meets slack topFirst · met)
        if over.length ≠ below.length then pairs
        else
          let b := below.getD (over.idxOf i) 0
          let crosses := pairs.any fun p => decide (p.upper < i) != decide (p.lower < b)
          if crosses || t.dur + ((lower[b]?).map (·.dur)).getD 0 > maxLength then pairs
          else pairs ++ [⟨i, b, topFirst⟩]

/-- `split_halves`: the clips of the two takes that touch, each with the
other. (In the order found; the app sorts them, and joins each on its own.) -/
def splitHalves (upper lower : List (Clip α)) : List Pair :=
  [false, true].foldl (init := []) fun pairs slack =>
    (List.range upper.length).foldl (init := pairs) fun pairs i =>
      [true, false].foldl (init := pairs) fun pairs topFirst =>
        pairOne upper lower slack i topFirst pairs

/-- `merge_joined`: a pair whose files meet as one clip (`concat_wav`); `none`
where they do not. -/
def join (q : Nat) (t b : Clip α) (topFirst : Bool) : Option (Clip α) :=
  let (first, second) := if topFirst then (t, b) else (b, t)
  if splices q first.frames (second.start - first.start) then
    let frames := first.frames ++ second.frames
    some ⟨first.id, first.start, measure q frames.length, frames⟩
  else none

/-- `merge_placed`: the upper take's clips in their order, a joined one over
the clips its lower half lay over. `i` is the first of `upper`'s number,
`placed` how many of the lower take's clips are placed. -/
def weave (q : Nat) (pairs : List Pair) (lower : List (Clip α)) :
    Nat → Nat → List (Clip α) → List (Clip α)
  | _, placed, [] => lower.drop placed
  | i, placed, t :: rest =>
    let joined := (pairs.find? (·.upper == i)).bind fun p =>
      if p.lower < placed then none
      else (lower[p.lower]?).bind fun b => (join q t b p.topFirst).map (p.lower, ·)
    match joined with
    | none => t :: weave q pairs lower (i + 1) placed rest
    | some (at', c) =>
      (lower.drop placed).take (at' - placed) ++ c :: weave q pairs lower (i + 1) (at' + 1) rest

/-- "Merge with take below"; `none` where it is refused. -/
def mergeLanes (q : Nat) (upper lower : List (Clip α)) : Option (List (Clip α)) :=
  if upper.isEmpty || lower.isEmpty || overlap upper lower then none
  else some (weave q (splitHalves upper lower) lower 0 0 upper)

/-! ### Notes and technique markers -/

/-- A note or technique marker. -/
structure Mark where
  id : Nat
  pos : Int
  stop : Option Int
  deriving Repr, DecidableEq

/-- `MIN_MARKER_RANGE_MS`. -/
def minRange : Int := 120

/-- `clamp_note_end`, `clamp_marker_end`. -/
def clampEnd (at' : Int) (m : Mark) : Mark :=
  match m.stop with
  | some stop =>
    if stop > at' then { m with stop := if at' - m.pos < minRange then none else some at' } else m
  | none => m

/-- The marks of a split's two takes. -/
def splitMarks (at' : Int) (marks : List Mark) : List Mark × List Mark :=
  ((marks.filter fun m => decide (m.pos < at')).map (clampEnd at'),
   marks.filter fun m => decide (m.pos ≥ at'))

/-- `sort_by_key(|n| n.position_ms)`: stable. -/
def insertMark (m : Mark) : List Mark → List Mark
  | [] => [m]
  | x :: xs => if m.pos ≤ x.pos then m :: x :: xs else x :: insertMark m xs

/-- The marks of a merged take. -/
def mergeMarks (upper lower : List Mark) : List Mark := (upper ++ lower).foldr insertMark []

/-! ## What is heard is what the lane plays -/

/-- The clips' times, as `lane_pieces` takes them. -/
def times (lane : List (Clip α)) : List (Int × Int) := lane.map fun c => (c.start, c.dur)

theorem on_iff (c : Clip α) (t : Int) : c.on t = true ↔ Covers (spanOf (c.start, c.dur)) t := by
  simp only [Clip.on, Clip.stop, Covers, spanOf, Bool.and_eq_true, decide_eq_true_eq]; omega

/-- The clip on top covers `t`, and none above it does. -/
theorem top_iff (lane : List (Clip α)) (t : Int) (c : Clip α) :
    top lane t = some c ↔
      ∃ below above, lane = below ++ c :: above ∧ c.on t = true ∧ ∀ d ∈ above, d.on t = false := by
  induction lane with
  | nil => simp [top]
  | cons x xs ih =>
    rw [top, Option.or_eq_some_iff, ih]
    constructor
    · rintro (⟨B, A, rfl, h1, h2⟩ | ⟨hn, h⟩)
      · exact ⟨x :: B, A, rfl, h1, h2⟩
      · split at h
        · rename_i hx
          cases h
          refine ⟨[], xs, rfl, hx, ?_⟩
          intro d hd
          rw [← Bool.not_eq_true]
          intro hdt
          obtain ⟨B, A, e⟩ := List.append_of_mem hd
          -- One of those above is on top then.
          have : ∀ l : List (Clip α), (∃ d ∈ l, d.on t = true) → top l t ≠ none := by
            intro l
            induction l with
            | nil => rintro ⟨_, h, _⟩; cases h
            | cons y ys ih' =>
              rintro ⟨e, he, het⟩
              rw [top]
              rcases List.mem_cons.mp he with rfl | he
              · simp [het]
              · have := ih' ⟨e, he, het⟩
                intro h
                rw [Option.or_eq_none_iff] at h
                exact this h.1
          exact this xs ⟨d, hd, hdt⟩ hn
        · cases h
    · rintro ⟨B, A, e, h1, h2⟩
      cases B with
      | nil =>
        simp only [List.nil_append, List.cons.injEq] at e
        obtain ⟨rfl, rfl⟩ := e
        right
        refine ⟨?_, by simp [h1]⟩
        clear ih
        induction xs with
        | nil => rfl
        | cons y ys ih' =>
          rw [top, ih' (fun d hd => h2 d (List.mem_cons_of_mem _ hd)),
            h2 y (List.mem_cons_self ..)]
          rfl
      | cons b B =>
        simp only [List.cons_append, List.cons.injEq] at e
        obtain ⟨rfl, rfl⟩ := e
        exact Or.inl ⟨B, A, rfl, h1, h2⟩

theorem top_none_iff (lane : List (Clip α)) (t : Int) :
    top lane t = none ↔ ∀ d ∈ lane, d.on t = false := by
  induction lane with
  | nil => simp [top]
  | cons x xs ih =>
    rw [top, Option.or_eq_none_iff, ih]
    simp only [List.mem_cons, forall_eq_or_imp, ite_eq_right_iff, reduceCtorEq, imp_false,
      Bool.not_eq_true]
    exact and_comm

theorem getElem?_mid (below above : List (Clip α)) (c : Clip α) :
    (times (below ++ c :: above))[below.length]? = some (c.start, c.dur) := by simp [times]

/-- Those above a clip on the lane, by their numbers and by their places. -/
theorem above_iff (below above : List (Clip α)) (c : Clip α) (t : Int) :
    (∃ k s, below.length < k ∧ ((times (below ++ c :: above)).map spanOf)[k]? = some s ∧
      Covers s t) ↔ ∃ d ∈ above, d.on t = true := by
  have at' : ∀ i, ((times (below ++ c :: above)).map spanOf)[below.length + 1 + i]? =
      above[i]?.map fun d => spanOf (d.start, d.dur) := by
    intro i
    simp only [times, List.map_append, List.map_cons, List.map_map]
    rw [List.getElem?_append_right (by simp; omega), List.length_map,
      show below.length + 1 + i - below.length = i + 1 by omega]
    simp [Function.comp_def]
  constructor
  · rintro ⟨k, s, hk, hs, hc⟩
    rw [show k = below.length + 1 + (k - below.length - 1) by omega, at',
      Option.map_eq_some_iff] at hs
    obtain ⟨d, hd, rfl⟩ := hs
    exact ⟨d, List.mem_of_getElem? hd, (on_iff d t).mpr hc⟩
  · rintro ⟨d, hd, h⟩
    obtain ⟨i, hi⟩ := List.mem_iff_getElem?.mp hd
    exact ⟨below.length + 1 + i, spanOf (d.start, d.dur), by omega, by rw [at', hi]; rfl,
      (on_iff d t).mp h⟩

/-- The topmost clip as `Lanes` counts it, by its number, and by its place. -/
theorem topmost_split (lane : List (Clip α)) (t : Int) (k : Nat) :
    Topmost ((times lane).map spanOf) t k ↔
      ∃ below c above, lane = below ++ c :: above ∧ below.length = k ∧ c.on t = true ∧
        ∀ d ∈ above, d.on t = false := by
  constructor
  · rintro ⟨⟨s, hs, hst⟩, hab⟩
    simp only [times, List.map_map, List.getElem?_map, Option.map_eq_some_iff,
      Function.comp] at hs
    obtain ⟨c, hk, rfl⟩ := hs
    obtain ⟨hlt, hget⟩ := List.getElem?_eq_some_iff.mp hk
    have e : lane = lane.take k ++ c :: lane.drop (k + 1) := by
      rw [← hget, List.getElem_cons_drop, List.take_append_drop]
    have hB : (lane.take k).length = k := by rw [List.length_take]; omega
    refine ⟨lane.take k, c, lane.drop (k + 1), e, hB, (on_iff c t).mpr hst, ?_⟩
    intro d hd
    rw [← Bool.not_eq_true]
    intro hdt
    obtain ⟨j, s, hj, hs, hc⟩ := (above_iff (lane.take k) _ c t).mpr ⟨d, hd, hdt⟩
    rw [← e] at hs
    exact hab j s (hB ▸ hj) hs hc
  · rintro ⟨B, c, A, rfl, rfl, h1, h2⟩
    refine ⟨⟨spanOf (c.start, c.dur), by simp [times], (on_iff c t).mp h1⟩, ?_⟩
    intro j d hj hd hc
    obtain ⟨x, hx, h⟩ := (above_iff B A c t).mp ⟨j, d, hj, hd, hc⟩
    rw [h2 x hx] at h
    cases h

theorem top_topmost (lane : List (Clip α)) (t : Int) (c : Clip α) :
    top lane t = some c ↔
      ∃ k, lane[k]? = some c ∧ Topmost ((times lane).map spanOf) t k := by
  simp only [top_iff, topmost_split]
  constructor
  · rintro ⟨B, A, rfl, h1, h2⟩
    exact ⟨B.length, by simp, B, c, A, rfl, rfl, h1, h2⟩
  · rintro ⟨_, hk, B, c', A, rfl, rfl, h1, h2⟩
    simp only [List.getElem?_append_right (Nat.le_refl _), Nat.sub_self, List.getElem?_cons_zero,
      Option.some.injEq] at hk
    subst hk
    exact ⟨B, A, rfl, h1, h2⟩

/-- **What is heard is what the lane plays**: a piece of `lane_pieces` (see
`Lanes`), from the millisecond of its file that lies there. -/
theorem play_is_played (q : Nat) (lane : List (Clip α)) (t : Int) (s : List α) :
    play q lane t = some s ↔
      ∃ p ∈ lanePieces (times lane), p.start ≤ t ∧ t < p.start + p.dur ∧
        ∃ c, lane[p.clip]? = some c ∧
          s = (c.frames.drop (q * (p.src + (t - p.start)).toNat)).take q := by
  simp only [play, Option.map_eq_some_iff, top_topmost]
  constructor
  · rintro ⟨c, ⟨k, hk, ht⟩, rfl⟩
    obtain ⟨p, hp, hpk, h1, h2, hm⟩ := (Vocara.Lanes.plays_topmost (times lane) t k (t - c.start)).mpr
      ⟨ht, (c.start, c.dur), by simp [times, hk], rfl⟩
    exact ⟨p, hp, h1, h2, c, hpk ▸ hk, by rw [Clip.sound, hm]⟩
  · rintro ⟨p, hp, h1, h2, c, hc, rfl⟩
    obtain ⟨ht, c', hc', hm⟩ := (Vocara.Lanes.plays_topmost (times lane) t p.clip _).mp
      ⟨p, hp, rfl, h1, h2, rfl⟩
    refine ⟨c, ⟨p.clip, hc, ht⟩, ?_⟩
    simp only [times, List.getElem?_map, hc, Option.map_some, Option.some.injEq] at hc'
    subst hc'
    rw [Clip.sound, hm]

/-! ## Cutting files -/

/-- **No frame is lost or doubled**: the two files a split writes are the
source's frames, in order. -/
theorem splitFrames_keeps (q : Nat) (frames : List α) (ms : Int) (a b : List α)
    (h : splitFrames q frames ms = some (a, b)) :
    a ++ b = frames ∧ a ≠ [] ∧ b ≠ [] := by
  unfold splitFrames at h
  split at h
  · cases h
  · rename_i hn
    simp only [Option.some.injEq, Prod.mk.injEq] at h
    obtain ⟨rfl, rfl⟩ := h
    refine ⟨List.take_append_drop .., ?_, ?_⟩
    · intro h
      have := congrArg List.length h
      simp only [List.length_take, List.length_nil] at this
      omega
    · intro h
      have := congrArg List.length h
      simp only [List.length_drop, List.length_nil] at this
      omega

/-- And the first is just as long as asked, where the source is longer. -/
theorem splitFrames_at (q : Nat) (frames : List α) (ms : Int) (hq : 0 < q) (h0 : 1 ≤ ms)
    (h : q * ms < frames.length) :
    splitFrames q frames ms =
      some (frames.take (q * ms.toNat), frames.drop (q * ms.toNat)) := by
  obtain ⟨n, rfl⟩ := Int.eq_ofNat_of_zero_le (by omega : 0 ≤ ms)
  have h1 : 1 ≤ q * n := Nat.mul_pos hq (by omega)
  have h2 : ((q : Int) * n) = ((q * n : Nat) : Int) := by simp
  simp only [Int.toNat_natCast] at h ⊢
  rw [h2] at h
  unfold splitFrames
  rw [if_neg (by omega), h2]
  have : (max 1 (min ((q * n : Nat) : Int) (frames.length - 1 : Nat))).toNat = q * n := by omega
  simp only [this]

theorem measure_whole (q n r : Nat) (hq : 0 < q) :
    measure q (q * n + r) = n + measure q r := by
  unfold measure
  rw [show 2 * (q * n + r) + q = 2 * r + q + 2 * q * n by rw [Nat.mul_add, Nat.mul_assoc]; omega,
    Nat.add_mul_div_left _ _ (by omega)]
  omega

/-- A file is longer than a millisecond less than it measures. -/
theorem measure_long (q n : Nat) (ms : Int) (hq : 0 < q) (h0 : 0 ≤ ms) (h : ms < measure q n) :
    q * ms < n := by
  obtain ⟨m, rfl⟩ := Int.eq_ofNat_of_zero_le h0
  unfold measure at h
  have h : m + 1 ≤ (2 * n + q) / (2 * q) := by omega
  rw [Nat.le_div_iff_mul_le (by omega)] at h
  have e : (m + 1) * (2 * q) = 2 * (q * m) + 2 * q := by
    rw [Nat.add_mul, Nat.mul_comm m (2 * q), Nat.mul_assoc]; omega
  rw [e] at h
  have : ((q : Int) * m) = ((q * m : Nat) : Int) := by simp
  omega

/-! ## The split -/

/-- Every clip is as long as its file measures: so it is once imported,
recorded or cut. -/
def Measured (q : Nat) (lane : List (Clip α)) : Prop :=
  ∀ c ∈ lane, c.dur = measure q c.frames.length

/-- What the first take gets of a clip, and the second. -/
def firstPart (q : Nat) (at' : Int) (c : Clip α) : Option (Clip α) :=
  if isCut c at' then some ⟨c.id, c.start, at' - c.start, c.frames.take (q * (at' - c.start).toNat)⟩
  else if c.start < at' then some c else none

def secondPart (q : Nat) (at' : Int) (c : Clip α) : Option (Clip α) :=
  if isCut c at' then some ⟨c.id, at', c.stop - at', c.frames.drop (q * (at' - c.start).toNat)⟩
  else if c.start < at' then none else some c

/-- No half of a clip cut at `at` is below two milliseconds. -/
def Whole (lane : List (Clip α)) (at' : Int) : Prop :=
  ∀ c ∈ lane, isCut c at' = true → at' - c.start > 1 ∧ c.stop - at' > 1

theorem cut_files (q : Nat) (hq : 0 < q) (at' : Int) (c : Clip α)
    (hm : c.dur = measure q c.frames.length) (h1 : at' - c.start > 1) (h2 : c.stop - at' > 1) :
    q * (at' - c.start).toNat < c.frames.length ∧
    splitFrames q c.frames (at' - c.start) =
      some (c.frames.take (q * (at' - c.start).toNat), c.frames.drop (q * (at' - c.start).toNat)) ∧
    measure q (c.frames.take (q * (at' - c.start).toNat)).length = at' - c.start ∧
    measure q (c.frames.drop (q * (at' - c.start).toNat)).length = c.stop - at' := by
  unfold Clip.stop at h2 ⊢
  have hl := measure_long q c.frames.length (at' - c.start) hq (by omega) (by omega)
  obtain ⟨n, hn⟩ := Int.eq_ofNat_of_zero_le (by omega : 0 ≤ at' - c.start)
  have hl' : q * n < c.frames.length := by
    rw [hn, show ((q : Int) * n) = ((q * n : Nat) : Int) by simp] at hl; omega
  refine ⟨by rw [hn]; exact hl', splitFrames_at q c.frames _ hq (by omega) hl, ?_, ?_⟩
  · rw [hn, List.length_take, Int.toNat_natCast, Nat.min_eq_left (by omega)]
    have := measure_whole q n 0 hq
    have z : measure q 0 = 0 := by
      unfold measure; rw [Nat.div_eq_of_lt (by omega)]; rfl
    rw [Nat.add_zero, z] at this; omega
  · rw [hn, List.length_drop, Int.toNat_natCast]
    have := measure_whole q n (c.frames.length - q * n) hq
    rw [show q * n + (c.frames.length - q * n) = c.frames.length by omega] at this
    omega

theorem halves_eq (q : Nat) (hq : 0 < q) (at' : Int) (lane : List (Clip α))
    (hm : Measured q lane) (hw : Whole lane at') :
    halves q at' lane =
      some (lane.filterMap (firstPart q at'), lane.filterMap (secondPart q at')) := by
  induction lane with
  | nil => rfl
  | cons c rest ih =>
    rw [halves, ih (fun d hd => hm d (List.mem_cons_of_mem _ hd))
      (fun d hd => hw d (List.mem_cons_of_mem _ hd))]
    simp only
    by_cases hc : isCut c at' = true
    · obtain ⟨h1, h2⟩ := hw c (List.mem_cons_self ..) hc
      obtain ⟨_, e, e1, e2⟩ := cut_files q hq at' c (hm c (List.mem_cons_self ..)) h1 h2
      rw [if_pos hc, e]
      simp only [firstPart, secondPart, hc, if_true, List.filterMap_cons, e1, e2,
        show c.start + (at' - c.start) = at' by omega]
    · rw [if_neg hc]
      by_cases hs : c.start < at'
      · simp [firstPart, secondPart, hc, hs]
      · simp [firstPart, secondPart, hc, hs]

theorem not_cut {c : Clip α} {at' : Int} (h : ¬ isCut c at' = true) :
    at' ≤ c.start ∨ c.stop ≤ at' := by
  simp only [isCut, Bool.and_eq_true, decide_eq_true_eq] at h; omega

theorem firstPart_on (q : Nat) (at' : Int) (c : Clip α) (t : Int) :
    ((firstPart q at' c).any (·.on t)) = (decide (t < at') && c.on t) := by
  unfold firstPart
  split
  · rename_i h
    simp only [isCut, Bool.and_eq_true, decide_eq_true_eq] at h
    simp only [Option.any_some, Clip.on, Clip.stop] at h ⊢
    rw [Bool.eq_iff_iff]; simp only [Bool.and_eq_true, decide_eq_true_eq]; omega
  · rename_i h
    have h := not_cut h
    split
    · simp only [Option.any_some, Clip.on] at h ⊢
      rw [Bool.eq_iff_iff]; simp only [Bool.and_eq_true, decide_eq_true_eq]; omega
    · simp only [Option.any_none, Clip.on] at h ⊢
      rw [Bool.eq_iff_iff]
      simp only [Bool.false_eq_true, Bool.and_eq_true, decide_eq_true_eq, false_iff]; omega

theorem secondPart_on (q : Nat) (at' : Int) (c : Clip α) (t : Int) :
    ((secondPart q at' c).any (·.on t)) = (decide (at' ≤ t) && c.on t) := by
  unfold secondPart
  split
  · rename_i h
    simp only [isCut, Bool.and_eq_true, decide_eq_true_eq] at h
    simp only [Option.any_some, Clip.on, Clip.stop] at h ⊢
    rw [Bool.eq_iff_iff]; simp only [Bool.and_eq_true, decide_eq_true_eq]; omega
  · rename_i h
    have h := not_cut h
    split
    · simp only [Option.any_none, Clip.on] at h ⊢
      rw [Bool.eq_iff_iff]
      simp only [Bool.false_eq_true, Bool.and_eq_true, decide_eq_true_eq, false_iff]; omega
    · simp only [Option.any_some, Clip.on] at h ⊢
      rw [Bool.eq_iff_iff]; simp only [Bool.and_eq_true, decide_eq_true_eq]; omega

/-- A lane of parts of a lane's clips has on top the part of the clip on top,
if each part covers the time its clip does (while `when`). -/
theorem top_parts (part : Clip α → Option (Clip α)) (when : Bool) (t : Int)
    (h : ∀ c, (part c).any (·.on t) = (when && c.on t)) (lane : List (Clip α)) :
    top (lane.filterMap part) t = if when then (top lane t).bind part else none := by
  induction lane with
  | nil => simp [top]
  | cons c rest ih =>
    have hc := h c
    rw [List.filterMap_cons]
    cases hp : part c with
    | none =>
      rw [hp, Option.any_none] at hc
      simp only [ih, top]
      cases when
      · simp
      · simp only [Bool.true_and] at hc
        simp [← hc]
    | some d =>
      rw [hp, Option.any_some] at hc
      simp only [top, ih, hc]
      cases when
      · simp
      · simp only [Bool.true_and, if_true]
        cases hx : top rest t with
        | none => cases c.on t <;> simp [hp]
        | some x =>
          -- The part of a clip that covers `t` is there.
          obtain ⟨_, _, _, hxt, _⟩ := (top_iff rest t x).mp hx
          have hx' := h x
          rw [hxt] at hx'
          cases hpx : part x with
          | none => rw [hpx] at hx'; cases hx'
          | some y => simp [hpx]

/-- The part plays what the clip does. -/
theorem firstPart_sound (q : Nat) (at' t : Int) (c d : Clip α) (h : firstPart q at' c = some d)
    (h0 : c.start ≤ t) (ht : t < at') : d.sound q t = c.sound q t := by
  unfold firstPart at h
  split at h
  · cases h
    unfold Clip.sound
    simp only
    rw [List.drop_take, List.take_take]
    congr 1
    obtain ⟨n, hn⟩ := Int.eq_ofNat_of_zero_le (by omega : 0 ≤ t - c.start)
    obtain ⟨m, hm⟩ := Int.eq_ofNat_of_zero_le (by omega : 0 ≤ at' - t - 1)
    rw [hn, show at' - c.start = ((n + m + 1 : Nat) : Int) by omega]
    simp only [Int.toNat_natCast]
    rw [Nat.mul_add, Nat.mul_add]
    omega
  · split at h
    · cases h; rfl
    · cases h

theorem secondPart_sound (q : Nat) (at' t : Int) (c d : Clip α) (h : secondPart q at' c = some d)
    (h0 : c.start ≤ t) (ht : at' ≤ t) : d.sound q t = c.sound q t := by
  unfold secondPart at h
  split at h
  · rename_i hc
    cases h
    simp only [isCut, Bool.and_eq_true, decide_eq_true_eq] at hc
    unfold Clip.sound
    simp only
    rw [List.drop_drop, ← Nat.mul_add]
    congr 3
    omega
  · split at h
    · cases h
    · cases h; rfl

theorem splitAt_spec (lane : List (Clip α)) (playhead at' : Int)
    (h : splitAt lane playhead = some at') :
    playhead - 20 ≤ at' ∧ at' ≤ playhead + 20 ∧ asItSounded lane at' = true := by
  unfold splitAt at h
  split at h
  · cases h
  simp only at h
  have hm : at' ∈ ((List.range (cutShift + 1)).flatMap fun (n : Nat) =>
      [playhead - n, playhead + n]).filter (asItSounded lane) := by
    rcases Option.or_eq_some_iff.mp h with h | ⟨_, h⟩
    · exact List.mem_of_find?_eq_some h
    · exact List.mem_of_mem_head? h
  rw [List.mem_filter, List.mem_flatMap] at hm
  obtain ⟨⟨n, hn, hat⟩, ha⟩ := hm
  simp only [List.mem_range, cutShift] at hn
  simp only [List.mem_cons, List.not_mem_nil, or_false] at hat
  exact ⟨by omega, by omega, ha⟩

theorem sounded_whole {lane : List (Clip α)} {at' : Int} (h : asItSounded lane at' = true) :
    Whole lane at' := by
  intro c hc hcut
  simp only [asItSounded, Bool.and_eq_true, List.all_eq_true, List.mem_filter,
    decide_eq_true_eq] at h
  exact h.1.1.2 c ⟨hc, hcut⟩

/-- What a split gives, in one: where it is cut, and both takes' clips. -/
theorem splitLane_eq (q : Nat) (hq : 0 < q) (lane : List (Clip α)) (hm : Measured q lane)
    (playhead : Int) (first second : List (Clip α))
    (h : splitLane q lane playhead = some (first, second)) :
    ∃ at', splitAt lane playhead = some at' ∧ asItSounded lane at' = true ∧
      first = lane.filterMap (firstPart q at') ∧ second = lane.filterMap (secondPart q at') := by
  unfold splitLane at h
  obtain ⟨at', hat, h⟩ := Option.bind_eq_some_iff.mp h
  have hs := (splitAt_spec lane playhead at' hat).2.2
  rw [halves_eq q hq at' lane hm (sounded_whole hs)] at h
  cases h
  exact ⟨at', hat, hs, rfl, rfl⟩

theorem play_first (q : Nat) (at' t : Int) (lane : List (Clip α)) :
    play q (lane.filterMap (firstPart q at')) t = if t < at' then play q lane t else none := by
  unfold play
  rw [top_parts (firstPart q at') (decide (t < at')) t (firstPart_on q at' · t)]
  by_cases h : t < at'
  · simp only [h, decide_true, if_true]
    cases hc : top lane t with
    | none => rfl
    | some c =>
      obtain ⟨_, _, _, ht, _⟩ := (top_iff lane t c).mp hc
      have hp := firstPart_on q at' c t
      simp only [h, ht, decide_true, Bool.and_self] at hp
      simp only [Option.bind_some, Option.map_some]
      cases hd : firstPart q at' c with
      | none => rw [hd] at hp; cases hp
      | some d =>
        simp only [Clip.on, Bool.and_eq_true, decide_eq_true_eq] at ht
        rw [Option.map_some, firstPart_sound q at' t c d hd ht.1 h]
  · simp [h]

theorem play_second (q : Nat) (at' t : Int) (lane : List (Clip α)) :
    play q (lane.filterMap (secondPart q at')) t = if at' ≤ t then play q lane t else none := by
  unfold play
  rw [top_parts (secondPart q at') (decide (at' ≤ t)) t (secondPart_on q at' · t)]
  by_cases h : at' ≤ t
  · simp only [h, decide_true, if_true]
    cases hc : top lane t with
    | none => rfl
    | some c =>
      obtain ⟨_, _, _, ht, _⟩ := (top_iff lane t c).mp hc
      have hp := secondPart_on q at' c t
      simp only [h, ht, decide_true, Bool.and_self] at hp
      simp only [Option.bind_some, Option.map_some]
      cases hd : secondPart q at' c with
      | none => rw [hd] at hp; cases hp
      | some d =>
        simp only [Clip.on, Bool.and_eq_true, decide_eq_true_eq] at ht
        rw [Option.map_some, secondPart_sound q at' t c d hd ht.1 h]
  · simp [h]

/-- **A split changes nothing that is heard**: it cuts within 20 ms of the
playhead; before the cut the first take plays what the lane did, frame for
frame, and nothing after it; from the cut on the second does. -/
theorem split_plays_the_same (q : Nat) (hq : 0 < q) (lane : List (Clip α)) (hm : Measured q lane)
    (playhead : Int) (first second : List (Clip α))
    (h : splitLane q lane playhead = some (first, second)) :
    ∃ at', playhead - 20 ≤ at' ∧ at' ≤ playhead + 20 ∧
      ∀ t, play q first t = (if t < at' then play q lane t else none) ∧
        play q second t = (if at' ≤ t then play q lane t else none) := by
  obtain ⟨at', hat, _, rfl, rfl⟩ := splitLane_eq q hq lane hm playhead first second h
  obtain ⟨h1, h2, _⟩ := splitAt_spec lane playhead at' hat
  exact ⟨at', h1, h2, fun t => ⟨play_first q at' t lane, play_second q at' t lane⟩⟩

/-- **No frame of any clip is lost or doubled, and the halves meet**: a clip
goes to the take on its side of the cut as it is, or is cut there into two
that are its frames in order, the second beginning where the first ends. -/
theorem split_keeps_every_frame (q : Nat) (hq : 0 < q) (lane : List (Clip α))
    (hm : Measured q lane) (playhead : Int) (first second : List (Clip α))
    (h : splitLane q lane playhead = some (first, second)) (c : Clip α) (hc : c ∈ lane) :
    c ∈ first ∨ c ∈ second ∨ ∃ a ∈ first, ∃ b ∈ second,
      a.frames ++ b.frames = c.frames ∧ a.start = c.start ∧ a.stop = b.start ∧
        b.stop = c.stop ∧ q * a.dur = a.frames.length ∧ b.dur = measure q b.frames.length := by
  obtain ⟨at', _, hs, rfl, rfl⟩ := splitLane_eq q hq lane hm playhead first second h
  by_cases hcut : isCut c at' = true
  · obtain ⟨h1, h2⟩ := sounded_whole hs c hc hcut
    obtain ⟨hl, _, _, e⟩ := cut_files q hq at' c (hm c hc) h1 h2
    refine Or.inr (Or.inr
      ⟨⟨c.id, c.start, at' - c.start, c.frames.take (q * (at' - c.start).toNat)⟩,
        List.mem_filterMap.mpr ⟨c, hc, by rw [firstPart, if_pos hcut]⟩,
        ⟨c.id, at', c.stop - at', c.frames.drop (q * (at' - c.start).toNat)⟩,
        List.mem_filterMap.mpr ⟨c, hc, by rw [secondPart, if_pos hcut]⟩, ?_, rfl, ?_, ?_, ?_, ?_⟩)
    · exact List.take_append_drop ..
    · simp only [Clip.stop]; omega
    · simp only [Clip.stop]; omega
    · simp only [List.length_take]
      rw [Nat.min_eq_left (by omega)]
      obtain ⟨n, hn⟩ := Int.eq_ofNat_of_zero_le (by omega : 0 ≤ at' - c.start)
      rw [hn]; simp
    · exact e.symm
  · by_cases hst : c.start < at'
    · exact Or.inl (List.mem_filterMap.mpr ⟨c, hc, by rw [firstPart, if_neg hcut, if_pos hst]⟩)
    · exact Or.inr (Or.inl
        (List.mem_filterMap.mpr ⟨c, hc, by rw [secondPart, if_neg hcut, if_neg hst]⟩))

/-! ### The fades -/

/-- A clip begins to be heard at `t` where it goes on before, hidden: there
the lane fades it in (`fades_in_iff`). -/
def FadesIn (lane : List (Clip α)) (t : Int) : Prop :=
  ∃ below c above, lane = below ++ c :: above ∧ c.on t = true ∧ (∀ d ∈ above, d.on t = false) ∧
    c.start < t ∧ ∃ d ∈ above, d.on (t - 1) = true

/-- And ends to be heard before `t` where it goes on after, hidden. -/
def FadesOut (lane : List (Clip α)) (t : Int) : Prop :=
  ∃ below c above, lane = below ++ c :: above ∧ c.on (t - 1) = true ∧
    (∀ d ∈ above, d.on (t - 1) = false) ∧ t < c.stop ∧ ∃ d ∈ above, d.on t = true

/-- A piece of the clip on top at `t`, from its place on the lane. -/
theorem piece_on_top {below above : List (Clip α)} {c : Clip α} {t : Int}
    (h1 : c.on t = true) (h2 : ∀ d ∈ above, d.on t = false) :
    ∃ p ∈ lanePieces (times (below ++ c :: above)), p.clip = below.length ∧ p.start ≤ t ∧
      t < p.start + p.dur ∧
      ∀ u, (∃ d ∈ above, d.on u = true) → u < p.start ∨ p.start + p.dur ≤ u := by
  have ht := (topmost_split _ t below.length).mpr ⟨below, c, above, rfl, rfl, h1, h2⟩
  obtain ⟨p, hp, hk, hs, hs', _⟩ := (Vocara.Lanes.plays_topmost _ t below.length
    (t - c.start)).mpr ⟨ht, (c.start, c.dur), getElem?_mid below above c, rfl⟩
  refine ⟨p, hp, hk, hs, hs', fun u hu => Classical.byContradiction fun hn => ?_⟩
  -- Else it plays at `u`, too, under the one on top there.
  obtain ⟨⟨_, hab⟩, _⟩ := (Vocara.Lanes.plays_topmost _ u below.length _).mp
    ⟨p, hp, hk, by omega, by omega, rfl⟩
  obtain ⟨j, s, hj, hs, hc⟩ := (above_iff below above c u).mpr hu
  exact hab j s hj hs hc

/-- And back: the piece's clip, its place, and what lies over it. -/
theorem place_of_piece {lane : List (Clip α)} {p : Piece} (hp : p ∈ lanePieces (times lane))
    (t : Int) (h1 : p.start ≤ t) (h2 : t < p.start + p.dur) :
    ∃ below c above, lane = below ++ c :: above ∧ below.length = p.clip ∧ c.on t = true ∧
      (∀ d ∈ above, d.on t = false) ∧ (times lane)[p.clip]? = some (c.start, c.dur) := by
  obtain ⟨ht, _⟩ := (Vocara.Lanes.plays_topmost (times lane) t p.clip _).mp
    ⟨p, hp, rfl, h1, h2, rfl⟩
  obtain ⟨B, c, A, e, hB, h1, h2⟩ := (topmost_split lane t p.clip).mp ht
  exact ⟨B, c, A, e, hB, h1, h2, by rw [← hB, e]; exact getElem?_mid B A c⟩

/-- The lane's fades are `lane_pieces`'. -/
theorem fades_in_iff (lane : List (Clip α)) (t : Int) :
    FadesIn lane t ↔ ∃ p ∈ lanePieces (times lane), 0 < p.dur ∧ p.start = t ∧ p.fadeIn = true := by
  constructor
  · rintro ⟨B, c, A, rfl, h1, h2, h3, hd⟩
    obtain ⟨p, hp, hk, hs, hs', off⟩ := piece_on_top (below := B) h1 h2
    have hstart : p.start = t := by have := off _ hd; omega
    refine ⟨p, hp, by omega, hstart, (Vocara.Lanes.fade_in_at_cuts _ p hp (by omega)).mpr
      ⟨(c.start, c.dur), by rw [hk]; exact getElem?_mid B A c, ?_, ?_⟩⟩
    · rw [← on_iff]
      simp only [Clip.on, Bool.and_eq_true, decide_eq_true_eq] at h1 ⊢; omega
    · rw [hk, hstart]; exact (above_iff B A c _).mpr hd
  · rintro ⟨p, hp, hd, rfl, hf⟩
    obtain ⟨c', hc', hcov, hab⟩ := (Vocara.Lanes.fade_in_at_cuts _ p hp hd).mp hf
    obtain ⟨B, c, A, rfl, hB, h1, h2, hc⟩ := place_of_piece hp p.start (by omega) (by omega)
    rw [hc] at hc'; cases hc'
    refine ⟨B, c, A, rfl, h1, h2, ?_, (above_iff B A c _).mp (hB ▸ hab)⟩
    simp only [Covers, spanOf] at hcov; omega

theorem fades_out_iff (lane : List (Clip α)) (t : Int) :
    FadesOut lane t ↔
      ∃ p ∈ lanePieces (times lane), 0 < p.dur ∧ p.start + p.dur = t ∧ p.fadeOut = true := by
  constructor
  · rintro ⟨B, c, A, rfl, h1, h2, h3, hd⟩
    obtain ⟨p, hp, hk, hs, hs', off⟩ := piece_on_top (below := B) h1 h2
    have hstop : p.start + p.dur = t := by have := off _ hd; omega
    refine ⟨p, hp, by omega, hstop, (Vocara.Lanes.fade_out_at_cuts _ p hp (by omega)).mpr
      ⟨(c.start, c.dur), by rw [hk]; exact getElem?_mid B A c, ?_, ?_⟩⟩
    · rw [← on_iff]
      simp only [Clip.on, Bool.and_eq_true, decide_eq_true_eq] at h1 ⊢; omega
    · rw [hk, hstop]; exact (above_iff B A c _).mpr hd
  · rintro ⟨p, hp, hd, rfl, hf⟩
    obtain ⟨c', hc', hcov, hab⟩ := (Vocara.Lanes.fade_out_at_cuts _ p hp hd).mp hf
    obtain ⟨B, c, A, rfl, hB, h1, h2, hc⟩ :=
      place_of_piece hp (p.start + p.dur - 1) (by omega) (by omega)
    rw [hc] at hc'; cases hc'
    refine ⟨B, c, A, rfl, h1, h2, ?_, (above_iff B A c _).mp (hB ▸ hab)⟩
    simp only [Covers, spanOf, Clip.stop] at hcov ⊢; omega

/-- Where a lane is cut, it has no fade. -/
theorem no_fade_at_the_cut (q : Nat) (lane : List (Clip α)) (hm : Measured q lane) (at' : Int)
    (h : asItSounded lane at' = true) : ¬ FadesIn lane at' ∧ ¬ FadesOut lane at' := by
  simp only [asItSounded, Bool.and_eq_true, List.all_eq_true] at h
  have spans : (times lane).map spanOf = lane.map fun c => (c.start, c.stop) := by
    simp only [times, List.map_map]
    refine List.map_congr_left fun c hc => ?_
    have := hm c hc
    have : 0 ≤ measure q c.frames.length := Int.natCast_nonneg _
    simp only [Function.comp, spanOf, Clip.stop, Prod.mk.injEq, true_and]
    omega
  -- A piece that starts or ends there, of a clip that goes on, is not clear.
  have key : ∀ p ∈ lanePieces (times lane), 0 < p.dur → ∀ c, (times lane)[p.clip]? = some c →
      c.1 < at' → at' < c.1 + c.2 → p.start ≤ at' → at' ≤ p.start + p.dur →
      clear at' p.start (p.start + p.dur) = true := by
    intro p hp hd c hc h1 h2 h3 h4
    rcases Vocara.Lanes.mem_lanePieces _ p hp with h' | ⟨v, hv, _, _, _, _, hvs, _, rfl⟩
    · omega
    · rw [spans] at hv
      simp only [times, List.getElem?_map, Option.map_eq_some_iff] at hc
      obtain ⟨d, hdl, rfl⟩ := hc
      simp only at h1 h2 h3 h4 ⊢
      have := h.2 (v, d) (List.mem_filterMap.mpr ⟨v, hv, by
        simp only [hdl]
        rw [if_pos ⟨h3, by omega, by
          simp only [isCut, Clip.stop, Bool.and_eq_true, decide_eq_true_eq]; omega⟩]⟩)
      rw [show v.start + (v.stop - v.start) = v.stop by omega]
      exact this
  constructor
  · intro hf
    obtain ⟨p, hp, hd, e, hf⟩ := (fades_in_iff lane at').mp hf
    obtain ⟨c, hc, hcov, _⟩ := (Vocara.Lanes.fade_in_at_cuts _ p hp hd).mp hf
    obtain ⟨_, c', _, _, _, hon, _, hc'⟩ := place_of_piece hp at' (by omega) (by omega)
    rw [hc] at hc'; cases hc'
    simp only [Covers, spanOf] at hcov
    simp only [Clip.on, Clip.stop, Bool.and_eq_true, decide_eq_true_eq] at hon
    have := key p hp hd _ hc (by simp only; omega) (by simp only; omega) (by omega) (by omega)
    simp only [clear, cutClear, Bool.and_eq_true, decide_eq_true_eq] at this
    omega
  · intro hf
    obtain ⟨p, hp, hd, e, hf⟩ := (fades_out_iff lane at').mp hf
    obtain ⟨c, hc, hcov, _⟩ := (Vocara.Lanes.fade_out_at_cuts _ p hp hd).mp hf
    obtain ⟨_, c', _, _, _, hon, _, hc'⟩ := place_of_piece hp (at' - 1) (by omega) (by omega)
    rw [hc] at hc'; cases hc'
    simp only [Covers, spanOf] at hcov
    simp only [Clip.on, Clip.stop, Bool.and_eq_true, decide_eq_true_eq] at hon
    have := key p hp hd _ hc (by simp only; omega) (by simp only; omega) (by omega) (by omega)
    simp only [clear, cutClear, Bool.and_eq_true, decide_eq_true_eq] at this
    omega

/-- A lane's parts that cover a moment, if each does as its clip. -/
theorem parts_above {part : Clip α → Option (Clip α)} {t : Int}
    (h : ∀ c, (part c).any (·.on t) = c.on t) (lane : List (Clip α)) :
    (∃ d ∈ lane.filterMap part, d.on t = true) ↔ ∃ c ∈ lane, c.on t = true := by
  constructor
  · rintro ⟨d, hd, ht⟩
    obtain ⟨c, hc, e⟩ := List.mem_filterMap.mp hd
    exact ⟨c, hc, by rw [← h c, e]; exact ht⟩
  · rintro ⟨c, hc, ht⟩
    rw [← h c] at ht
    cases e : part c with
    | none => rw [e] at ht; cases ht
    | some d => rw [e] at ht; exact ⟨d, List.mem_filterMap.mpr ⟨c, hc, e⟩, ht⟩

theorem none_above {part : Clip α → Option (Clip α)} {t : Int}
    (h : ∀ c, (part c).any (·.on t) = c.on t) (lane : List (Clip α)) :
    (∀ d ∈ lane.filterMap part, d.on t = false) ↔ ∀ c ∈ lane, c.on t = false := by
  have := not_congr (parts_above h lane)
  simpa only [not_exists, not_and, Bool.not_eq_true] using this

/-- A lane of parts has the lane's clip on top at `on`, another at `off`, just
where the lane has: `P` is what tells a fade in from one out. -/
theorem parts_fade {part : Clip α → Option (Clip α)} {on off : Int} {P : Clip α → Prop}
    (h1 : ∀ c, (part c).any (·.on on) = c.on on) (h2 : ∀ c, (part c).any (·.on off) = c.on off)
    (hP : ∀ c d, part c = some d → c.on on = true → (P d ↔ P c)) (lane : List (Clip α)) :
    (∃ below c above, lane.filterMap part = below ++ c :: above ∧ c.on on = true ∧
      (∀ d ∈ above, d.on on = false) ∧ P c ∧ ∃ d ∈ above, d.on off = true) ↔
    ∃ below c above, lane = below ++ c :: above ∧ c.on on = true ∧
      (∀ d ∈ above, d.on on = false) ∧ P c ∧ ∃ d ∈ above, d.on off = true := by
  constructor
  · rintro ⟨B, d, A, e, h3, h4, h5, h6⟩
    obtain ⟨B', rest, rfl, rfl, hr⟩ := List.filterMap_eq_append_iff.mp e
    obtain ⟨B'', c, A', rfl, hB, hc, rfl⟩ := List.filterMap_eq_cons_iff.mp hr
    have hon : c.on on = true := by rw [← h1 c, hc]; exact h3
    refine ⟨B' ++ B'', c, A', by simp, hon, (none_above h1 A').mp h4, (hP c d hc hon).mp h5,
      (parts_above h2 A').mp h6⟩
  · rintro ⟨B, c, A, rfl, h3, h4, h5, h6⟩
    have := h1 c
    rw [h3] at this
    cases e : part c with
    | none => rw [e] at this; cases this
    | some d =>
      rw [e] at this
      exact ⟨B.filterMap part, d, A.filterMap part, by simp [e], this, (none_above h1 A).mpr h4,
        (hP c d e h3).mpr h5, (parts_above h2 A).mpr h6⟩

theorem firstPart_bounds {q : Nat} {at' : Int} {c d : Clip α} (h : firstPart q at' c = some d) :
    d.start = c.start ∧ d.stop ≤ at' ∧ (d.stop = c.stop ∨ d.stop = at' ∧ at' < c.stop) := by
  unfold firstPart at h
  split at h
  · rename_i hc
    cases h
    simp only [isCut, Bool.and_eq_true, decide_eq_true_eq] at hc
    dsimp only [Clip.stop] at hc ⊢
    omega
  · rename_i hc
    have := not_cut hc
    split at h
    · cases h; omega
    · cases h

theorem secondPart_bounds {q : Nat} {at' : Int} {c d : Clip α} (h : secondPart q at' c = some d) :
    d.stop = c.stop ∧ at' ≤ d.start ∧ (d.start = c.start ∨ d.start = at' ∧ c.start < at') := by
  unfold secondPart at h
  split at h
  · rename_i hc
    cases h
    simp only [isCut, Bool.and_eq_true, decide_eq_true_eq] at hc
    dsimp only [Clip.stop] at hc ⊢
    omega
  · split at h
    · cases h
    · cases h; omega

theorem first_on {q : Nat} {at' t : Int} (h : t < at') (c : Clip α) :
    (firstPart q at' c).any (·.on t) = c.on t := by
  rw [firstPart_on]; simp [h]

theorem second_on {q : Nat} {at' t : Int} (h : at' ≤ t) (c : Clip α) :
    (secondPart q at' c).any (·.on t) = c.on t := by
  rw [secondPart_on]; simp [h]

/-- **A split adds no fade, at the cut or elsewhere, and takes none away**:
what fades in or out on the lane does at the same times on its two takes. -/
theorem split_keeps_the_fades (q : Nat) (hq : 0 < q) (lane : List (Clip α))
    (hm : Measured q lane) (playhead : Int) (first second : List (Clip α))
    (h : splitLane q lane playhead = some (first, second)) (t : Int) :
    (FadesIn first t ∨ FadesIn second t ↔ FadesIn lane t) ∧
      (FadesOut first t ∨ FadesOut second t ↔ FadesOut lane t) := by
  obtain ⟨at', _, hs, rfl, rfl⟩ := splitLane_eq q hq lane hm playhead first second h
  obtain ⟨noIn, noOut⟩ := no_fade_at_the_cut q lane hm at' hs
  -- A take has no fade on the other side of the cut, nor at it.
  have in1 : at' ≤ t → ¬ FadesIn (lane.filterMap (firstPart q at')) t := by
    rintro ht ⟨B, d, A, e, hon, _⟩
    obtain ⟨c, _, hd⟩ := List.mem_filterMap.mp (e ▸ List.mem_append_right B (List.mem_cons_self ..))
    have := firstPart_bounds hd
    simp only [Clip.on, Bool.and_eq_true, decide_eq_true_eq] at hon; omega
  have out1 : at' ≤ t → ¬ FadesOut (lane.filterMap (firstPart q at')) t := by
    rintro ht ⟨B, d, A, e, _, _, hstop, _⟩
    obtain ⟨c, _, hd⟩ := List.mem_filterMap.mp (e ▸ List.mem_append_right B (List.mem_cons_self ..))
    have := firstPart_bounds hd
    omega
  have in2 : t ≤ at' → ¬ FadesIn (lane.filterMap (secondPart q at')) t := by
    rintro ht ⟨B, d, A, e, _, _, hstart, _⟩
    obtain ⟨c, _, hd⟩ := List.mem_filterMap.mp (e ▸ List.mem_append_right B (List.mem_cons_self ..))
    have := secondPart_bounds hd
    omega
  have out2 : t ≤ at' → ¬ FadesOut (lane.filterMap (secondPart q at')) t := by
    rintro ht ⟨B, d, A, e, hon, _⟩
    obtain ⟨c, _, hd⟩ := List.mem_filterMap.mp (e ▸ List.mem_append_right B (List.mem_cons_self ..))
    have := secondPart_bounds hd
    simp only [Clip.on, Bool.and_eq_true, decide_eq_true_eq] at hon; omega
  rcases Int.lt_trichotomy t at' with ht | rfl | ht
  · have i : FadesIn (lane.filterMap (firstPart q at')) t ↔ FadesIn lane t :=
      parts_fade (P := fun c => c.start < t) (first_on ht) (first_on (by omega))
        (fun c d hd _ => by have := firstPart_bounds hd; dsimp only; omega) lane
    have o : FadesOut (lane.filterMap (firstPart q at')) t ↔ FadesOut lane t :=
      parts_fade (P := fun c => t < c.stop) (first_on (by omega)) (first_on ht)
        (fun c d hd _ => by have := firstPart_bounds hd; omega) lane
    simp only [i, o, in2 (by omega), out2 (by omega), or_false, and_self]
  · simp only [in1 (by omega), out1 (by omega), in2 (by omega), out2 (by omega), noIn, noOut,
      or_false, and_self]
  · have i : FadesIn (lane.filterMap (secondPart q at')) t ↔ FadesIn lane t :=
      parts_fade (P := fun c => c.start < t) (second_on (by omega)) (second_on (by omega))
        (fun c d hd _ => by have := secondPart_bounds hd; omega) lane
    have o : FadesOut (lane.filterMap (secondPart q at')) t ↔ FadesOut lane t :=
      parts_fade (P := fun c => t < c.stop) (second_on (by omega)) (second_on (by omega))
        (fun c d hd _ => by have := secondPart_bounds hd; dsimp only; omega) lane
    simp only [i, o, in1 (by omega), out1 (by omega), false_or, and_self]

/-! ## The merge -/

/-- What a clip plays at `t`, if anything. -/
def Clip.here (q : Nat) (c : Clip α) (t : Int) : Option (List α) :=
  if c.on t then some (c.sound q t) else none

theorem play_cons (q : Nat) (c : Clip α) (above : List (Clip α)) (t : Int) :
    play q (c :: above) t = (play q above t).or (c.here q t) := by
  unfold play Clip.here
  rw [top]
  cases top above t <;> cases c.on t <;> rfl

theorem play_append (q : Nat) (below above : List (Clip α)) (t : Int) :
    play q (below ++ above) t = (play q above t).or (play q below t) := by
  induction below with
  | nil => simp [play, top]
  | cons c rest ih => rw [List.cons_append, play_cons, ih, play_cons, Option.or_assoc]

theorem play_silent (q : Nat) (lane : List (Clip α)) (t : Int) (h : ∀ c ∈ lane, c.on t = false) :
    play q lane t = none := by
  rw [play, (top_none_iff lane t).mpr h]; rfl

/-- Two files that meet as one clip play as one what they did as two. -/
theorem joined_here (q : Nat) (hq : 0 < q) (a b : Clip α) (t : Int)
    (ha : a.dur = measure q a.frames.length) (hb : b.dur = measure q b.frames.length)
    (h : splices q a.frames (b.start - a.start) = true) :
    (Clip.mk a.id a.start (measure q (a.frames ++ b.frames).length) (a.frames ++ b.frames)).here q t
      = (a.here q t).or (b.here q t) := by
  simp only [splices, decide_eq_true_eq] at h
  have h0 : 0 ≤ b.start - a.start := by
    apply Classical.byContradiction
    intro hn
    have : (q : Int) * (b.start - a.start) < 0 := Int.mul_neg_of_pos_of_neg (by omega) (by omega)
    omega
  obtain ⟨n, hn⟩ := Int.eq_ofNat_of_zero_le h0
  have hl : a.frames.length = q * n := by
    rw [hn, show ((q : Int) * n) = ((q * n : Nat) : Int) by simp] at h; omega
  have z : measure q 0 = 0 := by
    unfold measure; rw [Nat.div_eq_of_lt (by omega)]; rfl
  have hda : a.dur = n := by
    have := measure_whole q n 0 hq
    rw [ha, hl]; rw [Nat.add_zero, z] at this; omega
  have hdj : measure q (a.frames ++ b.frames).length = n + b.dur := by
    rw [List.length_append, hl, measure_whole q n _ hq, hb]
  have hb0 : 0 ≤ b.dur := by rw [hb]; exact Int.natCast_nonneg _
  unfold Clip.here Clip.on Clip.stop Clip.sound
  simp only [hdj, hda]
  by_cases h1 : a.start ≤ t
  · obtain ⟨k, hk⟩ := Int.eq_ofNat_of_zero_le (by omega : 0 ≤ t - a.start)
    by_cases h2 : t < b.start
    · -- In the first.
      have hkn : q * k + q ≤ q * n := by
        rw [← Nat.mul_succ]; exact Nat.mul_le_mul_left q (by omega)
      have e1 : (decide (a.start ≤ t) && decide (t < a.start + (n + b.dur))) = true := by
        simp only [Bool.and_eq_true, decide_eq_true_eq]; omega
      have e2 : (decide (a.start ≤ t) && decide (t < a.start + n)) = true := by
        simp only [Bool.and_eq_true, decide_eq_true_eq]; omega
      rw [if_pos e1, if_pos e2, Option.some_or, hk, Int.toNat_natCast,
        List.drop_append_of_le_length (by omega),
        List.take_append_of_le_length (by rw [List.length_drop]; omega)]
    · -- In the second.
      have e2 : (decide (a.start ≤ t) && decide (t < a.start + n)) = false := by
        rw [Bool.eq_false_iff]; simp only [ne_eq, Bool.and_eq_true, decide_eq_true_eq]; omega
      have e3 : (decide (a.start ≤ t) && decide (t < a.start + (n + b.dur))) =
          (decide (b.start ≤ t) && decide (t < b.start + b.dur)) := by
        rw [Bool.eq_iff_iff]; simp only [Bool.and_eq_true, decide_eq_true_eq]; omega
      have e4 : List.drop (q * (t - a.start).toNat) (a.frames ++ b.frames) =
          List.drop (q * (t - b.start).toNat) b.frames := by
        have hle : q * n ≤ q * (t - a.start).toNat := Nat.mul_le_mul_left q (by omega)
        rw [List.drop_append_eq_append_drop, List.drop_eq_nil_of_le (by omega), List.nil_append, hl,
          ← Nat.mul_sub]
        congr 2; omega
      rw [e2, e3, e4]; simp
  · have e1 : (decide (a.start ≤ t) && decide (t < a.start + (n + b.dur))) = false := by simp [h1]
    have e2 : (decide (a.start ≤ t) && decide (t < a.start + n)) = false := by simp [h1]
    have e3 : (decide (b.start ≤ t) && decide (t < b.start + b.dur)) = false := by
      rw [Bool.eq_false_iff]; simp only [ne_eq, Bool.and_eq_true, decide_eq_true_eq]; omega
    rw [e1, e2, e3]; rfl

/-- `join` gives a clip that plays what the two did, where only one does. -/
theorem join_here (q : Nat) (hq : 0 < q) (u l j : Clip α) (topFirst : Bool) (t : Int)
    (hu : u.dur = measure q u.frames.length) (hl : l.dur = measure q l.frames.length)
    (off : ¬ (u.on t = true ∧ l.on t = true)) (h : join q u l topFirst = some j) :
    j.here q t = (u.here q t).or (l.here q t) := by
  unfold join at h
  cases topFirst with
  | true =>
    simp only [if_true] at h
    split at h
    · rename_i hs
      cases h
      exact joined_here q hq u l t hu hl hs
    · cases h
  | false =>
    simp only [Bool.false_eq_true, if_false] at h
    split at h
    · rename_i hs
      cases h
      rw [joined_here q hq l u t hl hu hs]
      unfold Clip.here
      cases h1 : u.on t <;> cases h2 : l.on t <;> simp_all
    · cases h

/-- **Of two takes merged nothing is lost**: whichever halves were paired and
joined, the merged take plays what each of the two did, when it did. -/
theorem weave_plays (q : Nat) (hq : 0 < q) (pairs : List Pair) (lower : List (Clip α)) (t : Int)
    (hl : Measured q lower) (upper : List (Clip α)) :
    ∀ (i placed : Nat), Measured q upper →
      (∀ u ∈ upper, ∀ l ∈ lower, ¬ (u.on t = true ∧ l.on t = true)) →
      play q (weave q pairs lower i placed upper) t =
        (play q upper t).or (play q (lower.drop placed) t) := by
  induction upper with
  | nil => intro i placed _ _; simp [weave, play, top]
  | cons u rest ih =>
    intro i placed hu off
    have hu' : Measured q rest := fun c hc => hu c (List.mem_cons_of_mem _ hc)
    have off' : ∀ u ∈ rest, ∀ l ∈ lower, ¬ (u.on t = true ∧ l.on t = true) :=
      fun c hc => off c (List.mem_cons_of_mem _ hc)
    have offu := off u (List.mem_cons_self ..)
    -- Where `u` plays, no clip of the lower take does.
    have still : ∀ l : List (Clip α), (∀ c ∈ l, c ∈ lower) → u.on t = true → play q l t = none :=
      fun l hsub hon => play_silent q l t fun c hc => by
        rw [← Bool.not_eq_true]; exact fun h => offu c (hsub c hc) ⟨hon, h⟩
    unfold weave
    simp only
    split
    · rw [play_cons, ih _ _ hu' off', play_cons, Option.or_assoc, Option.or_assoc]
      congr 1
      by_cases hon : u.on t = true
      · rw [still _ (fun c hc => List.mem_of_mem_drop hc) hon]; simp
      · simp [Clip.here, hon]
    · rename_i at' j hj
      obtain ⟨p, _, hj⟩ := Option.bind_eq_some_iff.mp hj
      split at hj
      · cases hj
      rename_i hpl
      obtain ⟨b, hb, hj⟩ := Option.bind_eq_some_iff.mp hj
      obtain ⟨j', hj', e⟩ := Option.map_eq_some_iff.mp hj
      cases e
      obtain ⟨hlt, hget⟩ := List.getElem?_eq_some_iff.mp hb
      have hbm : b ∈ lower := List.mem_of_getElem? hb
      have parts : lower.drop placed =
          (lower.drop placed).take (p.lower - placed) ++ b :: lower.drop (p.lower + 1) := by
        have := List.take_append_drop (p.lower - placed) (lower.drop placed)
        rw [List.drop_drop, show placed + (p.lower - placed) = p.lower by omega,
          List.drop_eq_getElem_cons hlt, hget] at this
        exact this.symm
      rw [play_append, play_cons, ih _ _ hu' off', play_cons,
        join_here q hq u b _ p.topFirst t (hu u (List.mem_cons_self ..)) (hl b hbm)
          (offu b hbm) hj']
      conv => rhs; rw [parts, play_append, play_cons]
      simp only [Option.or_assoc]
      congr 1
      by_cases hon : u.on t = true
      · rw [still (lower.drop (p.lower + 1)) (fun c hc => List.mem_of_mem_drop hc) hon]
        simp
      · simp [Clip.here, hon]

theorem merge_plays_both (q : Nat) (hq : 0 < q) (upper lower merged : List (Clip α))
    (hu : Measured q upper) (hl : Measured q lower)
    (h : mergeLanes q upper lower = some merged) (t : Int) :
    play q merged t = (play q upper t).or (play q lower t) ∧
      (play q upper t = none ∨ play q lower t = none) := by
  unfold mergeLanes at h
  split at h
  · cases h
  rename_i hn
  cases h
  have off : ∀ u ∈ upper, ∀ l ∈ lower, ¬ (u.on t = true ∧ l.on t = true) := by
    rintro u hu l hl ⟨h1, h2⟩
    refine hn (by
      simp only [Bool.or_eq_true]
      right
      simp only [overlap, List.any_eq_true, decide_eq_true_eq]
      refine ⟨u, hu, l, hl, ?_⟩
      simp only [Clip.on, Bool.and_eq_true, decide_eq_true_eq] at h1 h2
      omega)
  refine ⟨by simpa using weave_plays q hq (splitHalves upper lower) lower t hl upper 0 0 hu off, ?_⟩
  by_cases h : ∃ u ∈ upper, u.on t = true
  · obtain ⟨u, hu, h1⟩ := h
    refine Or.inr (play_silent q lower t fun l hl => ?_)
    rw [← Bool.not_eq_true]; exact fun h2 => off u hu l hl ⟨h1, h2⟩
  · exact Or.inl (play_silent q upper t fun u hu => by
      rw [← Bool.not_eq_true]; exact fun h1 => h ⟨u, hu, h1⟩)

/-! ### A split undone -/

theorem parts_measured (q : Nat) (hq : 0 < q) (lane : List (Clip α)) (hm : Measured q lane)
    (at' : Int) (hw : Whole lane at') :
    Measured q (lane.filterMap (firstPart q at')) ∧
      Measured q (lane.filterMap (secondPart q at')) := by
  constructor
  · intro d hd
    obtain ⟨c, hc, h⟩ := List.mem_filterMap.mp hd
    unfold firstPart at h
    split at h
    · rename_i hcut
      cases h
      exact (cut_files q hq at' c (hm c hc) (hw c hc hcut).1 (hw c hc hcut).2).2.2.1.symm
    · split at h
      · cases h; exact hm _ hc
      · cases h
  · intro d hd
    obtain ⟨c, hc, h⟩ := List.mem_filterMap.mp hd
    unfold secondPart at h
    split at h
    · rename_i hcut
      cases h
      exact (cut_files q hq at' c (hm c hc) (hw c hc hcut).1 (hw c hc hcut).2).2.2.2.symm
    · split at h
      · cases h
      · cases h; exact hm _ hc

/-- **A merge undoes a split**: the two takes of a split can be merged again,
and what they give plays what the lane did, frame for frame. -/
theorem merge_undoes_the_split (q : Nat) (hq : 0 < q) (lane : List (Clip α))
    (hm : Measured q lane) (playhead : Int) (first second : List (Clip α))
    (h : splitLane q lane playhead = some (first, second)) :
    ∃ merged, mergeLanes q first second = some merged ∧
      ∀ t, play q merged t = play q lane t := by
  obtain ⟨at', _, hs, rfl, rfl⟩ := splitLane_eq q hq lane hm playhead first second h
  obtain ⟨m1, m2⟩ := parts_measured q hq lane hm at' (sounded_whole hs)
  have both : mergeLanes q (lane.filterMap (firstPart q at')) (lane.filterMap (secondPart q at')) =
      some (weave q (splitHalves (lane.filterMap (firstPart q at'))
        (lane.filterMap (secondPart q at'))) (lane.filterMap (secondPart q at')) 0 0
        (lane.filterMap (firstPart q at'))) := by
    unfold mergeLanes
    rw [if_neg]
    simp only [Bool.or_eq_true, not_or, Bool.not_eq_true]
    have hsides : sides lane at' = true := by
      simp only [asItSounded, Bool.and_eq_true] at hs; exact hs.1.1.1
    simp only [sides, Bool.and_eq_true, List.any_eq_true, decide_eq_true_eq] at hsides
    obtain ⟨⟨c, hc, h1⟩, ⟨d, hd, h2⟩⟩ := hsides
    refine ⟨⟨?_, ?_⟩, ?_⟩
    · rw [List.isEmpty_eq_false_iff_exists_mem]
      by_cases hcut : isCut c at' = true
      · exact ⟨_, List.mem_filterMap.mpr ⟨c, hc, by rw [firstPart, if_pos hcut]⟩⟩
      · exact ⟨_, List.mem_filterMap.mpr ⟨c, hc, by rw [firstPart, if_neg hcut, if_pos h1]⟩⟩
    · rw [List.isEmpty_eq_false_iff_exists_mem]
      by_cases hcut : isCut d at' = true
      · exact ⟨_, List.mem_filterMap.mpr ⟨d, hd, by rw [secondPart, if_pos hcut]⟩⟩
      · have := not_cut hcut
        exact ⟨_, List.mem_filterMap.mpr
          ⟨d, hd, by rw [secondPart, if_neg hcut, if_neg (by omega)]⟩⟩
    · rw [← Bool.not_eq_true]
      simp only [overlap, List.any_eq_true, decide_eq_true_eq]
      rintro ⟨x, hx, y, hy, hxy⟩
      obtain ⟨_, _, hx⟩ := List.mem_filterMap.mp hx
      obtain ⟨_, _, hy⟩ := List.mem_filterMap.mp hy
      have := firstPart_bounds hx
      have := secondPart_bounds hy
      omega
  refine ⟨_, both, fun t => ?_⟩
  rw [(merge_plays_both q hq _ _ _ m1 m2 both t).1, play_first, play_second]
  by_cases ht : t < at'
  · rw [if_pos ht, if_neg (by omega), Option.or_none]
  · rw [if_neg ht, if_pos (by omega), Option.none_or]

/-- **Joined, a clip's halves are the clip**: its frames, its place, its
length. -/
theorem joined_halves (q : Nat) (hq : 0 < q) (at' : Int) (c : Clip α)
    (hm : c.dur = measure q c.frames.length) (h1 : at' - c.start > 1) (h2 : c.stop - at' > 1) :
    ∃ a b, firstPart q at' c = some a ∧ secondPart q at' c = some b ∧
      join q a b true = some c := by
  have hcut : isCut c at' = true := by
    simp only [isCut, Bool.and_eq_true, decide_eq_true_eq]; omega
  obtain ⟨hl, _⟩ := cut_files q hq at' c hm h1 h2
  refine ⟨_, _, by rw [firstPart, if_pos hcut], by rw [secondPart, if_pos hcut], ?_⟩
  obtain ⟨n, hn⟩ := Int.eq_ofNat_of_zero_le (by omega : 0 ≤ at' - c.start)
  simp only [join, if_true, List.take_append_drop, ← hm]
  rw [if_pos]
  simp only [splices, decide_eq_true_eq]
  rw [hn] at hl ⊢
  simp only [Int.toNat_natCast] at hl ⊢
  rw [List.length_take, Nat.min_eq_left (by omega)]
  simp

/-! ## Notes and markers -/

theorem clampEnd_same (at' : Int) (m : Mark) :
    (clampEnd at' m).id = m.id ∧ (clampEnd at' m).pos = m.pos := by
  unfold clampEnd
  split
  · split <;> exact ⟨rfl, rfl⟩
  · exact ⟨rfl, rfl⟩

/-- **A mark stays with the sound it lies on**: it is at its time on the take
that plays there what the lane did. -/
theorem marks_stay_with_their_sound (q : Nat) (hq : 0 < q) (lane : List (Clip α))
    (hm : Measured q lane) (playhead : Int) (first second : List (Clip α))
    (h : splitLane q lane playhead = some (first, second)) (marks : List Mark) :
    ∃ at', splitAt lane playhead = some at' ∧ ∀ m ∈ marks,
      (∃ m' ∈ (splitMarks at' marks).1, m'.id = m.id ∧ m'.pos = m.pos ∧
        play q first m.pos = play q lane m.pos) ∨
      (m ∈ (splitMarks at' marks).2 ∧ play q second m.pos = play q lane m.pos) := by
  obtain ⟨at', hat, _, rfl, rfl⟩ := splitLane_eq q hq lane hm playhead first second h
  refine ⟨at', hat, fun m hmem => ?_⟩
  by_cases hp : m.pos < at'
  · refine Or.inl ⟨clampEnd at' m, List.mem_map_of_mem (List.mem_filter.mpr ⟨hmem, by simp [hp]⟩),
      (clampEnd_same at' m).1, (clampEnd_same at' m).2, ?_⟩
    rw [play_first, if_pos hp]
  · refine Or.inr ⟨List.mem_filter.mpr ⟨hmem, by simp only [decide_eq_true_eq]; omega⟩, ?_⟩
    rw [play_second, if_pos (by omega)]

/-- **None is lost or doubled**, by the split or the merge. -/
theorem split_keeps_the_marks (at' : Int) (marks : List Mark) :
    (((splitMarks at' marks).1 ++ (splitMarks at' marks).2).map fun m => (m.id, m.pos)).Perm
      (marks.map fun m => (m.id, m.pos)) := by
  have e : (splitMarks at' marks).1.map (fun m => (m.id, m.pos)) =
      (marks.filter fun m => decide (m.pos < at')).map fun m => (m.id, m.pos) := by
    simp only [splitMarks, List.map_map]
    refine List.map_congr_left fun m _ => ?_
    simp only [Function.comp, clampEnd_same]
  have e2 : (splitMarks at' marks).2 = marks.filter fun m => !decide (m.pos < at') := by
    simp only [splitMarks]
    congr 1; funext m
    rw [Bool.eq_iff_iff]; simp only [Bool.not_eq_true', decide_eq_true_eq, decide_eq_false_iff_not]
    omega
  rw [List.map_append, e, e2, ← List.map_append]
  exact (List.filter_append_perm _ marks).map _

theorem merge_keeps_the_marks (upper lower : List Mark) :
    (mergeMarks upper lower).Perm (upper ++ lower) := by
  have ins : ∀ (m : Mark) (l : List Mark), (insertMark m l).Perm (m :: l) := by
    intro m l
    induction l with
    | nil => exact .refl _
    | cons x xs ih =>
      unfold insertMark
      split
      · exact .refl _
      · exact (ih.cons x).trans (.swap m x xs)
  unfold mergeMarks
  induction upper ++ lower with
  | nil => exact .refl _
  | cons m l ih => exact (ins m _).trans (ih.cons m)

/-- And no range of the first take runs past the cut. -/
theorem no_mark_past_the_cut (at' : Int) (marks : List Mark) :
    ∀ m ∈ (splitMarks at' marks).1, m.pos < at' ∧ ∀ stop, m.stop = some stop → stop ≤ at' := by
  intro m hm
  obtain ⟨m', hm', rfl⟩ := List.mem_map.mp hm
  have hp := (List.mem_filter.mp hm').2
  simp only [decide_eq_true_eq] at hp
  refine ⟨by rw [(clampEnd_same at' m').2]; exact hp, fun stop h => ?_⟩
  unfold clampEnd at h
  split at h
  · rename_i s hs
    split at h
    · simp only at h
      split at h
      · cases h
      · cases h; omega
    · rw [hs] at h; cases h; omega
  · rename_i hs; rw [hs] at h; cases h

/-! ## A head cut off -/

/-- **Trimming a head takes off just what it says**: a take that would begin
`ms` before the song's start, its head cut off by as much and put at the
start, plays the same from there on. -/
theorem trim_takes_just_the_head (q : Nat) (hq : 0 < q) (id : Nat) (frames : List α) (ms : Nat)
    (h0 : 0 < ms) (t : Int) :
    play q [⟨id, 0, measure q (trimHead q frames ms).length, trimHead q frames ms⟩] t =
      if 0 ≤ t then play q [⟨id, -ms, measure q frames.length, frames⟩] t else none := by
  have he : trimHead q frames ms = frames.drop (q * ms) := by
    unfold trimHead
    rw [if_neg (by omega), show ((q : Int) * (ms : Int)) = ((q * ms : Nat) : Int) by simp]
    by_cases h : q * ms ≤ frames.length
    · congr 1; omega
    · rw [List.drop_eq_nil_of_le (by omega), List.drop_eq_nil_of_le (by omega)]
  rw [he]
  have hd : measure q (frames.drop (q * ms)).length = max 0 (measure q frames.length - ms) := by
    rw [List.length_drop]
    by_cases h : q * ms ≤ frames.length
    · have := measure_whole q ms (frames.length - q * ms) hq
      rw [show q * ms + (frames.length - q * ms) = frames.length by omega] at this
      have : 0 ≤ measure q (frames.length - q * ms) := Int.natCast_nonneg _
      omega
    · have : ¬ (ms : Int) < measure q frames.length := fun hlt => by
        have := measure_long q frames.length ms hq (by omega) hlt
        rw [show ((q : Int) * (ms : Int)) = ((q * ms : Nat) : Int) by simp] at this; omega
      rw [show frames.length - q * ms = 0 by omega]
      have z : measure q 0 = 0 := by unfold measure; rw [Nat.div_eq_of_lt (by omega)]; rfl
      omega
  simp only [play_cons, show ∀ t, play q ([] : List (Clip α)) t = none from fun _ => rfl,
    Option.none_or, Clip.here, Clip.on, Clip.stop, Clip.sound, hd]
  by_cases ht : 0 ≤ t
  · rw [if_pos ht]
    have e : (decide ((0 : Int) ≤ t) && decide (t < 0 + max 0 (measure q frames.length - ms))) =
        (decide (-(ms : Int) ≤ t) && decide (t < -ms + measure q frames.length)) := by
      rw [Bool.eq_iff_iff]; simp only [Bool.and_eq_true, decide_eq_true_eq]; omega
    rw [e, List.drop_drop, ← Nat.mul_add,
      show ms + (t - 0).toNat = (t - -(ms : Int)).toNat by omega]
  · rw [if_neg ht]; simp [ht]

/-! ## Files of another rate

A file at 44.1 kHz, of a library from before imports were converted, has no
whole number of frames a millisecond. -/

/-- `frames_at` and `exact_duration_ms` at any rate. (Just between two whole
numbers the app's floating point takes either.) -/
def framesAt (rate ms : Nat) : Nat := (2 * (rate * ms) + 1000) / 2000
def measureAt (rate frames : Nat) : Nat := (2000 * frames + rate) / (2 * rate)

/-- **What is left of a clip cut there measures to a millisecond what it
did.** -/
theorem end_within_a_millisecond (rate frames ms : Nat) (hr : 1000 ≤ rate)
    (h : framesAt rate ms ≤ frames) :
    ms + measureAt rate (frames - framesAt rate ms) ≤ measureAt rate frames + 1 ∧
      measureAt rate frames ≤ ms + measureAt rate (frames - framesAt rate ms) + 1 := by
  unfold measureAt
  generalize hx : framesAt rate ms = x at h ⊢
  unfold framesAt at hx
  generalize ha : (2000 * (frames - x) + rate) / (2 * rate) = a
  generalize hb : (2000 * frames + rate) / (2 * rate) = b
  have ha1 := Nat.div_add_mod (2000 * (frames - x) + rate) (2 * rate)
  have ha2 := Nat.mod_lt (2000 * (frames - x) + rate) (by omega : 2 * rate > 0)
  have hb1 := Nat.div_add_mod (2000 * frames + rate) (2 * rate)
  have hb2 := Nat.mod_lt (2000 * frames + rate) (by omega : 2 * rate > 0)
  rw [ha, Nat.mul_assoc] at ha1
  rw [hb, Nat.mul_assoc] at hb1
  have key1 : rate * (ms + a) < rate * (b + 2) := by
    rw [Nat.mul_add, Nat.mul_add]; omega
  have key2 : rate * b < rate * (ms + a + 2) := by
    rw [Nat.mul_add, Nat.mul_add]; omega
  have := Nat.lt_of_mul_lt_mul_left key1
  have := Nat.lt_of_mul_lt_mul_left key2
  omega

/-- It can be one more: at 44.1 kHz a clip of 13693 frames (310 ms) cut at
151 ms would end at 311. A clip that began where it ended, or its second half,
would hide a millisecond of the other, and be faded there; and on two takes
the two would be refused a merge, as if they overlapped. -/
theorem an_end_a_millisecond_late :
    measureAt 44100 13693 = 310 ∧ framesAt 44100 151 = 6659 ∧
      151 + measureAt 44100 (13693 - 6659) = 311 := by decide

/-- At 48 kHz it is not. -/
example : measureAt 48000 14880 = 310 ∧ framesAt 48000 151 = 7248 ∧
    151 + measureAt 48000 (14880 - 7248) = 310 := by decide

/-- How long `split_placed` says the second half is, of which `left` ms of the
clip are left and whose file measures `measured`. (In the files above, of whole
frames a millisecond, the two are the same.) -/
def restLasts (left measured : Int) : Int :=
  if (measured - left).natAbs = 1 then left else measured

/-- **So a split ends just where its clip did**, at any rate. -/
theorem ends_where_the_clip_did (rate frames ms : Nat) (hr : 1000 ≤ rate)
    (h : framesAt rate ms ≤ frames) :
    ms + restLasts (measureAt rate frames - ms) (measureAt rate (frames - framesAt rate ms)) =
      measureAt rate frames := by
  have := end_within_a_millisecond rate frames ms hr h
  unfold restLasts
  split <;> omega

/-! ## Examples -/

/-- A take of 400 ms, sung over from 200 to 250, at a frame a millisecond. -/
def exampleLane : List (Clip Nat) :=
  [⟨0, 0, 400, List.range 400⟩, ⟨1, 200, 50, List.range 50⟩]

/-- With the playhead where the clip on top begins, the lane is cut 7 ms
before it, clear of the fade there. -/
example : (∀ c ∈ exampleLane, c.dur = measure 1 c.frames.length) ∧
    splitAt exampleLane 200 = some 193 := by decide +kernel

example : splitLane 1 exampleLane 200 =
    some ([⟨0, 0, 193, List.range 193⟩],
      [⟨0, 193, 207, (List.range 400).drop 193⟩, ⟨1, 200, 50, List.range 50⟩]) := by decide +kernel

/-- What is heard, before the cut and after it, under the clip on top. -/
example : play 1 exampleLane 192 = some [192] ∧ play 1 exampleLane 193 = some [193] ∧
    play 1 exampleLane 210 = some [10] ∧ play 1 exampleLane 400 = none := by decide +kernel

/-- Merged again, the lane is as it was. -/
example : ((splitLane 1 exampleLane 200).bind fun (a, b) => mergeLanes 1 a b) =
    some exampleLane := by decide +kernel

/-- Its fades: the take's out at 200 and in at 250. -/
example : (lanePieces (times exampleLane)).map (fun p => (p.start, p.dur, p.fadeIn, p.fadeOut)) =
    [(0, 200, false, true), (250, 150, true, false), (200, 50, false, false)] := by decide

/-- A note sung over the cut stays with the take it begins on, to the cut;
one that begins at the cut goes to the other. -/
example : splitMarks 193 [⟨0, 20, some 380⟩, ⟨1, 192, some 300⟩, ⟨2, 193, some 300⟩] =
    ([⟨0, 20, some 193⟩, ⟨1, 192, none⟩], [⟨2, 193, some 300⟩]) := by decide

/-- A head of 3 ms off a take of 5, at two frames a millisecond. -/
example : trimHead 2 (List.range 10) 3 = [6, 7, 8, 9] := by decide

/-- A file of one frame is not cut. -/
example : splitFrames 48 [()] 1 = none ∧ splitFrames 1 [1, 2, 3] 9 = some ([1, 2], [3]) := by decide

end Vocara.Split
