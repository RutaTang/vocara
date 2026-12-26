/-!
# The register shares add up

Mirrors `vocara_app`'s `whole_shares`: how much of a take is sung in chest,
mix and head voice, in whole percents. A share is a count of `1/d` parts of a
percent here. The app's are floats: the vectors' are of 1/1024, which a float
holds exactly, and a test asks what is proved here of the shares of every
count of frames up to 150.

* `shares_add_up`: the whole numbers add up to what the shares do, rounded:
  to 100, for shares of a take.
* `each_within_one`: none is a whole percent off.
* `whole_stays`: a share that is a whole number reads as it is, so a register
  not sung in reads 0%.
* `larger_reads_no_smaller`: nor does a larger share read as less.
-/

namespace Vocara.Shares

/-- `shares` of three, by their number. -/
abbrev Three := Nat → Nat

/-- What rounding down takes off a share. -/
def lost (d : Nat) (x : Three) (i : Nat) : Nat := x i % d

/-- `sort_by(|a, b| compare_f64(lost(b), lost(a)))`: stable. -/
def insertLost (d : Nat) (x : Three) (i : Nat) : List Nat → List Nat
  | [] => [i]
  | j :: js => if lost d x i ≥ lost d x j then i :: j :: js else j :: insertLost d x i js

def mostFirst (d : Nat) (x : Three) : List Nat := [0, 1, 2].foldr (insertLost d x) []

/-- A sum of shares to the nearest whole. -/
def rounded (d sum : Nat) : Nat := (2 * sum + d) / (2 * d)

/-- `missing.max(0)`. -/
def missing (d : Nat) (x : Three) : Nat :=
  rounded d (x 0 + x 1 + x 2) - (x 0 / d + x 1 / d + x 2 / d)

/-- `whole_shares`. -/
def whole (d : Nat) (x : Three) (i : Nat) : Nat :=
  x i / d + if i ∈ (mostFirst d x).take (missing d x) then 1 else 0

/-- What is missing, by what the three lost: none, or one, two or three. -/
theorem missing_bounds (d : Nat) (x : Three) (hd : 0 < d) :
    rounded d (x 0 + x 1 + x 2) = x 0 / d + x 1 / d + x 2 / d + missing d x ∧
      missing d x ≤ 3 ∧
      2 * d * missing d x ≤ 2 * (lost d x 0 + lost d x 1 + lost d x 2) + d ∧
      2 * (lost d x 0 + lost d x 1 + lost d x 2) + d < 2 * d * (missing d x + 1) := by
  have e : ∀ i, x i = d * (x i / d) + lost d x i := fun i => (Nat.div_add_mod ..).symm
  have l : ∀ i, lost d x i < d := fun i => Nat.mod_lt _ hd
  have sum : rounded d (x 0 + x 1 + x 2) = x 0 / d + x 1 / d + x 2 / d +
      (2 * (lost d x 0 + lost d x 1 + lost d x 2) + d) / (2 * d) := by
    unfold rounded
    rw [show 2 * (x 0 + x 1 + x 2) + d =
      2 * (lost d x 0 + lost d x 1 + lost d x 2) + d + 2 * d * (x 0 / d + x 1 / d + x 2 / d) by
        rw [Nat.mul_assoc 2 d, Nat.mul_add d, Nat.mul_add d]
        have := e 0; have := e 1; have := e 2; omega,
      Nat.add_mul_div_left _ _ (by omega), Nat.add_comm]
  have m : missing d x = (2 * (lost d x 0 + lost d x 1 + lost d x 2) + d) / (2 * d) := by
    unfold missing; rw [sum]; exact Nat.add_sub_cancel_left ..
  refine ⟨by omega, ?_, ?_, ?_⟩
  · have := l 0; have := l 1; have := l 2
    rw [m, ← Nat.lt_succ_iff, Nat.div_lt_iff_lt_mul (by omega)]
    omega
  · rw [m]; exact Nat.mul_div_le ..
  · rw [m]; exact Nat.lt_mul_div_succ _ (by omega)

