/- Editor lifecycle. Clean and dirty stand for comparisons with the initial
   editable fields. A new highlight may be saved before its first edit.
   closeParent means a fresh request, never a deferred close. -/
namespace FormDraft

inductive Phase where
  | clean | dirty | asking | writingClean | writingDirty | closed | parentClosed
  deriving DecidableEq

inductive Event where
  | edit | restore | close | closeParent | cancel | discard | save | success | failure
  deriving DecidableEq

open Phase Event

def step (fresh : Bool) : Phase → Event → Phase
  | clean, edit => dirty
  | dirty, restore => clean
  | clean, close => closed
  | dirty, close => asking
  | asking, cancel => dirty
  | asking, Event.discard => closed
  | clean, save => if fresh then writingClean else clean
  | dirty, save => writingDirty
  | writingClean, success | writingDirty, success => closed
  | writingClean, Event.failure => clean
  | writingDirty, Event.failure => dirty
  | closed, closeParent => parentClosed
  | s, _ => s

def pending (s : Phase) : Bool := s == dirty || s == asking || s == writingDirty

theorem preservesDraft (fresh : Bool) (events : List Event) (s : Phase)
    (h : pending s = true)
    (safe : ∀ e ∈ events, e ≠ success ∧ e ≠ Event.discard ∧ e ≠ restore) :
    pending (events.foldl (step fresh) s) = true := by
  induction events generalizing s with
  | nil => exact h
  | cons e es ih =>
    apply ih (step fresh s e)
    · have he := safe e (by simp)
      cases s <;> cases e <;> simp_all [pending, step]
    · exact fun e' h' => safe e' (by simp [h'])

theorem noDeferredClose (fresh : Bool) (s : Phase) (h : s ≠ closed) :
    step fresh s closeParent = s := by
  cases s <;> simp_all [step]

def writes (fresh : Bool) : List Event → Phase → Nat
  | [], _ => 0
  | e :: es, s =>
    (if (s == writingDirty || s == writingClean) && e == success then 1 else 0)
      + writes fresh es (step fresh s e)

theorem once (fresh : Bool) (events : List Event) (s : Phase) :
    writes fresh events s ≤ if s = closed ∨ s = parentClosed then 0 else 1 := by
  induction events generalizing s with
  | nil => simp [writes]
  | cons e es ih =>
    have bound := ih (step fresh s e)
    cases s <;> cases e <;> simp_all [step, writes]
    all_goals cases fresh <;> simp_all

#print axioms preservesDraft
#print axioms noDeferredClose
#print axioms once
end FormDraft
