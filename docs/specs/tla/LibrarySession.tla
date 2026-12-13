------------------------- MODULE LibrarySession -------------------------
EXTENDS Naturals
CONSTANT Bound
(* Zero means absent. A positive value stands for the session owning the
   selection mode, any marked ID and citation order, or displayed data.
   Events may arrive from ANY previous session, including a reopened file. *)
VARIABLES epoch, live, mode, marks, shown
vars == <<epoch, live, mode, marks, shown>>
Init == /\ epoch = 0 /\ live = FALSE /\ mode = 0 /\ marks = 0 /\ shown = 0
Reset == /\ mode' = 0 /\ marks' = 0 /\ shown' = 0
Open == /\ epoch < Bound /\ epoch' = epoch + 1 /\ live' = TRUE /\ Reset
Leave == /\ live /\ live' = FALSE /\ UNCHANGED epoch /\ Reset
Same == UNCHANGED vars
Fresh(t) == live /\ t = epoch
Control(t) ==
    IF Fresh(t) THEN
        /\ UNCHANGED <<epoch, live, shown>>
        /\ \/ /\ mode' = t /\ marks' = marks
           \/ /\ mode = t /\ mode' = t /\ marks' \in {0,t}
           \/ /\ mode' = 0 /\ marks' = 0
    ELSE Same
Reply(t) ==
    IF Fresh(t) THEN
        /\ shown' = t /\ UNCHANGED <<epoch, live, mode, marks>>
    ELSE Same
(* Same includes navigation, a blocked attempt to change libraries and
   a failed open while detached. A refresh may also prune an absent ID. *)
Next == Open \/ Leave \/ Same \/ \E t \in 1..epoch : Control(t) \/ Reply(t)
Spec == Init /\ [][Next]_vars
Isolated ==
    /\ (live => epoch \in 1..Bound)
    /\ (~live => mode = 0 /\ marks = 0 /\ shown = 0)
    /\ mode \in {0,epoch} /\ marks \in {0,mode} /\ shown \in {0,epoch}
SafeStep ==
    /\ ((Open \/ Leave) => (mode' = 0 /\ marks' = 0 /\ shown' = 0))
    /\ \A t \in 1..epoch : (~Fresh(t) /\ (Control(t) \/ Reply(t))) => Same
Safety == [][SafeStep]_vars
=========================================================================
