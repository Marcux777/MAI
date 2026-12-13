--------------------------- MODULE NoteDraft ---------------------------
EXTENDS Naturals
(*
One visible modal editor. "new" starts blank, "old" contains A. B is another
text. Each success closes this editor and requests a fresh list. A failure
can retry. An unconfirmed prompt or pending operation may wait indefinitely.
*)
VARIABLES stage, item, text, disk, writes, reload
vars == <<stage,item,text,disk,writes,reload>>
Idle == stage = "edit"
NewText(i) == IF i = "old" THEN "A" ELSE ""
Dirty == text # NewText(item)
Pending == stage \in {"save","delete"}
Prompt == stage \in {"discard?","delete?"}
OnlyStage(s) == /\ stage' = s /\ UNCHANGED <<item,text,disk,writes,reload>>

Init == /\ stage = "edit" /\ item \in {"old","new"}
        /\ text = NewText(item) /\ disk = "A" /\ writes = 0 /\ reload = FALSE
Edit == /\ Idle /\ text' \in {"","A","B"}
        /\ UNCHANGED <<stage,item,disk,writes,reload>>
Switch == /\ Idle /\ ~Dirty
          /\ item' \in {"old","new"} /\ text' = NewText(item')
          /\ UNCHANGED <<stage,disk,writes,reload>>
RequestClose == /\ Idle /\ OnlyStage(IF Dirty THEN "discard?" ELSE "closed")
Discard == /\ stage = "discard?" /\ OnlyStage("closed")
Cancel == /\ Prompt /\ OnlyStage("edit")
RequestDelete == /\ Idle /\ ~Dirty /\ item = "old" /\ OnlyStage("delete?")
ConfirmDelete == /\ stage = "delete?" /\ OnlyStage("delete")
Save == /\ Idle /\ Dirty /\ text # "" /\ OnlyStage("save")
Fail == /\ Pending /\ OnlyStage("edit")
Success == /\ Pending /\ stage' = "closed"
           /\ disk' = IF stage = "save" THEN text ELSE "removed"
           /\ writes' = writes + 1 /\ reload' = TRUE /\ UNCHANGED <<item,text>>
(* Main close and repeated requests are refused. A closed editor is terminal. *)
Refuse == /\ UNCHANGED vars
UserOrWorker == Edit \/ Switch \/ RequestClose \/ Discard \/ Cancel \/ RequestDelete
                \/ ConfirmDelete \/ Save \/ Fail \/ Success
Next == UserOrWorker \/ Refuse
CanRespond == stage = "closed" \/ ENABLED UserOrWorker
Spec == Init /\ [][Next]_vars

SingleCommit == /\ writes \in 0..1 /\ reload = (writes = 1)
                /\ (reload => stage = "closed") /\ (writes = 0 => disk = "A")
NoDirtyDelete == stage \in {"delete?", "delete"} => (~Dirty /\ item = "old")
SafeStep ==
    /\ ((disk' # disk \/ writes' # writes \/ reload' # reload) => Success)
    /\ ((stage' = "closed" /\ stage # "closed" /\ Dirty) => (Discard \/ Success))
    /\ ((item' # item) => (Idle /\ ~Dirty))
    /\ ((Prompt \/ Pending) => UNCHANGED <<item,text>>)
    /\ ((Prompt \/ Pending) => (Refuse \/ Cancel \/ Discard \/ ConfirmDelete \/ Fail \/ Success))
    /\ ((Cancel \/ Fail) => UNCHANGED <<item,text,disk,writes,reload>>)
Safety == [][SafeStep]_vars
=========================================================================
