------------------------------ MODULE Organizer ------------------------------
(*
  Modelo formal F1 da maquina de estados do Organizer (REQ11) — Revisao 2 (R1/R2).
  Cobre:
  - Lock exclusivo com ingestao (lock_holder \in {"none", "organizer", "ingest"})
  - Estados do manifesto ("preview", "applying", "applied", "rolling_back", "rolled_back", "failed")
  - Estados por operacao ("planned", "moving", "done", "rolling_back", "reverted", "skipped", "failed")
  - Movimentacao sem sobrescrita (RENAME_NOREPLACE / hard_link+unlink) e caminho EXDEV via .mai.tmp
  - Colisao com arquivo catalogado deslocado para .mai.keep (displaced_file_id / displaced_keep_path)
  - Separacao estrita entre passo fisico no disco e commit transacional SQLite (R2), permitindo Crash entre ambos
  - Instrumentacao real de overwritten em toda escrita/movimentacao em disco + propriedade direta DiskTransitionNoOverwrite (R1)
  - Crash no meio do batch e reconciliacao idempotente no boot + rollback
*)
EXTENDS Naturals, FiniteSets

CONSTANTS
    MaxCrashes

ASSUME MaxCrashes \in Nat

Books == {"b1", "b2", "b3"}
Ops == {1, 2}
Paths == {"src1", "src2", "dst1", "dst2", "tmp1", "tmp2", "keep1", "keep2"}

SrcPath(o) == IF o = 1 THEN "src1" ELSE "src2"
DstPath(o) == IF o = 1 THEN "dst1" ELSE "dst2"
TmpPath(o) == IF o = 1 THEN "tmp1" ELSE "tmp2"
KeepPath(o) == IF o = 1 THEN "keep1" ELSE "keep2"
OpBook(o) == IF o = 1 THEN "b1" ELSE "b2"

(* Detecta sobrescrita fisica se o caminho destino ja estiver ocupado antes da escrita/rename *)
WillOverwrite(target, d) == d[target] # "NONE"

VARIABLES
    manifest_status,
    op_status,
    disk,
    db_path,
    displaced_file,
    displaced_keep,
    exdev_staged,
    watcher_running,
    watcher_saved,
    lock_holder,
    crashes,
    overwritten

vars == <<
    manifest_status, op_status, disk, db_path, displaced_file,
    displaced_keep, exdev_staged, watcher_running, watcher_saved,
    lock_holder, crashes, overwritten
>>

ManifestStates == {"preview", "applying", "applied", "rolling_back", "rolled_back", "failed"}
OpStates == {"planned", "moving", "done", "rolling_back", "reverted", "skipped", "failed"}

TypeOK ==
    /\ manifest_status \in ManifestStates
    /\ op_status \in [Ops -> OpStates]
    /\ disk \in [Paths -> Books \cup {"NONE"}]
    /\ db_path \in [Books -> Paths]
    /\ displaced_file \in [Ops -> Books \cup {"NONE"}]
    /\ displaced_keep \in [Ops -> Paths \cup {"NONE"}]
    /\ exdev_staged \in [Ops -> BOOLEAN]
    /\ watcher_running \in BOOLEAN
    /\ watcher_saved \in BOOLEAN
    /\ lock_holder \in {"none", "organizer", "ingest"}
    /\ crashes \in 0..MaxCrashes
    /\ overwritten \in BOOLEAN

Init ==
    /\ manifest_status = "preview"
    /\ op_status = [o \in Ops |-> "planned"]
    /\ disk = [p \in Paths |->
        IF p = "src1" THEN "b1"
        ELSE IF p = "src2" THEN "b2"
        ELSE IF p = "dst1" THEN "b3"
        ELSE "NONE"]
    /\ db_path = [b \in Books |->
        IF b = "b1" THEN "src1"
        ELSE IF b = "b2" THEN "src2"
        ELSE "dst1"]
    /\ displaced_file = [o \in Ops |-> "NONE"]
    /\ displaced_keep = [o \in Ops |-> "NONE"]
    /\ exdev_staged = [o \in Ops |-> FALSE]
    /\ watcher_running = TRUE
    /\ watcher_saved = TRUE
    /\ lock_holder = "none"
    /\ crashes = 0
    /\ overwritten = FALSE

(* Stuttering fora do lock exclusivo do organizer *)
IngestIdleStep ==
    /\ lock_holder = "none"
    /\ manifest_status \in {"preview", "applied", "rolled_back", "failed"}
    /\ UNCHANGED vars

