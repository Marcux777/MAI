/- The order and set of selected IDs share an owner. A response can come
   from any previous session, even when a file has been reopened. -/
namespace LibrarySession

structure View where
  epoch : Nat
  live : Bool
  mode : Bool := false
  marks : Option Nat := none
  shown : Option Nat := none

inductive Event where
  | start | leave | stay
  | control (owner : Nat) (enabled marked : Bool)
  | reply (owner : Nat)

def step (v : View) : Event → View
  | .start => { epoch := v.epoch + 1, live := true }
  | .leave => { epoch := v.epoch, live := false }
  | .stay => v
  | .control t enabled marked =>
    if v.live = true ∧ t = v.epoch then
      { v with mode := enabled, marks := if enabled && marked then some t else none }
    else v
  | .reply t =>
    if v.live = true ∧ t = v.epoch then { v with shown := some t } else v

def Isolated (v : View) : Prop :=
  (v.mode = true → v.live = true) ∧
  (∀ t, v.marks = some t → v.mode = true ∧ t = v.epoch) ∧
  (∀ t, v.shown = some t → v.live = true ∧ t = v.epoch)

def initial : View := { epoch := 0, live := false }

theorem initialIsolated : Isolated initial := by
  simp [Isolated, initial]

theorem invariant (v : View) (ok : Isolated v) (e : Event) : Isolated (step v e) := by
  cases e with
  | start | leave => simp [Isolated, step]
  | stay => exact ok
  | control t on marked =>
    by_cases h : v.live = true ∧ t = v.epoch
    · cases on <;> cases marked <;> simp [Isolated, step, h] <;>
        exact fun id e => (ok.2.2 id e).2
    · simpa [step, h] using ok
  | reply t =>
    by_cases h : v.live = true ∧ t = v.epoch
    · simp [Isolated, step, h]
      exact ok.2.1
    · simpa [step, h] using ok

theorem afterEvents (events : List Event) (v : View) (h : Isolated v) :
    Isolated (events.foldl step v) := by
  induction events generalizing v with
  | nil => exact h
  | cons e rest ih => exact ih _ (invariant v h e)

theorem fromInitial (events : List Event) : Isolated (events.foldl step initial) :=
  afterEvents events initial initialIsolated

theorem detached (v : View) :
    (step v .leave).marks = none ∧ (step v .start).marks = none ∧
    (step v .leave).mode = false ∧ (step v .start).mode = false ∧
    (step v .leave).shown = none ∧ (step v .start).shown = none := by
  simp [step]

theorem obsolete (v : View) (t : Nat) (on marked : Bool)
    (h : ¬ (v.live = true ∧ t = v.epoch)) :
    step v (.control t on marked) = v ∧ step v (.reply t) = v := by
  simp [step, h]

#print axioms initialIsolated
#print axioms fromInitial
#print axioms afterEvents
#print axioms detached
#print axioms obsolete
end LibrarySession
