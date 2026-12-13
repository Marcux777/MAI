/- Abstract control of one notes window. Clean includes a blank new note.
   A manual edit restoring the stored content is the event restore.
   Blocked inputs (including parent close) are no-ops. No GTK or I/O semantics. -/
namespace NoteDraft

inductive Phase where
  | clean | dirty | askDiscard | askDelete | saving | deleting | closed
  deriving DecidableEq

inductive Event where
  | edit | restore | save | requestDelete | closeEditor | closeParent
  | cancel | discard | confirmDelete | success | failure
  deriving DecidableEq

open Phase Event

def step : Phase → Event → Phase
  | clean, edit => dirty
  | dirty, restore => clean
  | clean, closeEditor => closed
  | dirty, closeEditor => askDiscard
  | askDiscard, cancel => dirty
  | askDiscard, Event.discard => closed
  | dirty, save => saving
  | clean, requestDelete => askDelete
  | askDelete, cancel => clean
  | askDelete, confirmDelete => deleting
  | saving, success | deleting, success => closed
  | saving, Event.failure => dirty
  | deleting, Event.failure => clean
  | s, _ => s

def pending (s : Phase) : Bool := s == dirty || s == askDiscard || s == saving

-- A draft survives every finite sequence without save success, deliberate
-- discard, or manually returning to the original text.
theorem preservesDraft (events : List Event) (s : Phase) (h : pending s = true)
    (safe : ∀ e ∈ events, e ≠ success ∧ e ≠ Event.discard ∧ e ≠ restore) :
    pending (events.foldl step s) = true := by
  induction events generalizing s with
  | nil => exact h
  | cons e es ih =>
    apply ih (step s e)
    · have he := safe e (by simp)
      cases s <;> cases e <;> simp_all [pending, step]
    · exact fun e' h' => safe e' (by simp [h'])

def commits : Phase → List Event → Nat
  | _, [] => 0
  | s, e :: es =>
    (if (s == saving || s == deleting) && e == success then 1 else 0)
      + commits (step s e) es

theorem once (events : List Event) (s : Phase) :
    commits s events ≤ if s = closed then 0 else 1 := by
  induction events generalizing s with
  | nil => simp [commits]
  | cons e es ih =>
    have bound := ih (step s e)
    cases s <;> cases e <;> simp_all [step, commits]

#print axioms preservesDraft
#print axioms once
end NoteDraft