(* Inicio de apply_manifest: adquire lock exclusivo, pausa watcher, salva watcher_state *)
StartApply ==
    /\ lock_holder = "none"
    /\ manifest_status \in {"preview", "failed"}
    /\ \E o \in Ops : op_status[o] = "planned"
    /\ lock_holder' = "organizer"
    /\ watcher_saved' = watcher_running
    /\ watcher_running' = FALSE
    /\ manifest_status' = "applying"
    /\ UNCHANGED <<op_status, disk, db_path, displaced_file, displaced_keep, exdev_staged, crashes, overwritten>>

(* Passo DB 1 de _apply_op: grava intencao 'moving' (e displaced_* se dst ocupado) ANTES de tocar no disco *)
MarkMoving(o) ==
    /\ lock_holder = "organizer"
    /\ manifest_status = "applying"
    /\ op_status[o] = "planned"
    /\ \A other \in Ops : op_status[other] # "moving"
    /\ op_status' = [op_status EXCEPT ![o] = "moving"]
    /\ IF disk[DstPath(o)] # "NONE" /\ disk[DstPath(o)] # OpBook(o)
       THEN /\ displaced_file' = [displaced_file EXCEPT ![o] = disk[DstPath(o)]]
            /\ displaced_keep' = [displaced_keep EXCEPT ![o] = KeepPath(o)]
       ELSE UNCHANGED <<displaced_file, displaced_keep>>
    /\ UNCHANGED <<manifest_status, disk, db_path, exdev_staged, watcher_running, watcher_saved, lock_holder, crashes, overwritten>>

(* Passo FS 2a (R2): apenas move o arquivo deslocado para .mai.keep sem alterar db_path *)
DisplaceDstToKeepFs(o) ==
    /\ lock_holder = "organizer"
    /\ manifest_status = "applying"
    /\ op_status[o] = "moving"
    /\ displaced_file[o] # "NONE"
    /\ disk[DstPath(o)] = displaced_file[o]
    /\ disk[KeepPath(o)] = "NONE"
    /\ overwritten' = (overwritten \/ WillOverwrite(KeepPath(o), disk))
    /\ disk' = [disk EXCEPT ![KeepPath(o)] = displaced_file[o], ![DstPath(o)] = "NONE"]
    /\ UNCHANGED <<manifest_status, op_status, db_path, displaced_file, displaced_keep, exdev_staged, watcher_running, watcher_saved, lock_holder, crashes>>

(* Passo DB 2b (R2): transacao SQLite separada atualizando db_path do arquivo deslocado *)
CommitDisplacedDb(o) ==
    /\ lock_holder = "organizer"
    /\ manifest_status = "applying"
    /\ op_status[o] = "moving"
    /\ displaced_file[o] # "NONE"
    /\ disk[KeepPath(o)] = displaced_file[o]
    /\ db_path[displaced_file[o]] # KeepPath(o)
    /\ db_path' = [db_path EXCEPT ![displaced_file[o]] = KeepPath(o)]
    /\ UNCHANGED <<manifest_status, op_status, disk, displaced_file, displaced_keep, exdev_staged, watcher_running, watcher_saved, lock_holder, crashes, overwritten>>

(* Caminho mesmo-FS (apenas FS): renameat2(RENAME_NOREPLACE) de src para dst quando dst livre *)
MoveDirect(o) ==
    /\ lock_holder = "organizer"
    /\ manifest_status = "applying"
    /\ op_status[o] = "moving"
    /\ ~exdev_staged[o]
    /\ disk[SrcPath(o)] = OpBook(o)
    /\ disk[DstPath(o)] = "NONE"
    /\ overwritten' = (overwritten \/ WillOverwrite(DstPath(o), disk))
    /\ disk' = [disk EXCEPT ![DstPath(o)] = OpBook(o), ![SrcPath(o)] = "NONE"]
    /\ UNCHANGED <<manifest_status, op_status, db_path, displaced_file, displaced_keep, exdev_staged, watcher_running, watcher_saved, lock_holder, crashes>>