/-- The six orders of three losses, and what each gives. -/
theorem order_cases (d : Nat) (x : Three) :
    ∃ i j k, mostFirst d x = [i, j, k] ∧ lost d x i ≥ lost d x j ∧ lost d x j ≥ lost d x k ∧
      ((i = 0 ∧ j = 1 ∧ k = 2) ∨ (i = 0 ∧ j = 2 ∧ k = 1) ∨ (i = 1 ∧ j = 0 ∧ k = 2) ∨
        (i = 1 ∧ j = 2 ∧ k = 0) ∨ (i = 2 ∧ j = 0 ∧ k = 1) ∨ (i = 2 ∧ j = 1 ∧ k = 0)) := by
  simp only [mostFirst, List.foldr, insertLost]
  by_cases h12 : lost d x 1 ≥ lost d x 2 <;> by_cases h01 : lost d x 0 ≥ lost d x 1 <;>
    by_cases h02 : lost d x 0 ≥ lost d x 2 <;>
    simp only [h12, h01, h02, if_true, if_false, insertLost] <;>
    first
    | exact ⟨_, _, _, rfl, by omega, by omega, by simp⟩
    | omega

/-- **The shares shown add up** to what the shares do, to the nearest whole. -/
theorem shares_add_up (d : Nat) (x : Three) (hd : 0 < d) :
    whole d x 0 + whole d x 1 + whole d x 2 = rounded d (x 0 + x 1 + x 2) := by
  obtain ⟨hr, h3, _, _⟩ := missing_bounds d x hd
  obtain ⟨i, j, k, ho, _, _, h⟩ := order_cases d x
  rw [hr]
  unfold whole
  rw [ho]
  rcases (by omega : missing d x = 0 ∨ missing d x = 1 ∨ missing d x = 2 ∨ missing d x = 3) with
    m | m | m | m <;> rw [m] <;>
    rcases h with ⟨rfl, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ |
      ⟨rfl, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ <;> simp <;> omega

/-- To 100 for the shares of a take, which are 100 but for less than half a
percent. -/
theorem shares_make_a_hundred (d : Nat) (x : Three) (hd : 0 < d)
    (h1 : 200 * d ≤ 2 * (x 0 + x 1 + x 2) + d) (h2 : 2 * (x 0 + x 1 + x 2) + d < 202 * d) :
    whole d x 0 + whole d x 1 + whole d x 2 = 100 := by
  rw [shares_add_up d x hd]
  unfold rounded
  rw [Nat.div_eq_iff (by omega)]
  omega

/-- One more is given only for something lost. -/
theorem given_for_a_loss (d : Nat) (x : Three) (hd : 0 < d) (i : Nat)
    (h : i ∈ (mostFirst d x).take (missing d x)) : 0 < lost d x i := by
  obtain ⟨_, h3, h4, _⟩ := missing_bounds d x hd
  have l : ∀ i, lost d x i < d := fun i => Nat.mod_lt _ hd
  have l0 := l 0; have l1 := l 1; have l2 := l 2
  obtain ⟨a, b, c, ho, _, _, hh⟩ := order_cases d x
  rw [ho] at h
  rcases (by omega : missing d x = 0 ∨ missing d x = 1 ∨ missing d x = 2 ∨ missing d x = 3) with
    m | m | m | m <;> rw [m] at h h4 <;>
    rcases hh with ⟨rfl, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ |
      ⟨rfl, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ <;> simp at h <;>
    first
    | omega
    | (rcases h with rfl | rfl | rfl <;> omega)
    | (rcases h with rfl | rfl <;> omega)
    | (subst h; omega)

