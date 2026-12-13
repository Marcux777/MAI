----------------------------- MODULE FormDraft -----------------------------
EXTENDS Naturals
(* One existing record or new highlight. changes contains the editable fields
   that differ from their own initial value. "closed" keeps the ancestor open
   until a new explicit request. No deferred ancestor requests. *)
VARIABLES phase, fresh, changes, parent, writes
vars == <<phase, fresh, changes, parent, writes>>
Dirty == changes # {}
Idle == phase = "edit"
Init == /\ Idle /\ fresh \in BOOLEAN /\ changes = {} /\ parent = TRUE /\ writes = 0
SetPhase(p) == /\ phase' = p /\ UNCHANGED <<fresh, changes, parent, writes>>
Edit == /\ Idle /\ changes' \in SUBSET {"field1", "field2"}
        /\ UNCHANGED <<phase, fresh, parent, writes>>
Close == /\ Idle /\ SetPhase(IF Dirty THEN "asking" ELSE "closed")
Cancel == /\ phase = "asking" /\ SetPhase("edit")
Discard == /\ phase = "asking" /\ SetPhase("closed")
Save == /\ Idle /\ (Dirty \/ fresh) /\ SetPhase("writing")
Fail == /\ phase = "writing" /\ SetPhase("edit")
Success == /\ phase = "writing" /\ phase' = "closed" /\ writes' = writes + 1
           /\ UNCHANGED <<fresh, changes, parent>>
CloseParent == /\ parent /\ parent' = (phase # "closed")
               /\ UNCHANGED <<phase, fresh, changes, writes>>
Actions == Edit \/ Close \/ Cancel \/ Discard \/ Save \/ Fail \/ Success
Next == Actions \/ CloseParent \/ UNCHANGED vars
Spec == Init /\ [][Next]_vars
CanRespond == IF phase = "closed" THEN (~parent \/ ENABLED CloseParent) ELSE ENABLED Actions
AtMostOnce == /\ writes \in 0..1 /\ (writes = 1 => phase = "closed")
              /\ (~parent => phase = "closed")
SafeStep ==
    /\ ((phase # "closed" /\ phase' = "closed" /\ Dirty) => (Success \/ Discard))
    /\ ((phase # "closed") => parent')
    /\ ((parent # parent') => (phase = "closed" /\ CloseParent))
    /\ ((phase # "writing" /\ phase' = "writing") => Save)
    /\ ((writes' # writes) => Success)
    /\ ((changes' # changes) => Edit)
    /\ ((Cancel \/ Fail) => UNCHANGED <<changes, parent, writes>>)
Safety == [][SafeStep]_vars
============================================================================