(* Caminho EXDEV passo FS A: copia para .mai.tmp exclusivo *)
ExdevCopyTmp(o) ==
    /\ lock_holder = "organizer"
    /\ manifest_status = "applying"
    /\ op_status[o] = "moving"
    /\ ~exdev_staged[o]
    /\ disk[SrcPath(o)] = OpBook(o)
    /\ disk[TmpPath(o)] = "NONE"
    /\ disk[DstPath(o)] = "NONE"
    /\ overwritten' = (overwritten \/ WillOverwrite(TmpPath(o), disk))
    /\ disk' = [disk EXCEPT ![TmpPath(o)] = OpBook(o)]
    /\ exdev_staged' = [exdev_staged EXCEPT ![o] = TRUE]
    /\ UNCHANGED <<manifest_status, op_status, db_path, displaced_file, displaced_keep, watcher_running, watcher_saved, lock_holder, crashes>>

(* Caminho EXDEV passo FS B: renameat2(RENAME_NOREPLACE) de .mai.tmp para dst *)
ExdevMoveTmpToDst(o) ==
    /\ lock_holder = "organizer"
    /\ manifest_status = "applying"
    /\ op_status[o] = "moving"
    /\ exdev_staged[o]
    /\ disk[TmpPath(o)] = OpBook(o)
    /\ disk[DstPath(o)] = "NONE"
    /\ overwritten' = (overwritten \/ WillOverwrite(DstPath(o), disk))
    /\ disk' = [disk EXCEPT ![DstPath(o)] = OpBook(o), ![TmpPath(o)] = "NONE"]
    /\ exdev_staged' = [exdev_staged EXCEPT ![o] = FALSE]
    /\ UNCHANGED <<manifest_status, op_status, db_path, displaced_file, displaced_keep, watcher_running, watcher_saved, lock_holder, crashes>>

(* Caminho EXDEV passo FS C: remove src somente apos dst conter o livro *)
ExdevUnlinkSrc(o) ==
    /\ lock_holder = "organizer"
    /\ manifest_status = "applying"
    /\ op_status[o] = "moving"
    /\ ~exdev_staged[o]
    /\ disk[DstPath(o)] = OpBook(o)
    /\ disk[SrcPath(o)] = OpBook(o)
    /\ disk' = [disk EXCEPT ![SrcPath(o)] = "NONE"]
    /\ UNCHANGED <<manifest_status, op_status, db_path, displaced_file, displaced_keep, exdev_staged, watcher_running, watcher_saved, lock_holder, crashes, overwritten>>

(* Passo DB final de apply_op: commit somente apos dst conter o livro e eventual displaced estar comitado *)
CommitOpDone(o) ==
    /\ lock_holder = "organizer"
    /\ manifest_status = "applying"
    /\ op_status[o] = "moving"
    /\ IF displaced_file[o] = "NONE" THEN TRUE ELSE db_path[displaced_file[o]] = KeepPath(o)
    /\ disk[DstPath(o)] = OpBook(o)
    /\ disk[SrcPath(o)] = "NONE"
    /\ disk[TmpPath(o)] = "NONE"
    /\ op_status' = [op_status EXCEPT ![o] = "done"]
    /\ db_path' = [db_path EXCEPT ![OpBook(o)] = DstPath(o)]
    /\ UNCHANGED <<manifest_status, disk, displaced_file, displaced_keep, exdev_staged, watcher_running, watcher_saved, lock_holder, crashes, overwritten>>

(* Falha segura antes de alterar o disco (ex.: O_NOFOLLOW/EACCES): marca op 'failed' sem perder arquivo *)
FailOpSafe(o) ==
    /\ lock_holder = "organizer"
    /\ manifest_status = "applying"
    /\ op_status[o] = "moving"
    /\ ~exdev_staged[o]
    /\ disk[SrcPath(o)] = OpBook(o)
    /\ disk[DstPath(o)] # OpBook(o)
    /\ disk[TmpPath(o)] = "NONE"
    /\ (displaced_file[o] = "NONE" \/ disk[DstPath(o)] = displaced_file[o])
    /\ op_status' = [op_status EXCEPT ![o] = "failed"]
    /\ displaced_file' = [displaced_file EXCEPT ![o] = "NONE"]
    /\ displaced_keep' = [displaced_keep EXCEPT ![o] = "NONE"]
    /\ UNCHANGED <<manifest_status, disk, db_path, exdev_staged, watcher_running, watcher_saved, lock_holder, crashes, overwritten>>

FinishApply ==
    /\ lock_holder = "organizer"
    /\ manifest_status = "applying"
    /\ \A o \in Ops : op_status[o] \in {"done", "skipped", "failed"}
    /\ manifest_status' = IF \E o \in Ops : op_status[o] = "failed" THEN "failed" ELSE "applied"
    /\ watcher_running' = watcher_saved
    /\ lock_holder' = "none"
    /\ UNCHANGED <<op_status, disk, db_path, displaced_file, displaced_keep, exdev_staged, watcher_saved, crashes, overwritten>>