/-- **None is a whole percent off its share.** -/
theorem each_within_one (d : Nat) (x : Three) (hd : 0 < d) (i : Nat) :
    x i < d * whole d x i + d ∧ d * whole d x i < x i + d := by
  have e : x i = d * (x i / d) + lost d x i := (Nat.div_add_mod ..).symm
  have l : lost d x i < d := Nat.mod_lt _ hd
  unfold whole
  split
  · rename_i h
    have := given_for_a_loss d x hd i h
    rw [Nat.mul_add]; omega
  · rw [Nat.mul_add]; omega

/-- **A share that is a whole number reads as it is**: 0% where none is. -/
theorem whole_stays (d : Nat) (x : Three) (hd : 0 < d) (i n : Nat) (h : x i = d * n) :
    whole d x i = n := by
  have z : lost d x i = 0 := by unfold lost; rw [h]; exact Nat.mul_mod_right ..
  unfold whole
  rw [if_neg (fun hm => by have := given_for_a_loss d x hd i hm; omega), h,
    Nat.mul_div_cancel_left _ hd]
  rfl

/-- **A larger share never reads as less.** -/
theorem larger_reads_no_smaller (d : Nat) (x : Three) (hd : 0 < d) (i j : Nat) (hi : i < 3)
    (hj : j < 3) (h : x j < x i) : whole d x j ≤ whole d x i := by
  have ei : x i = d * (x i / d) + lost d x i := (Nat.div_add_mod ..).symm
  have ej : x j = d * (x j / d) + lost d x j := (Nat.div_add_mod ..).symm
  have hle : x j / d ≤ x i / d := Nat.div_le_div_right (by omega)
  unfold whole
  by_cases hf : x j / d < x i / d
  · split <;> split <;> omega
  · have hq : x j / d = x i / d := by omega
    rw [hq] at ej ⊢
    have hl : lost d x j < lost d x i := by omega
    -- With as much rounded down, the larger one lost more: it comes first.
    obtain ⟨a, b, c, ho, _, _, hh⟩ := order_cases d x
    have h3 := (missing_bounds d x hd).2.1
    rw [ho]
    have hi' : i = 0 ∨ i = 1 ∨ i = 2 := by omega
    have hj' : j = 0 ∨ j = 1 ∨ j = 2 := by omega
    rcases (by omega : missing d x = 0 ∨ missing d x = 1 ∨ missing d x = 2 ∨ missing d x = 3) with
      m | m | m | m <;> rw [m] <;>
      rcases hh with ⟨rfl, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ |
        ⟨rfl, rfl, rfl⟩ | ⟨rfl, rfl, rfl⟩ <;>
      rcases hi' with rfl | rfl | rfl <;> rcases hj' with rfl | rfl | rfl <;>
      first
      | omega
      | simp

/-! ## Examples -/

/-- The shares by a list, in thirds of a percent here. -/
def of (l : List Nat) : Three := fun i => l.getD i 0

/-- Three equal thirds: 34, 33 and 33, where each rounded alone reads 33. -/
example : [0, 1, 2].map (whole 3 (of [100, 100, 100])) = [34, 33, 33] ∧
    200 * 3 ≤ 2 * (100 + 100 + 100) + 3 ∧ 2 * (100 + 100 + 100) + 3 < 202 * 3 := by decide

/-- A register not sung in stays at 0%, half a percent each beside it. -/
example : [0, 1, 2].map (whole 2 (of [101, 0, 99])) = [51, 0, 49] := by decide

/-- Nothing sung: nothing is missing. -/
example : [0, 1, 2].map (whole 1024 (of [0, 0, 0])) = [0, 0, 0] := by decide

/-- Shares a little off a whole each way, as sums of rounded numbers are. -/
example : [0, 1, 2].map (whole 1024 (of [51199, 51199, 1])) = [50, 50, 0] ∧
    [0, 1, 2].map (whole 1024 (of [51200, 51200, 1])) = [50, 50, 0] := by decide

end Vocara.Shares
