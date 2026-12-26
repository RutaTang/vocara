/-!
# A lane plays the clip on top

Mirrors `vocara_model::models::audio_track`: `lane_visible_spans` (what of
each clip of a lane no clip stacked above it covers), `lane_pieces` (the
stretches playback stages and an export writes), and how
`merge_voice_metrics` / `merge_spectrograms` lay the clips' analyses down in
the same order. A lane holds its clips bottom first; a phrase sung again over
a take lies on top of it.

Times are whole milliseconds. Proved:

* `plays_topmost`: at every millisecond the lane plays clip `k` exactly if
  `k` is the topmost of the clips that cover it, and plays the millisecond of
  its file that lies there, which is one the clip has;
* `heard_once`: exactly one stretch holds a millisecond that some clip
  covers, and none one that none does;
* `stretches_apart`: no two stretches overlap, of one clip or of two;
* `inside_the_clip`: a piece lies inside its clip and its file: nothing is
  played past a clip's end or before its start;
* `fade_in_at_cuts`, `fade_out_at_cuts`: a piece fades exactly at an end
  where its clip goes on under one stacked above, never at an end of the
  clip's own;
* `unknown_length_whole`: a clip whose length is not known is played whole,
  once, with no fade, and hides nothing;
* `merged_shows_topmost`: every frame of a lane's merged analysis is of the
  topmost clip that has a frame there, and a gap where none has;
* `shown_is_heard`: that clip is the one heard at the moment the frame
  describes, wherever this is no nearer to an end of any clip than a window's
  half, a hop and a millisecond (33 ms at 48 kHz), and the frame is of the
  part of its file that is heard there, to half a hop (`shown_part`).

Taken for granted of the merged analysis: that every clip has one of its own.
For one that has none, its file missing, say, `vocara_app`'s `analysis_cache`
lays silence over what it hides (a test there).