(* Rollback do manifesto aplicado *)
StartRollback ==
    /\ lock_holder = "none"
    /\ manifest_status \in {"applied", "failed"}
    /\ \E o \in Ops : op_status[o] = "done"
    /\ lock_holder' = "organizer"
    /\ watcher_saved' = (watcher_running \/ watcher_saved)
    /\ watcher_running' = FALSE
    /\ manifest_status' = "rolling_back"
    /\ UNCHANGED <<op_status, disk, db_path, displaced_file, displaced_keep, exdev_staged, crashes, overwritten>>

MarkRollingBack(o) ==
    /\ lock_holder = "organizer"
    /\ manifest_status = "rolling_back"
    /\ op_status[o] = "done"
    /\ \A other \in Ops : op_status[other] # "rolling_back"
    /\ op_status' = [op_status EXCEPT ![o] = "rolling_back"]
    /\ UNCHANGED <<manifest_status, disk, db_path, displaced_file, displaced_keep, exdev_staged, watcher_running, watcher_saved, lock_holder, crashes, overwritten>>

(* Passo FS rollback 1: apenas move dst de volta para src *)
MoveBackToSrc(o) ==
    /\ lock_holder = "organizer"
    /\ manifest_status = "rolling_back"
    /\ op_status[o] = "rolling_back"
    /\ disk[DstPath(o)] = OpBook(o)
    /\ disk[SrcPath(o)] = "NONE"
    /\ overwritten' = (overwritten \/ WillOverwrite(SrcPath(o), disk))
    /\ disk' = [disk EXCEPT ![SrcPath(o)] = OpBook(o), ![DstPath(o)] = "NONE"]
    /\ UNCHANGED <<manifest_status, op_status, db_path, displaced_file, displaced_keep, exdev_staged, watcher_running, watcher_saved, lock_holder, crashes>>

(* Passo FS rollback 2: apenas restaura .mai.keep para dst *)
RestoreDisplacedFromKeep(o) ==
    /\ lock_holder = "organizer"
    /\ manifest_status = "rolling_back"
    /\ op_status[o] = "rolling_back"
    /\ displaced_file[o] # "NONE"
    /\ disk[SrcPath(o)] = OpBook(o)
    /\ disk[DstPath(o)] = "NONE"
    /\ disk[KeepPath(o)] = displaced_file[o]
    /\ overwritten' = (overwritten \/ WillOverwrite(DstPath(o), disk))
    /\ disk' = [disk EXCEPT ![DstPath(o)] = displaced_file[o], ![KeepPath(o)] = "NONE"]
    /\ UNCHANGED <<manifest_status, op_status, db_path, displaced_file, displaced_keep, exdev_staged, watcher_running, watcher_saved, lock_holder, crashes>>

(* Passo DB rollback 3: commit atomico unico de 'reverted' + ambos file.path *)
CommitOpReverted(o) ==
    /\ lock_holder = "organizer"
    /\ manifest_status = "rolling_back"
    /\ op_status[o] = "rolling_back"
    /\ disk[SrcPath(o)] = OpBook(o)
    /\ disk[DstPath(o)] # OpBook(o)
    /\ (displaced_file[o] = "NONE" \/ (disk[KeepPath(o)] = "NONE" /\ disk[DstPath(o)] = displaced_file[o]))
    /\ op_status' = [op_status EXCEPT ![o] = "reverted"]
    /\ db_path' = IF displaced_file[o] # "NONE"
                  THEN [db_path EXCEPT ![OpBook(o)] = SrcPath(o), ![displaced_file[o]] = DstPath(o)]
                  ELSE [db_path EXCEPT ![OpBook(o)] = SrcPath(o)]
    /\ displaced_file' = [displaced_file EXCEPT ![o] = "NONE"]
    /\ displaced_keep' = [displaced_keep EXCEPT ![o] = "NONE"]
    /\ UNCHANGED <<manifest_status, disk, exdev_staged, watcher_running, watcher_saved, lock_holder, crashes, overwritten>>

FinishRollback ==
    /\ lock_holder = "organizer"
    /\ manifest_status = "rolling_back"
    /\ \A o \in Ops : op_status[o] \in {"reverted", "skipped", "planned", "failed"}
    /\ manifest_status' = "rolled_back"
    /\ watcher_running' = watcher_saved
    /\ lock_holder' = "none"
    /\ UNCHANGED <<op_status, disk, db_path, displaced_file, displaced_keep, exdev_staged, watcher_saved, crashes, overwritten>>