Not modelled: the sound itself (the fade's curve, the engine), and where the
frames of a clip of another sample rate than the lane's first one lie
(`PartFrames` by time); the merge lays them down in the same order.
-/

namespace Vocara.Lanes

/-! ## The model -/

/-- A clip's `(start_ms, end_ms)`. -/
abbrev Span := Int × Int

/-- `VisibleSpan`: a stretch of the timeline where one clip is heard. -/
structure Stretch where
  clip : Nat
  start : Int
  stop : Int
  deriving Repr, DecidableEq

/-- Spans in the order `sort_unstable` gives pairs: by start, then by end. -/
def before (a b : Span) : Bool := a.1 < b.1 || (a.1 == b.1 && a.2 ≤ b.2)

def insertSpan (x : Span) : List Span → List Span
  | [] => [x]
  | y :: ys => if before x y then x :: y :: ys else y :: insertSpan x ys

def sortSpans : List Span → List Span
  | [] => []
  | x :: xs => insertSpan x (sortSpans xs)

/-- The walk over the spans above a clip: what is left of it from `at` on. -/
def carve (clip : Nat) (stop : Int) : Int → List Span → List Stretch
  | at', [] => if at' < stop then [⟨clip, at', stop⟩] else []
  | at', (s, e) :: rest =>
    let out := if s > at' then [⟨clip, at', min s stop⟩] else []
    let next := max at' e
    out ++ if next ≥ stop then [] else carve clip stop next rest

/-- `lane_visible_spans` from clip `i` up: each clip less those above it. -/
def visibleFrom : Nat → List Span → List Stretch
  | _, [] => []
  | i, (start, stop) :: above =>
    (if stop ≤ start then []
     else carve i stop start
      (sortSpans (above.filter fun (s, e) => e > s && e > start && s < stop))) ++
    visibleFrom (i + 1) above

/-- `lane_visible_spans`. -/
def visible (spans : List Span) : List Stretch := visibleFrom 0 spans

/-- `LanePiece`: a stretch of a clip as the lane plays it. -/
structure Piece where
  clip : Nat
  start : Int
  dur : Int
  /-- Where in the clip's file it begins. -/
  src : Int
  fadeIn : Bool
  fadeOut : Bool
  deriving Repr, DecidableEq

/-- What a clip of `(start_ms, duration_ms)` covers. -/
def spanOf (c : Int × Int) : Span := (c.1, c.1 + max c.2 0)

def pieceOf (spans : List Span) (v : Stretch) : Piece :=
  let (start, stop) := spans.getD v.clip (0, 0)
  { clip := v.clip, start := v.start, dur := v.stop - v.start, src := v.start - start,
    fadeIn := v.start > start, fadeOut := v.stop < stop }

/-- The clips of unknown length, whole, from clip `i` up. -/
def unknownFrom : Nat → List (Int × Int) → List Piece
  | _, [] => []
  | i, (start, dur) :: rest =>
    (if dur ≤ 0 then [⟨i, start, dur, 0, false, false⟩] else []) ++ unknownFrom (i + 1) rest

/-- `lane_pieces`: the stretches heard, then the clips of unknown length. -/
def lanePieces (clips : List (Int × Int)) : List Piece :=
  let spans := clips.map spanOf
  (visible spans).map (pieceOf spans) ++ unknownFrom 0 clips

/-! ## What it is to be heard -/

/-- The span holds the millisecond `t`. -/
def Covers (c : Span) (t : Int) : Prop := c.1 ≤ t ∧ t < c.2

instance (c : Span) (t : Int) : Decidable (Covers c t) := inferInstanceAs (Decidable (_ ∧ _))

/-- Clip `k` covers `t`, and no clip stacked above it does. -/
def Topmost (spans : List Span) (t : Int) (k : Nat) : Prop :=
  (∃ c, spans[k]? = some c ∧ Covers c t) ∧ ∀ j d, k < j → spans[j]? = some d → ¬ Covers d t

/-- The stretch holds the millisecond `t`. -/
def Stretch.holds (v : Stretch) (t : Int) : Prop := v.start ≤ t ∧ t < v.stop

instance (v : Stretch) (t : Int) : Decidable (v.holds t) := inferInstanceAs (Decidable (_ ∧ _))

/-! ## The sort -/

theorem mem_insertSpan (x y : Span) (l : List Span) :
    y ∈ insertSpan x l ↔ y = x ∨ y ∈ l := by
  induction l with
  | nil => simp [insertSpan]
  | cons z zs ih =>
    simp only [insertSpan]
    split
    · simp
    · simp only [List.mem_cons, ih]
      constructor <;> rintro (h | h | h) <;> simp [h]

theorem mem_sortSpans (y : Span) (l : List Span) : y ∈ sortSpans l ↔ y ∈ l := by
  induction l with
  | nil => simp [sortSpans]
  | cons x xs ih => simp [sortSpans, mem_insertSpan, ih]

/-- In order of their starts. -/
abbrev Ordered (l : List Span) : Prop := l.Pairwise fun a b => a.1 ≤ b.1

theorem before_start {a b : Span} (h : before a b = true) : a.1 ≤ b.1 := by
  simp [before] at h; omega

theorem not_before_start {a b : Span} (h : before a b = false) : b.1 ≤ a.1 := by
  simp [before] at h; omega

theorem ordered_insertSpan (x : Span) (l : List Span) (h : Ordered l) :
    Ordered (insertSpan x l) := by
  induction l with
  | nil => simp [insertSpan, Ordered]
  | cons y ys ih =>
    simp only [Ordered, List.pairwise_cons] at h
    obtain ⟨hy, hys⟩ := h
    simp only [insertSpan]
    split
    · rename_i hb
      have := before_start hb
      simp only [Ordered, List.pairwise_cons, List.mem_cons]
      refine ⟨?_, hy, hys⟩
      rintro b (rfl | hb')
      · exact this
      · exact Int.le_trans this (hy b hb')
    · rename_i hb
      have hb := not_before_start (Bool.eq_false_iff.mpr hb)
      simp only [Ordered, List.pairwise_cons]
      refine ⟨?_, ih hys⟩
      intro b hb'
      rcases (mem_insertSpan x b ys).mp hb' with rfl | h
      · exact hb
      · exact hy b h

theorem ordered_sortSpans (l : List Span) : Ordered (sortSpans l) := by
  induction l with
  | nil => simp [sortSpans, Ordered]
  | cons x xs ih => exact ordered_insertSpan x _ ih

/-! ## The walk -/

/-- What is left of a clip is what none of the spans above covers. -/
theorem carve_holds (k : Nat) (stop : Int) (l : List Span) (at' : Int) (hs : at' < stop)
    (ho : Ordered l) (t : Int) :
    (∃ v ∈ carve k stop at' l, v.holds t) ↔
      at' ≤ t ∧ t < stop ∧ ∀ s ∈ l, ¬ Covers s t := by
  induction l generalizing at' with
  | nil => simp [carve, hs, Stretch.holds]
  | cons x rest ih =>
    obtain ⟨s, e⟩ := x
    simp only [Ordered, List.pairwise_cons] at ho
    obtain ⟨hx, hrest⟩ := ho
    -- Later spans start no earlier.
    have late : t < s → ∀ d ∈ rest, ¬ Covers d t := by
      intro ht d hd hc
      have := hx d hd
      simp only [Covers] at hc this
      omega
    have here : (∃ v ∈ (if s > at' then [(⟨k, at', min s stop⟩ : Stretch)] else []), v.holds t) ↔
        (s > at' ∧ at' ≤ t ∧ t < s ∧ t < stop) := by
      split
      · simp only [List.mem_singleton, exists_eq_left, Stretch.holds]; omega
      · rename_i h; simp [h]
    simp only [carve, List.mem_append, or_and_right, exists_or, here]
    by_cases hn : max at' e ≥ stop
    · simp only [hn, if_true, List.not_mem_nil, false_and, exists_false, or_false,
        List.mem_cons, forall_eq_or_imp]
      constructor
      · rintro ⟨h1, h2, h3, h4⟩
        refine ⟨h2, h4, ?_, late h3⟩
        simp only [Covers]; omega
      · rintro ⟨h1, h2, h3, h4⟩
        simp only [Covers] at h3
        omega
    · simp only [hn, if_false]
      rw [ih (max at' e) (by omega) hrest]
      simp only [List.mem_cons, forall_eq_or_imp]
      constructor
      · rintro (⟨h1, h2, h3, h4⟩ | ⟨h1, h2, h3⟩)
        · exact ⟨h2, h4, by simp only [Covers]; omega, late h3⟩
        · exact ⟨by omega, h2, by simp only [Covers]; omega, h3⟩
      · rintro ⟨h1, h2, h3, h4⟩
        simp only [Covers] at h3
        by_cases hts : t < s
        · left; omega
        · right; exact ⟨by omega, h2, h4⟩

/-- Each stretch the walk leaves is one of the clip, not empty, inside it. -/
theorem carve_inside (k : Nat) (stop : Int) (l : List Span) (at' : Int) (hs : at' < stop) :
    ∀ v ∈ carve k stop at' l, v.clip = k ∧ at' ≤ v.start ∧ v.start < v.stop ∧ v.stop ≤ stop := by
  induction l generalizing at' with
  | nil => simp [carve, hs]
  | cons x rest ih =>
    obtain ⟨s, e⟩ := x
    intro v hv
    simp only [carve, List.mem_append] at hv
    rcases hv with hv | hv
    · split at hv
      · simp only [List.mem_singleton] at hv
        subst hv; simp only [true_and]; omega
      · simp at hv
    · split at hv
      · simp at hv
      · have := ih (max at' e) (by omega) v hv
        omega

/-- The stretches of one clip follow each other, with a gap between. -/
theorem carve_apart (k : Nat) (stop : Int) (l : List Span) (at' : Int) (hs : at' < stop)
    (hne : ∀ s ∈ l, s.1 < s.2) :
    (carve k stop at' l).Pairwise fun a b => a.stop < b.start := by
  induction l generalizing at' with
  | nil => simp [carve, hs]
  | cons x rest ih =>
    obtain ⟨s, e⟩ := x
    simp only [carve]
    have hse := hne (s, e) (by simp)
    simp only at hse
    by_cases hn : max at' e ≥ stop
    · simp only [hn, if_true, List.append_nil]; split <;> simp
    · simp only [hn, if_false]
      have hrest := ih (max at' e) (by omega) (fun d hd => hne d (by simp [hd]))
      split
      · simp only [List.singleton_append, List.pairwise_cons]
        refine ⟨?_, hrest⟩
        intro b hb
        have := carve_inside k stop rest (max at' e) (by omega) b hb
        omega
      · simpa using hrest

/-! ## The stretches of a lane -/

/-- The spans that matter to a clip are the ones above it that lie over it. -/
theorem visibleFrom_holds (i : Nat) (spans : List Span) (t : Int) (k : Nat) :
    (∃ v ∈ visibleFrom i spans, v.clip = i + k ∧ v.holds t) ↔ Topmost spans t k := by
  induction spans generalizing i k with
  | nil => simp [visibleFrom, Topmost]
  | cons x above ih =>
    obtain ⟨start, stop⟩ := x
    -- Clips above carry later indices.
    have higher : ∀ (j : Nat) (l : List Span) (v : Stretch), v ∈ visibleFrom j l → j ≤ v.clip := by
      intro j l
      induction l generalizing j with
      | nil => simp [visibleFrom]
      | cons y ys ihl =>
        obtain ⟨a, b⟩ := y
        intro v hv
        simp only [visibleFrom, List.mem_append] at hv
        rcases hv with hv | hv
        · split at hv
          · simp at hv
          · have := carve_inside j b _ a (by omega) v hv
            omega
        · have := ihl (j + 1) v hv; omega
    simp only [visibleFrom, List.mem_append, or_and_right, exists_or]
    cases k with
    | zero =>
      have none_above : ¬ ∃ v ∈ visibleFrom (i + 1) above, v.clip = i + 0 ∧ v.holds t := by
        rintro ⟨v, hv, hc, _⟩
        have := higher _ _ v hv
        omega
      simp only [none_above, or_false]
      have top : Topmost ((start, stop) :: above) t 0 ↔
          Covers (start, stop) t ∧ ∀ d ∈ above, ¬ Covers d t := by
        simp only [Topmost, List.getElem?_cons_zero, Option.some.injEq, exists_eq_left']
        constructor
        · rintro ⟨h, hj⟩
          refine ⟨h, ?_⟩
          intro d hd
          obtain ⟨j, hj'⟩ := List.mem_iff_getElem?.mp hd
          exact hj (j + 1) d (by omega) (by simpa using hj')
        · rintro ⟨h, hj⟩
          refine ⟨h, ?_⟩
          intro j d hj' hd
          cases j with
          | zero => omega
          | succ j => exact hj d (List.mem_iff_getElem?.mpr ⟨j, by simpa using hd⟩)
      rw [top]
      split
      · rename_i h
        simp only [List.not_mem_nil, false_and, exists_false, Covers, false_iff]
        omega
      · rename_i h
        have hc := carve_holds i stop
          (sortSpans (above.filter fun (s, e) => e > s && e > start && s < stop)) start (by omega)
          (ordered_sortSpans _) t
        have clip : (∃ v ∈ carve i stop start
            (sortSpans (above.filter fun (s, e) => e > s && e > start && s < stop)),
              v.clip = i + 0 ∧ v.holds t) ↔ (∃ v ∈ carve i stop start
            (sortSpans (above.filter fun (s, e) => e > s && e > start && s < stop)), v.holds t) := by
          constructor
          · rintro ⟨v, hv, _, h⟩; exact ⟨v, hv, h⟩
          · rintro ⟨v, hv, h'⟩
            exact ⟨v, hv, (carve_inside i stop _ start (by omega) v hv).1, h'⟩
        rw [clip, hc]
        simp only [mem_sortSpans, List.mem_filter, Bool.and_eq_true, decide_eq_true_eq, Covers,
          and_assoc]
        constructor
        · rintro ⟨h1, h2, h3⟩
          refine ⟨h1, h2, ?_⟩
          rintro ⟨s, e⟩ hd hc
          exact h3 (s, e) ⟨hd, by simp only at hc ⊢; omega⟩ hc
        · rintro ⟨h1, h2, h3⟩
          exact ⟨h1, h2, fun d hd => h3 d hd.1⟩
    | succ k =>
      have not_here : ¬ ∃ v ∈ (if stop ≤ start then [] else carve i stop start
          (sortSpans (above.filter fun (s, e) => e > s && e > start && s < stop))),
            v.clip = i + (k + 1) ∧ v.holds t := by
        rintro ⟨v, hv, hc, _⟩
        split at hv
        · simp at hv
        · have := carve_inside i stop _ start (by omega) v hv
          omega
      simp only [not_here, false_or]
      have step := ih (i + 1) k
      rw [show i + (k + 1) = i + 1 + k by omega, step]
      simp only [Topmost, List.getElem?_cons_succ]
      constructor
      · rintro ⟨h, hj⟩
        refine ⟨h, ?_⟩
        intro j d hkj hd
        cases j with
        | zero => omega
        | succ j => exact hj j d (by omega) (by simpa using hd)
      · rintro ⟨h, hj⟩
        exact ⟨h, fun j d hkj hd => hj (j + 1) d (by omega) (by simpa using hd)⟩

/-- A stretch of clip `k` holds `t` exactly if `k` is the topmost there. -/
theorem visible_topmost (spans : List Span) (t : Int) (k : Nat) :
    (∃ v ∈ visible spans, v.clip = k ∧ v.holds t) ↔ Topmost spans t k := by
  have := visibleFrom_holds 0 spans t k
  simpa [visible] using this

/-- Every stretch is of a clip of the lane, inside it, and not empty. -/
theorem visibleFrom_inside (i : Nat) (spans : List Span) :
    ∀ v ∈ visibleFrom i spans, ∃ k c, v.clip = i + k ∧ spans[k]? = some c ∧
      c.1 ≤ v.start ∧ v.start < v.stop ∧ v.stop ≤ c.2 := by
  induction spans generalizing i with
  | nil => simp [visibleFrom]
  | cons x above ih =>
    obtain ⟨start, stop⟩ := x
    intro v hv
    simp only [visibleFrom, List.mem_append] at hv
    rcases hv with hv | hv
    · split at hv
      · simp at hv
      · have := carve_inside i stop _ start (by omega) v hv
        exact ⟨0, (start, stop), by omega, by simp, this.2⟩
    · obtain ⟨k, c, h1, h2, h3⟩ := ih (i + 1) v hv
      exact ⟨k + 1, c, by omega, by simpa using h2, h3⟩

theorem visible_inside (spans : List Span) (v : Stretch) (hv : v ∈ visible spans) :
    ∃ c, spans[v.clip]? = some c ∧ c.1 ≤ v.start ∧ v.start < v.stop ∧ v.stop ≤ c.2 := by
  obtain ⟨k, c, h1, h2, h3⟩ := visibleFrom_inside 0 spans v hv
  rw [Nat.zero_add] at h1
  subst h1
  exact ⟨c, h2, h3⟩

/-- Where some clip covers a millisecond, one of them is the topmost. -/
theorem exists_topmost (spans : List Span) (t : Int) (h : ∃ c ∈ spans, Covers c t) :
    ∃ k, Topmost spans t k := by
  induction spans with
  | nil => simp at h
  | cons x above ih =>
    by_cases ha : ∃ c ∈ above, Covers c t
    · obtain ⟨k, ⟨c, hc, hct⟩, hk⟩ := ih ha
      refine ⟨k + 1, ⟨c, by simpa using hc, hct⟩, ?_⟩
      intro j d hj hd
      cases j with
      | zero => omega
      | succ j => exact hk j d (by omega) (by simpa using hd)
    · have hx : Covers x t := by
        obtain ⟨c, hc, hct⟩ := h
        rcases List.mem_cons.mp hc with rfl | hc
        · exact hct
        · exact absurd ⟨c, hc, hct⟩ ha
      refine ⟨0, ⟨x, by simp, hx⟩, ?_⟩
      intro j d hj hd hdt
      cases j with
      | zero => omega
      | succ j => exact ha ⟨d, List.mem_of_getElem? (by simpa using hd), hdt⟩

theorem topmost_unique (spans : List Span) (t : Int) (j k : Nat) (hj : Topmost spans t j)
    (hk : Topmost spans t k) : j = k := by
  obtain ⟨⟨c, hc, cc⟩, above_j⟩ := hj
  obtain ⟨⟨d, hd, cd⟩, above_k⟩ := hk
  rcases Nat.lt_trichotomy j k with h | h | h
  · exact absurd cd (above_j k d h hd)
  · exact h
  · exact absurd cc (above_k j c h hc)

/-- Two stretches lie one after the other. -/
def Apart (a b : Stretch) : Prop := a.stop ≤ b.start ∨ b.stop ≤ a.start

/-- **No two stretches of a lane overlap**, of one clip or of two. -/
theorem stretches_apart (spans : List Span) : (visible spans).Pairwise Apart := by
  -- From clip `i` up, given that the lane from `i` up is what is played.
  suffices h : ∀ (l : List Span) (i : Nat), (visibleFrom i l).Pairwise Apart from h spans 0
  intro l
  induction l with
  | nil => simp [visibleFrom]
  | cons x above ih =>
    intro i
    obtain ⟨start, stop⟩ := x
    simp only [visibleFrom]
    rw [List.pairwise_append]
    refine ⟨?_, ih (i + 1), ?_⟩
    · split
      · simp
      · refine (carve_apart i stop _ start (by omega) ?_).imp (fun h => Or.inl (Int.le_of_lt h))
        rintro ⟨s, e⟩ hd
        simp only [mem_sortSpans, List.mem_filter, Bool.and_eq_true, decide_eq_true_eq] at hd
        exact hd.2.1.1
    · -- A stretch of the clip and one of a clip above it: no millisecond is
      -- in both, for at each only the topmost is heard.
      intro a ha b hb
      split at ha
      · simp at ha
      · have hai := carve_inside i stop _ start (by omega) a ha
        obtain ⟨k, c, hk1, hk2, hk3⟩ := visibleFrom_inside (i + 1) above b hb
        apply Classical.byContradiction
        intro hap
        simp only [Apart, not_or, Int.not_le] at hap
        -- The first millisecond of the later one.
        have hta : a.holds (max a.start b.start) := by simp only [Stretch.holds]; omega
        have htb : b.holds (max a.start b.start) := by simp only [Stretch.holds]; omega
        have t1 := (visibleFrom_holds i ((start, stop) :: above) (max a.start b.start) 0).mp
          ⟨a, by rw [visibleFrom, if_neg (by omega)]; exact List.mem_append_left _ ha,
            by omega, hta⟩
        have t2 := (visibleFrom_holds i ((start, stop) :: above) (max a.start b.start) (k + 1)).mp
          ⟨b, by rw [visibleFrom]; exact List.mem_append_right _ hb, by omega, htb⟩
        have := topmost_unique _ _ _ _ t1 t2
        omega

/-- Two stretches of one clip have a gap between them. -/
theorem no_seam (spans : List Span) (v w : Stretch) (hv : v ∈ visible spans)
    (hw : w ∈ visible spans) (h : w.clip = v.clip) :
    v = w ∨ v.stop < w.start ∨ w.stop < v.start := by
  have ordered : ∀ (l : List Span) (i : Nat),
      (visibleFrom i l).Pairwise fun a b => a.clip = b.clip → a.stop < b.start := by
    intro l
    induction l with
    | nil => simp [visibleFrom]
    | cons x above ih =>
      intro i
      obtain ⟨start, stop⟩ := x
      simp only [visibleFrom]
      rw [List.pairwise_append]
      refine ⟨?_, ih (i + 1), ?_⟩
      · split
        · simp
        · refine (carve_apart i stop _ start (by omega) ?_).imp
            (fun {a b} h (_ : a.clip = b.clip) => h)
          rintro ⟨s, e⟩ hd
          simp only [mem_sortSpans, List.mem_filter, Bool.and_eq_true, decide_eq_true_eq] at hd
          exact hd.2.1.1
      · intro a ha b hb hab
        split at ha
        · simp at ha
        · have hai := carve_inside i stop _ start (by omega) a ha
          obtain ⟨k, c, hk1, _⟩ := visibleFrom_inside (i + 1) above b hb
          omega
  have either : ∀ (l : List Stretch), (l.Pairwise fun a b => a.clip = b.clip → a.stop < b.start) →
      v ∈ l → w ∈ l → v = w ∨ v.stop < w.start ∨ w.stop < v.start := by
    intro l
    induction l with
    | nil => simp
    | cons x xs ih =>
      intro hp hv hw
      simp only [List.pairwise_cons] at hp
      rcases List.mem_cons.mp hv with rfl | hv' <;> rcases List.mem_cons.mp hw with rfl | hw'
      · exact Or.inl rfl
      · exact Or.inr (Or.inl (hp.1 w hw' h.symm))
      · exact Or.inr (Or.inr (hp.1 v hv' h))
      · exact ih hp.2 hv' hw'
  exact either _ (ordered spans 0) hv hw

/-- A list of which at most one satisfies `p` at a time, once filtered. -/
theorem filter_apart (l : List Stretch) (t : Int) (h : l.Pairwise Apart) :
    (l.filter fun v => decide (v.holds t)).length =
      if ∃ v ∈ l, v.holds t then 1 else 0 := by
  induction l with
  | nil => simp
  | cons x xs ih =>
    simp only [List.pairwise_cons] at h
    obtain ⟨hx, hxs⟩ := h
    have := ih hxs
    by_cases hp : x.holds t
    · have none_later : ¬ ∃ v ∈ xs, v.holds t := by
        rintro ⟨v, hv, hvt⟩
        have := hx v hv
        simp only [Apart, Stretch.holds] at this hp hvt
        omega
      rw [if_neg none_later] at this
      simp [hp, this]
    · simp [hp, this]

/-- **One clip at a time.** Exactly one stretch holds a millisecond that some
clip of the lane covers, and none holds one that no clip covers. -/
theorem heard_once (spans : List Span) (t : Int) :
    ((visible spans).filter fun v => decide (v.holds t)).length =
      if ∃ c ∈ spans, Covers c t then 1 else 0 := by
  rw [filter_apart _ _ (stretches_apart spans)]
  have : (∃ v ∈ visible spans, v.holds t) ↔ ∃ c ∈ spans, Covers c t := by
    constructor
    · rintro ⟨v, hv, ht⟩
      obtain ⟨⟨c, hc, h⟩, _⟩ := (visible_topmost spans t v.clip).mp ⟨v, hv, rfl, ht⟩
      exact ⟨c, List.mem_of_getElem? hc, h⟩
    · rintro ⟨c, hc, h⟩
      obtain ⟨j, hj⟩ := exists_topmost spans t ⟨c, hc, h⟩
      obtain ⟨v, hv, _, ht⟩ := (visible_topmost spans t j).mpr hj
      exact ⟨v, hv, ht⟩
  simp only [this]

/-! ## What the lane plays -/

theorem spanOf_getElem? (clips : List (Int × Int)) (k : Nat) :
    (clips.map spanOf)[k]? = clips[k]?.map spanOf := by simp

theorem unknownFrom_short (i : Nat) (clips : List (Int × Int)) :
    ∀ p ∈ unknownFrom i clips, p.dur ≤ 0 := by
  induction clips generalizing i with
  | nil => simp [unknownFrom]
  | cons c rest ih =>
    intro p hp
    simp only [unknownFrom, List.mem_append] at hp
    rcases hp with hp | hp
    · split at hp
      · simp only [List.mem_singleton] at hp; subst hp; assumption
      · simp at hp
    · exact ih _ p hp

/-- A piece is a stretch heard of a clip of known length, or one of the clips
of unknown length whole. -/
theorem mem_lanePieces (clips : List (Int × Int)) (p : Piece) (hp : p ∈ lanePieces clips) :
    p.dur ≤ 0 ∨ ∃ v ∈ visible (clips.map spanOf), ∃ c, clips[v.clip]? = some c ∧ 0 < c.2 ∧
      c.1 ≤ v.start ∧ v.start < v.stop ∧ v.stop ≤ c.1 + c.2 ∧
      p = { clip := v.clip, start := v.start, dur := v.stop - v.start, src := v.start - c.1,
            fadeIn := v.start > c.1, fadeOut := v.stop < c.1 + c.2 } := by
  simp only [lanePieces, List.mem_append, List.mem_map] at hp
  rcases hp with ⟨v, hv, rfl⟩ | hp
  · right
    obtain ⟨s, hs, h1, h2, h3⟩ := visible_inside _ v hv
    rw [spanOf_getElem?] at hs
    obtain ⟨c, hc, rfl⟩ := Option.map_eq_some_iff.mp hs
    simp only [spanOf] at h1 h2 h3
    refine ⟨v, hv, c, hc, by omega, h1, h2, by omega, ?_⟩
    have : max c.2 0 = c.2 := by omega
    simp [pieceOf, List.getD, spanOf_getElem?, hc, spanOf, this]
  · left; exact unknownFrom_short 0 clips p hp

/-- **At every millisecond the lane plays the clip on top.** A piece of clip
`k` plays millisecond `m` of its file at `t` exactly if `k` is the topmost
clip covering `t`, and `m` is the millisecond of the file that lies there.
(A piece of a clip of unknown length has no length either: see
`unknown_length_whole`.) -/
theorem plays_topmost (clips : List (Int × Int)) (t : Int) (k : Nat) (m : Int) :
    (∃ p ∈ lanePieces clips, p.clip = k ∧ p.start ≤ t ∧ t < p.start + p.dur ∧
        m = p.src + (t - p.start)) ↔
      Topmost (clips.map spanOf) t k ∧ ∃ c, clips[k]? = some c ∧ m = t - c.1 := by
  constructor
  · rintro ⟨p, hp, hk, h1, h2, hm⟩
    rcases mem_lanePieces clips p hp with h | ⟨v, hv, c, hc, _, _, _, _, rfl⟩
    · omega
    · simp only at hk h1 h2 hm
      subst hk
      refine ⟨(visible_topmost _ t v.clip).mp ⟨v, hv, rfl, ?_⟩, c, hc, by omega⟩
      simp only [Stretch.holds]; omega
  · rintro ⟨ht, c, hc, hm⟩
    obtain ⟨v, hv, hk, h1, h2⟩ := (visible_topmost _ t k).mpr ht
    refine ⟨pieceOf (clips.map spanOf) v, ?_, ?_⟩
    · simp only [lanePieces, List.mem_append, List.mem_map]
      exact Or.inl ⟨v, hv, rfl⟩
    · subst hk
      simp [pieceOf, List.getD, spanOf_getElem?, hc, spanOf]
      omega

/-- **Nothing is played past an end of the clip**: a piece of a clip of known
length lies inside it on the timeline, and what it plays inside its file. -/
theorem inside_the_clip (clips : List (Int × Int)) (p : Piece) (hp : p ∈ lanePieces clips)
    (hd : 0 < p.dur) : ∃ c, clips[p.clip]? = some c ∧
      c.1 ≤ p.start ∧ p.start + p.dur ≤ c.1 + c.2 ∧
      p.src = p.start - c.1 ∧ 0 ≤ p.src ∧ p.src + p.dur ≤ c.2 := by
  rcases mem_lanePieces clips p hp with h | ⟨v, _, c, hc, _, _, _, _, rfl⟩
  · omega
  · exact ⟨c, hc, by simp only; omega, by simp only; omega, rfl, by simp only; omega,
      by simp only; omega⟩

/-- What a piece says of its clip, in the terms of what covers what. -/
theorem piece_edges (clips : List (Int × Int)) (p : Piece) (hp : p ∈ lanePieces clips)
    (hd : 0 < p.dur) : ∃ c, clips[p.clip]? = some c ∧ 0 < c.2 ∧
      (p.fadeIn = true ↔ Covers (spanOf c) (p.start - 1)) ∧
      (p.fadeOut = true ↔ Covers (spanOf c) (p.start + p.dur)) := by
  rcases mem_lanePieces clips p hp with h | ⟨v, _, c, hc, hc2, _, _, _, rfl⟩
  · omega
  · refine ⟨c, hc, hc2, ?_, ?_⟩ <;> simp only [Covers, spanOf, decide_eq_true_eq] <;> omega

/-- Where a stretch of clip `k` ends and the clip goes on, another is on top. -/
theorem hidden_beside (clips : List (Int × Int)) (p : Piece) (hp : p ∈ lanePieces clips)
    (hd : 0 < p.dur) (c : Int × Int) (hc : clips[p.clip]? = some c) (t : Int)
    (ht : t = p.start - 1 ∨ t = p.start + p.dur) (hct : Covers (spanOf c) t) :
    ∃ k d, p.clip < k ∧ (clips.map spanOf)[k]? = some d ∧ Covers d t := by
  apply Classical.byContradiction
  intro hno
  -- Then the clip is the topmost there, and heard in a stretch of its own.
  have top : Topmost (clips.map spanOf) t p.clip := by
    refine ⟨⟨spanOf c, by simp [hc], hct⟩, ?_⟩
    intro j d hj hd' hcd
    exact hno ⟨j, d, hj, hd', hcd⟩
  obtain ⟨w, hw, hwk, hwt⟩ := (visible_topmost _ t p.clip).mpr top
  rcases mem_lanePieces clips p hp with h | ⟨v, hv, c', hc', _, _, _, _, rfl⟩
  · omega
  · simp only at ht hwk hc hd
    -- No stretch of a clip abuts another of the same clip.
    simp only [Stretch.holds] at hwt
    rcases no_seam _ v w hv hw hwk with rfl | h | h <;> omega

/-- **A piece fades in exactly at a cut**: where its clip goes on before it,
hidden under one stacked above. At its clip's own start it does not. -/
theorem fade_in_at_cuts (clips : List (Int × Int)) (p : Piece) (hp : p ∈ lanePieces clips)
    (hd : 0 < p.dur) : p.fadeIn = true ↔
      ∃ c, clips[p.clip]? = some c ∧ Covers (spanOf c) (p.start - 1) ∧
        ∃ k d, p.clip < k ∧ (clips.map spanOf)[k]? = some d ∧ Covers d (p.start - 1) := by
  obtain ⟨c, hc, _, hin, _⟩ := piece_edges clips p hp hd
  constructor
  · intro h
    exact ⟨c, hc, hin.mp h, hidden_beside clips p hp hd c hc _ (Or.inl rfl) (hin.mp h)⟩
  · rintro ⟨c', hc', h, _⟩
    rw [hc] at hc'; cases hc'
    exact hin.mpr h

/-- **A piece fades out exactly at a cut**: where its clip goes on after it,
hidden under one stacked above. At its clip's own end it does not. -/
theorem fade_out_at_cuts (clips : List (Int × Int)) (p : Piece) (hp : p ∈ lanePieces clips)
    (hd : 0 < p.dur) : p.fadeOut = true ↔
      ∃ c, clips[p.clip]? = some c ∧ Covers (spanOf c) (p.start + p.dur) ∧
        ∃ k d, p.clip < k ∧ (clips.map spanOf)[k]? = some d ∧ Covers d (p.start + p.dur) := by
  obtain ⟨c, hc, _, _, hout⟩ := piece_edges clips p hp hd
  constructor
  · intro h
    exact ⟨c, hc, hout.mp h, hidden_beside clips p hp hd c hc _ (Or.inr rfl) (hout.mp h)⟩
  · rintro ⟨c', hc', h, _⟩
    rw [hc] at hc'; cases hc'
    exact hout.mpr h

/-- **A clip of unknown length is played whole**, once, from its start, with
no fade; it covers no time (`spanOf`), so it hides none of the others. -/
theorem unknown_length_whole (clips : List (Int × Int)) (k : Nat) (c : Int × Int)
    (hc : clips[k]? = some c) (hd : c.2 ≤ 0) :
    (lanePieces clips).filter (fun p => p.clip == k) = [⟨k, c.1, c.2, 0, false, false⟩] ∧
      ∀ t, ¬ Covers (spanOf c) t := by
  constructor
  · have none_heard : ((visible (clips.map spanOf)).map (pieceOf (clips.map spanOf))).filter
        (fun p => p.clip == k) = [] := by
      rw [List.filter_eq_nil_iff]
      intro p hp
      obtain ⟨v, hv, rfl⟩ := List.mem_map.mp hp
      obtain ⟨s, hs, h1, h2, h3⟩ := visible_inside _ v hv
      intro hk
      have hk : v.clip = k := by simpa [pieceOf] using hk
      rw [hk, spanOf_getElem?, hc] at hs
      simp only [Option.map_some, Option.some.injEq] at hs
      subst hs
      simp only [spanOf] at h1 h2 h3
      omega
    have whole : ∀ (l : List (Int × Int)) (i j : Nat), l[j]? = some c →
        (unknownFrom i l).filter (fun p => p.clip == i + j) = [⟨i + j, c.1, c.2, 0, false, false⟩] := by
      have later : ∀ (l : List (Int × Int)) (i j : Nat), j < i →
          (unknownFrom i l).filter (fun p => p.clip == j) = [] := by
        intro l
        induction l with
        | nil => simp [unknownFrom]
        | cons x xs ih =>
          intro i j hj
          rw [unknownFrom, List.filter_append, ih (i + 1) j (by omega), List.append_nil]
          split
          · have : ¬ i = j := by omega
            simp [this]
          · rfl
      intro l
      induction l with
      | nil => simp
      | cons x xs ih =>
        intro i j hj
        obtain ⟨a, b⟩ := x
        rw [unknownFrom, List.filter_append]
        cases j with
        | zero =>
          simp only [List.getElem?_cons_zero, Option.some.injEq] at hj
          subst hj
          simp only at hd
          rw [later xs (i + 1) (i + 0) (by omega)]
          simp [hd]
        | succ j =>
          have := ih (i + 1) j (by simpa using hj)
          rw [show i + 1 + j = i + (j + 1) by omega] at this
          rw [this]
          split
          · simp
          · rfl
    have := whole clips 0 k hc
    rw [Nat.zero_add] at this
    rw [lanePieces, List.filter_append, none_heard, this, List.nil_append]
  · intro t h
    simp only [Covers, spanOf] at h
    omega

/-! ## The lane's merged analysis -/

/-- A clip's analysis on the merged lane: the lane frame its first frame lies
at, and how many it has. -/
structure Part where
  first : Nat
  frames : Nat
  deriving Repr, DecidableEq

/-- `merge_frame_of`: the frame at `offset` ms, to the nearest (a half up;
the app's floating point takes either neighbour there). -/
def frameOf (sr hop offset : Nat) : Nat := (2 * (offset * sr) + 1000 * hop) / (2000 * hop)

/-- The merge's loops: each part, in the lane's order, written over what lies
there. A lane frame holds `(part, the part's frame)`. -/
def layFrom : Nat → List Part → List (Option (Nat × Nat)) → List (Option (Nat × Nat))
  | _, [], lane => lane
  | i, p :: above, lane => layFrom (i + 1) above
      (lane.mapIdx fun f there =>
        if p.first ≤ f ∧ f < p.first + p.frames then some (i, f - p.first) else there)

/-- One past the last frame of any part; one with no frame doesn't count. -/
def lastFrame : List Part → Nat
  | [] => 0
  | p :: rest => max (if p.frames = 0 then 0 else p.first + p.frames) (lastFrame rest)

/-- Which clip's frame each frame of the merged lane shows (`none`: a gap). -/
def merged (parts : List Part) : List (Option (Nat × Nat)) :=
  layFrom 0 parts (List.replicate (lastFrame parts) none)

/-- The lane frames a part has. -/
def Part.span (p : Part) : Span := (p.first, p.first + p.frames)

theorem layFrom_length (i : Nat) (parts : List Part) (lane : List (Option (Nat × Nat))) :
    (layFrom i parts lane).length = lane.length := by
  induction parts generalizing i lane with
  | nil => rfl
  | cons p above ih => simp [layFrom, ih]

theorem layFrom_shows (i : Nat) (parts : List Part) (lane : List (Option (Nat × Nat))) (f : Nat)
    (hf : f < lane.length) (k m : Nat) :
    (layFrom i parts lane)[f]? = some (some (k, m)) ↔
      (∃ j, k = i + j ∧ Topmost (parts.map Part.span) f j ∧
        ∃ p, parts[j]? = some p ∧ m + p.first = f) ∨
      ((∀ p ∈ parts, ¬ Covers p.span f) ∧ lane[f]? = some (some (k, m))) := by
  induction parts generalizing i lane with
  | nil => simp [layFrom, Topmost]
  | cons p above ih =>
    rw [layFrom, ih (i + 1) _ (by simpa using hf)]
    have here : Covers p.span f ↔ p.first ≤ f ∧ f < p.first + p.frames := by
      simp only [Covers, Part.span]; omega
    constructor
    · rintro (⟨j, hk, ⟨⟨c, hc, hct⟩, hj⟩, q, hq, hm⟩ | ⟨hno, hl⟩)
      · refine Or.inl ⟨j + 1, by omega, ⟨⟨c, by simpa using hc, hct⟩, ?_⟩, q, by simpa using hq, hm⟩
        intro j' d hj' hd
        cases j' with
        | zero => omega
        | succ j' => exact hj j' d (by omega) (by simpa using hd)
      · rw [List.getElem?_mapIdx, List.getElem?_eq_getElem hf, Option.map_some,
          Option.some.injEq] at hl
        split at hl
        · rename_i hp
          simp only [Option.some.injEq, Prod.mk.injEq] at hl
          refine Or.inl ⟨0, by omega, ⟨⟨p.span, by simp, here.mpr hp⟩, ?_⟩, p, by simp, by omega⟩
          intro j' d hj' hd
          cases j' with
          | zero => omega
          | succ j' =>
            simp only [List.map_cons, List.getElem?_cons_succ, List.getElem?_map,
              Option.map_eq_some_iff] at hd
            obtain ⟨q, hq, rfl⟩ := hd
            exact hno q (List.mem_of_getElem? hq)
        · rename_i hp
          refine Or.inr ⟨?_, by rw [List.getElem?_eq_getElem hf, hl]⟩
          intro q hq
          rcases List.mem_cons.mp hq with rfl | hq
          · exact fun h => hp (here.mp h)
          · exact hno q hq
    · rintro (⟨j, hk, ⟨⟨c, hc, hct⟩, hj⟩, q, hq, hm⟩ | ⟨hno, hl⟩)
      · cases j with
        | zero =>
          simp only [List.getElem?_cons_zero, Option.some.injEq] at hq
          subst hq
          simp only [List.map_cons, List.getElem?_cons_zero, Option.some.injEq] at hc
          subst hc
          refine Or.inr ⟨?_, ?_⟩
          · intro q hq
            obtain ⟨j', hj'⟩ := List.mem_iff_getElem?.mp hq
            exact hj (j' + 1) q.span (by omega) (by simp [hj'])
          · rw [List.getElem?_mapIdx, List.getElem?_eq_getElem hf, Option.map_some,
              if_pos (here.mp hct)]
            simp only [Option.some.injEq, Prod.mk.injEq]
            omega
        | succ j =>
          refine Or.inl ⟨j, by omega, ⟨⟨c, by simpa using hc, hct⟩, ?_⟩, q, by simpa using hq, hm⟩
          intro j' d hj' hd
          exact hj (j' + 1) d (by omega) (by simpa using hd)
      · refine Or.inr ⟨fun q hq => hno q (List.mem_cons_of_mem _ hq), ?_⟩
        rw [List.getElem?_eq_getElem hf, Option.some.injEq] at hl
        have := hno p (List.mem_cons_self ..)
        rw [List.getElem?_mapIdx, List.getElem?_eq_getElem hf, Option.map_some,
          if_neg (fun h => this (here.mpr h)), hl]

theorem lastFrame_past (parts : List Part) (f : Nat) (h : ∃ p ∈ parts, Covers p.span f) :
    f < lastFrame parts := by
  induction parts with
  | nil => simp at h
  | cons p rest ih =>
    obtain ⟨q, hq, hc⟩ := h
    rw [lastFrame]
    rcases List.mem_cons.mp hq with rfl | hq
    · simp only [Covers, Part.span] at hc
      split <;> omega
    · have := ih ⟨q, hq, hc⟩
      omega

/-- **The merged analysis stacks its clips as playback does**: a lane frame
shows frame `m` of part `k` exactly if `k` is the topmost of the clips that
have a frame there, and `m` is the one that lies there. -/
theorem merged_shows_topmost (parts : List Part) (f k m : Nat) :
    (merged parts)[f]? = some (some (k, m)) ↔
      Topmost (parts.map Part.span) f k ∧ ∃ p, parts[k]? = some p ∧ m + p.first = f := by
  by_cases hf : f < lastFrame parts
  · rw [merged, layFrom_shows 0 parts _ f (by simpa using hf) k m]
    constructor
    · rintro (⟨j, hj, h⟩ | ⟨_, h⟩)
      · rw [Nat.zero_add] at hj; subst hj; exact h
      · simp [hf] at h
    · intro h
      exact Or.inl ⟨k, by omega, h⟩
  · constructor
    · intro h
      have := (List.getElem?_eq_some_iff.mp h).1
      rw [merged, layFrom_length] at this
      simp at this
      omega
    · rintro ⟨⟨⟨c, hc, hct⟩, _⟩, _⟩
      rw [List.getElem?_map, Option.map_eq_some_iff] at hc
      obtain ⟨p, hp, rfl⟩ := hc
      exact absurd (lastFrame_past parts f ⟨p, List.mem_of_getElem? hp, hct⟩) hf

/-- A lane frame shows nothing exactly if no clip has a frame there. -/
theorem merged_gap (parts : List Part) (f : Nat) (hf : f < lastFrame parts) :
    (merged parts)[f]? = some none ↔ ∀ p ∈ parts, ¬ Covers p.span f := by
  have hlen : f < (merged parts).length := by
    rw [merged, layFrom_length, List.length_replicate]; exact hf
  rw [List.getElem?_eq_getElem hlen]
  constructor
  · intro h p hp hc
    obtain ⟨k, hk⟩ := exists_topmost (parts.map Part.span) f ⟨_, List.mem_map_of_mem hp, hc⟩
    obtain ⟨⟨c, hk', hc'⟩, _⟩ := id hk
    rw [List.getElem?_map, Option.map_eq_some_iff] at hk'
    obtain ⟨q, hq, rfl⟩ := hk'
    have := (merged_shows_topmost parts f k (f - q.first)).mpr
      ⟨hk, q, hq, by simp only [Covers, Part.span] at hc'; omega⟩
    rw [List.getElem?_eq_getElem hlen, h] at this
    simp at this
  · intro h
    cases hm : (merged parts)[f] with
    | none => rfl
    | some x =>
      obtain ⟨k, m⟩ := x
      have := (merged_shows_topmost parts f k m).mp (by rw [List.getElem?_eq_getElem hlen, hm])
      obtain ⟨⟨⟨c, hk, hc⟩, _⟩, _⟩ := this
      rw [List.getElem?_map, Option.map_eq_some_iff] at hk
      obtain ⟨q, hq, rfl⟩ := hk
      exact absurd hc (h q (List.mem_of_getElem? hq))

/-! ## What is shown is what is heard -/

/-- `stft_frame_count`: how many frames `samples` samples make. -/
def frameCount (fft hop samples : Nat) : Nat :=
  if samples = 0 then 0
  else if samples ≤ fft then 1
  else (samples - fft + hop - 1) / hop + 1

/-- A clip with its analysis: its start after the lane's and its length, in
ms, its length in samples, and the lane frame its analysis is laid from. -/
structure Analyzed where
  start : Nat
  dur : Nat
  samples : Nat
  first : Nat
  deriving Repr, DecidableEq

/-- What the app's rounding gives: the length is the samples' to the nearest
ms, the first frame the nearest to the start. -/
def Analyzed.Rounded (sr hop : Nat) (c : Analyzed) : Prop :=
  2 * (1000 * c.samples) ≤ 2 * (c.dur * sr) + sr ∧ 2 * (c.dur * sr) ≤ 2 * (1000 * c.samples) + sr ∧
  2000 * (hop * c.first) ≤ 2 * (c.start * sr) + 1000 * hop ∧
  2 * (c.start * sr) ≤ 2000 * (hop * c.first) + 1000 * hop

def Analyzed.part (fft hop : Nat) (c : Analyzed) : Part :=
  ⟨c.first, frameCount fft hop c.samples⟩

/-- What the clip covers of the lane, in ms. -/
def Analyzed.heard (c : Analyzed) : Span := (c.start, c.start + c.dur)

/-- The moment lane frame `f` describes, the centre of its window, from the
lane's start (`time_of_frame`), in thousandths of a sample. -/
def moment (fft hop f : Nat) : Nat := 1000 * (hop * f) + 500 * fft

/-- The moment is no nearer to an end of the clip than half a window, a hop
and a millisecond. -/
def Analyzed.Clear (sr fft hop : Nat) (c : Analyzed) (f : Nat) : Prop :=
  let near := 500 * fft + 1000 * hop + sr
  let at' := moment fft hop f
  (at' + near ≤ c.start * sr ∨ c.start * sr + near ≤ at') ∧
  (at' + near ≤ (c.start + c.dur) * sr ∨ (c.start + c.dur) * sr + near ≤ at')

theorem frameOf_nearest (sr hop offset : Nat) (hh : 0 < hop) :
    2000 * (hop * frameOf sr hop offset) ≤ 2 * (offset * sr) + 1000 * hop ∧
      2 * (offset * sr) ≤ 2000 * (hop * frameOf sr hop offset) + 1000 * hop := by
  have h1 := Nat.div_mul_le_self (2 * (offset * sr) + 1000 * hop) (2000 * hop)
  have h2 := Nat.lt_div_mul_add (a := 2 * (offset * sr) + 1000 * hop) (b := 2000 * hop) (by omega)
  have e : (2 * (offset * sr) + 1000 * hop) / (2000 * hop) * (2000 * hop) =
      2000 * (hop * frameOf sr hop offset) := by
    rw [frameOf, Nat.mul_comm, Nat.mul_assoc]
  rw [e] at h1 h2
  omega

/-- A clip has a frame at lane frame `f` exactly if it is heard there. -/
theorem frame_is_heard (sr fft hop : Nat) (c : Analyzed) (f : Nat) (hsr : 0 < sr) (hh : 0 < hop)
    (hf : hop ≤ 2 * fft) (hr : c.Rounded sr hop) (hc : c.Clear sr fft hop f) :
    Covers (c.part fft hop).span f ↔ Covers c.heard (moment fft hop f / sr : Nat) := by
  obtain ⟨d1, d2, s1, s2⟩ := hr
  obtain ⟨c1, c2⟩ := hc
  rw [Nat.add_mul] at c2
  -- Heard: in the units of the moment.
  have heard : Covers c.heard (moment fft hop f / sr : Nat) ↔
      c.start * sr ≤ moment fft hop f ∧ moment fft hop f < c.start * sr + c.dur * sr := by
    rw [← Nat.le_div_iff_mul_le hsr, ← Nat.add_mul, ← Nat.div_lt_iff_lt_mul hsr]
    simp only [Covers, Analyzed.heard]
    omega
  -- Shown: in the same.
  have shown : Covers (c.part fft hop).span f ↔
      hop * c.first ≤ hop * f ∧
        hop * f + hop ≤ hop * c.first + hop * frameCount fft hop c.samples := by
    rw [← Nat.mul_add, ← Nat.mul_succ, Nat.mul_le_mul_left_iff hh, Nat.mul_le_mul_left_iff hh]
    simp only [Covers, Analyzed.part, Part.span]
    omega
  have count : (c.samples = 0 ∧ hop * frameCount fft hop c.samples = 0) ∨
      (0 < c.samples ∧ c.samples ≤ fft ∧ hop * frameCount fft hop c.samples = hop) ∨
      (fft < c.samples ∧ c.samples - fft + hop ≤ hop * frameCount fft hop c.samples ∧
        hop * frameCount fft hop c.samples < c.samples - fft + 2 * hop) := by
    rw [frameCount]
    by_cases h0 : c.samples = 0
    · left; simp [h0]
    · by_cases h1 : c.samples ≤ fft
      · right; left; simp [h0, h1]; omega
      · right; right
        rw [if_neg h0, if_neg h1, Nat.mul_add, Nat.mul_one]
        have l1 := Nat.mul_div_le (c.samples - fft + hop - 1) hop
        have l2 := Nat.lt_mul_div_succ (c.samples - fft + hop - 1) hh
        rw [Nat.mul_add, Nat.mul_one] at l2
        omega
  rw [heard, shown]
  simp only [moment] at c1 c2 ⊢
  generalize hop * frameCount fft hop c.samples = g at *
  generalize hop * c.first = a at *
  generalize hop * f = b at *
  generalize c.start * sr = s at *
  generalize c.dur * sr = d at *
  omega

/-- **What a lane's analysis shows is what the lane plays.** Wherever the
moment frame `f` describes is no nearer to an end of any clip than half a
window, a hop and a millisecond, the clip the merged frame is of is the one
heard in that millisecond of the lane. -/
theorem shown_is_heard (sr fft hop : Nat) (clips : List Analyzed) (f k : Nat) (hsr : 0 < sr)
    (hh : 0 < hop) (hf : hop ≤ 2 * fft) (hr : ∀ c ∈ clips, c.Rounded sr hop)
    (hc : ∀ c ∈ clips, c.Clear sr fft hop f) :
    (∃ m, (merged (clips.map (Analyzed.part fft hop)))[f]? = some (some (k, m))) ↔
      Topmost (clips.map Analyzed.heard) (moment fft hop f / sr : Nat) k := by
  have each : ∀ c ∈ clips, Covers (c.part fft hop).span f ↔
      Covers c.heard (moment fft hop f / sr : Nat) :=
    fun c h => frame_is_heard sr fft hop c f hsr hh hf (hr c h) (hc c h)
  have same : Topmost ((clips.map (Analyzed.part fft hop)).map Part.span) f k ↔
      Topmost (clips.map Analyzed.heard) (moment fft hop f / sr : Nat) k := by
    simp only [Topmost, List.getElem?_map, Option.map_map, Option.map_eq_some_iff,
      Function.comp_apply]
    constructor
    · rintro ⟨⟨_, ⟨c, hk, rfl⟩, h⟩, hj⟩
      refine ⟨⟨_, ⟨c, hk, rfl⟩, (each c (List.mem_of_getElem? hk)).mp h⟩, ?_⟩
      rintro j _ hj' ⟨d, hd, rfl⟩ h'
      exact hj j _ hj' ⟨d, hd, rfl⟩ ((each d (List.mem_of_getElem? hd)).mpr h')
    · rintro ⟨⟨_, ⟨c, hk, rfl⟩, h⟩, hj⟩
      refine ⟨⟨_, ⟨c, hk, rfl⟩, (each c (List.mem_of_getElem? hk)).mpr h⟩, ?_⟩
      rintro j _ hj' ⟨d, hd, rfl⟩ h'
      exact hj j _ hj' ⟨d, hd, rfl⟩ ((each d (List.mem_of_getElem? hd)).mp h')
  rw [← same]
  constructor
  · rintro ⟨m, h⟩; exact ((merged_shows_topmost _ f k m).mp h).1
  · intro h
    obtain ⟨⟨c, hk, hc⟩, _⟩ := id h
    rw [List.getElem?_map, Option.map_eq_some_iff] at hk
    obtain ⟨p, hp, rfl⟩ := hk
    refine ⟨f - p.first, (merged_shows_topmost _ f k _).mpr ⟨h, p, hp, ?_⟩⟩
    simp only [Covers, Part.span] at hc
    omega

/-- **And it is of the part of the file heard there**: the frame shown
describes, in the clip's own file, the moment the lane's frame does, to half
a hop (5.3 ms at 48 kHz). -/
theorem shown_part (sr fft hop : Nat) (c : Analyzed) (f m : Nat) (hr : c.Rounded sr hop)
    (hm : m + c.first = f) :
    2 * moment fft hop f ≤ 2 * (c.start * sr + moment fft hop m) + 1000 * hop ∧
      2 * (c.start * sr + moment fft hop m) ≤ 2 * moment fft hop f + 1000 * hop := by
  obtain ⟨_, _, s1, s2⟩ := hr
  subst hm
  simp only [moment, Nat.mul_add]
  omega

/-! ## The assumptions can be met -/

/-- A take of a minute, a phrase of it sung again from 20 to 30 s, and a clip
of unknown length at 40 s: the take plays around the phrase, from where it
then is in its file, faded at the two cuts. -/
example : lanePieces [(0, 60000), (20000, 10000), (40000, 0)] =
    [⟨0, 0, 20000, 0, false, true⟩, ⟨0, 30000, 30000, 30000, true, false⟩,
     ⟨1, 20000, 10000, 0, false, false⟩, ⟨2, 40000, 0, 0, false, false⟩] := by decide

/-- Two phrases that overlap each other over a take. -/
example : visible [(0, 100), (10, 30), (20, 50), (100, 90)] =
    [⟨0, 0, 10⟩, ⟨0, 50, 100⟩, ⟨1, 10, 20⟩, ⟨2, 20, 50⟩] := by decide

/-- The phrase is the topmost 25 s in. -/
example : Topmost [(0, 60000), (20000, 30000)] 25000 1 :=
  (visible_topmost _ _ _).mp ⟨⟨1, 20000, 30000⟩, by decide, rfl, by decide⟩

/-- That lane analyzed at 48 kHz, in windows of 2048 samples every 512: a
frame of the phrase, at a moment clear of every clip's ends. -/
example :
    let take : Analyzed := ⟨0, 60000, 2880000, 0⟩
    let phrase : Analyzed := ⟨20000, 10000, 480000, frameOf 48000 512 20000⟩
    (∀ c ∈ [take, phrase], c.Rounded 48000 512 ∧ c.Clear 48000 2048 512 2000) ∧
      moment 2048 512 2000 / 48000 = 21354 ∧
      Topmost ([take, phrase].map Analyzed.heard) (21354 : Nat) 1 := by
  refine ⟨?_, by decide, (visible_topmost _ _ _).mp ⟨⟨1, 20000, 30000⟩, by decide, rfl, by decide⟩⟩
  intro c hc
  simp only [List.mem_cons, List.not_mem_nil, or_false] at hc
  rcases hc with rfl | rfl <;>
    exact ⟨by simp only [Analyzed.Rounded]; decide, by simp only [Analyzed.Clear]; decide⟩

example : merged [⟨0, 6⟩, ⟨2, 2⟩, ⟨8, 1⟩] =
    [some (0, 0), some (0, 1), some (1, 0), some (1, 1), some (0, 4), some (0, 5), none, none,
     some (2, 0)] := by decide

end Vocara.Lanes