(* Crash pode ocorrer entre QUALQUER passo FS e DB (apply ou rollback), descartando estado volatil em RAM *)
Crash ==
    /\ lock_holder = "organizer"
    /\ manifest_status \in {"applying", "rolling_back"}
    /\ crashes < MaxCrashes
    /\ crashes' = crashes + 1
    /\ lock_holder' = "none"
    /\ exdev_staged' = [o \in Ops |-> FALSE]
    /\ UNCHANGED <<manifest_status, op_status, disk, db_path, displaced_file, displaced_keep, watcher_running, watcher_saved, overwritten>>

(* Reconciliacao idempotente no boot apos crash (R2: cada sub-passo toca apenas FS ou apenas DB) *)
BootReconcileApply(o) ==
    /\ lock_holder = "none"
    /\ manifest_status = "applying"
    /\ op_status[o] = "moving"
    /\ lock_holder' = "organizer"
    /\ watcher_running' = FALSE
    /\ exdev_staged' = [exdev_staged EXCEPT ![o] = FALSE]
    /\ IF disk[TmpPath(o)] # "NONE"
       THEN /\ disk' = [disk EXCEPT ![TmpPath(o)] = "NONE"]
            /\ UNCHANGED <<manifest_status, op_status, db_path, displaced_file, displaced_keep, watcher_saved, crashes, overwritten>>
       ELSE IF displaced_file[o] # "NONE" /\ disk[KeepPath(o)] = displaced_file[o] /\ db_path[displaced_file[o]] # KeepPath(o)
       THEN /\ db_path' = [db_path EXCEPT ![displaced_file[o]] = KeepPath(o)]
            /\ UNCHANGED <<manifest_status, op_status, disk, displaced_file, displaced_keep, watcher_saved, crashes, overwritten>>
       ELSE IF disk[SrcPath(o)] = OpBook(o) /\ disk[DstPath(o)] = OpBook(o)
       THEN /\ disk' = [disk EXCEPT ![SrcPath(o)] = "NONE"]
            /\ UNCHANGED <<manifest_status, op_status, db_path, displaced_file, displaced_keep, watcher_saved, crashes, overwritten>>
       ELSE IF disk[SrcPath(o)] = "NONE" /\ disk[DstPath(o)] = OpBook(o)
       THEN /\ op_status' = [op_status EXCEPT ![o] = "done"]
            /\ db_path' = [db_path EXCEPT ![OpBook(o)] = DstPath(o)]
            /\ UNCHANGED <<manifest_status, disk, displaced_file, displaced_keep, watcher_saved, crashes, overwritten>>
       ELSE /\ op_status' = [op_status EXCEPT ![o] = "planned"]
            /\ UNCHANGED <<manifest_status, disk, db_path, displaced_file, displaced_keep, watcher_saved, crashes, overwritten>>

BootReconcileResumeApply ==
    /\ lock_holder = "none"
    /\ manifest_status = "applying"
    /\ \A o \in Ops : op_status[o] # "moving"
    /\ lock_holder' = "organizer"
    /\ watcher_running' = FALSE
    /\ UNCHANGED <<manifest_status, op_status, disk, db_path, displaced_file, displaced_keep, exdev_staged, watcher_saved, crashes, overwritten>>

BootReconcileRollback(o) ==
    /\ lock_holder = "none"
    /\ manifest_status = "rolling_back"
    /\ op_status[o] = "rolling_back"
    /\ lock_holder' = "organizer"
    /\ watcher_running' = FALSE
    /\ IF disk[SrcPath(o)] = OpBook(o) /\ disk[DstPath(o)] # OpBook(o) /\ (displaced_file[o] = "NONE" \/ (disk[KeepPath(o)] = "NONE" /\ disk[DstPath(o)] = displaced_file[o]))
       THEN /\ op_status' = [op_status EXCEPT ![o] = "reverted"]
            /\ db_path' = IF displaced_file[o] # "NONE"
                          THEN [db_path EXCEPT ![OpBook(o)] = SrcPath(o), ![displaced_file[o]] = DstPath(o)]
                          ELSE [db_path EXCEPT ![OpBook(o)] = SrcPath(o)]
            /\ displaced_file' = [displaced_file EXCEPT ![o] = "NONE"]
            /\ displaced_keep' = [displaced_keep EXCEPT ![o] = "NONE"]
            /\ UNCHANGED <<manifest_status, disk, exdev_staged, watcher_saved, crashes, overwritten>>
       ELSE /\ UNCHANGED <<manifest_status, op_status, disk, db_path, displaced_file, displaced_keep, exdev_staged, watcher_saved, crashes, overwritten>>

BootReconcileResumeRollback ==
    /\ lock_holder = "none"
    /\ manifest_status = "rolling_back"
    /\ \A o \in Ops : op_status[o] # "rolling_back"
    /\ lock_holder' = "organizer"
    /\ watcher_running' = FALSE
    /\ UNCHANGED <<manifest_status, op_status, disk, db_path, displaced_file, displaced_keep, exdev_staged, watcher_saved, crashes, overwritten>>

Next ==
    \/ IngestIdleStep
    \/ StartApply
    \/ \E o \in Ops :
        \/ MarkMoving(o)
        \/ DisplaceDstToKeepFs(o)
        \/ CommitDisplacedDb(o)
        \/ MoveDirect(o)
        \/ ExdevCopyTmp(o)
        \/ ExdevMoveTmpToDst(o)
        \/ ExdevUnlinkSrc(o)
        \/ CommitOpDone(o)
        \/ FailOpSafe(o)
        \/ MarkRollingBack(o)
        \/ MoveBackToSrc(o)
        \/ RestoreDisplacedFromKeep(o)
        \/ CommitOpReverted(o)
        \/ BootReconcileApply(o)
        \/ BootReconcileRollback(o)
    \/ FinishApply
    \/ StartRollback
    \/ FinishRollback
    \/ Crash
    \/ BootReconcileResumeApply
    \/ BootReconcileResumeRollback

Fairness ==
    /\ WF_vars(StartApply)
    /\ WF_vars(FinishApply)
    /\ WF_vars(FinishRollback)
    /\ WF_vars(BootReconcileResumeApply)
    /\ WF_vars(BootReconcileResumeRollback)
    /\ \A o \in Ops :
        /\ WF_vars(MarkMoving(o))
        /\ WF_vars(DisplaceDstToKeepFs(o))
        /\ WF_vars(CommitDisplacedDb(o))
        /\ WF_vars(MoveDirect(o))
        /\ WF_vars(ExdevMoveTmpToDst(o))
        /\ WF_vars(ExdevUnlinkSrc(o))
        /\ WF_vars(CommitOpDone(o))
        /\ WF_vars(MarkRollingBack(o))
        /\ WF_vars(MoveBackToSrc(o))
        /\ WF_vars(RestoreDisplacedFromKeep(o))
        /\ WF_vars(CommitOpReverted(o))
        /\ WF_vars(BootReconcileApply(o))
        /\ WF_vars(BootReconcileRollback(o))

Spec == Init /\ [][Next]_vars /\ Fairness

(* ---- Invariantes de Seguranca ---- *)
NoOverwrite == ~overwritten

NoLostBookFile ==
    \A b \in Books : \E p \in Paths : disk[p] = b

ManifestConsistency ==
    (lock_holder = "none" /\ manifest_status \in {"preview", "applied", "rolled_back", "failed"}) =>
        /\ \A b \in Books : disk[db_path[b]] = b
        /\ (manifest_status = "applied" => \A o \in Ops : op_status[o] \in {"done", "skipped"})
        /\ (manifest_status = "rolled_back" => \A o \in Ops : op_status[o] \in {"reverted", "skipped", "planned", "failed"})
        /\ (manifest_status = "failed" => \E o \in Ops : op_status[o] = "failed")

UniquePaths ==
    /\ \A a, c \in Books : a # c => db_path[a] # db_path[c]
    /\ (lock_holder = "none" /\ manifest_status \in {"preview", "applied", "rolled_back"}) =>
        \A b \in Books : Cardinality({p \in Paths : disk[p] = b}) = 1

WatcherRestored ==
    (lock_holder = "none" /\ manifest_status \in {"applied", "rolled_back", "failed"}) =>
        (watcher_running = watcher_saved)

(* ---- Propriedade Direta sobre Transicoes de Disco e Vivacidade ---- *)
DiskTransitionNoOverwrite ==
    [][\A p \in Paths : (disk[p] # "NONE" /\ disk'[p] # "NONE") => disk'[p] = disk[p]]_vars

EventualBatchCompletion ==
    <>(manifest_status \in {"applied", "rolled_back", "failed"})

=============================================================================
