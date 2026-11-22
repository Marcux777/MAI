------------------------------ MODULE TaskQueue ------------------------------
(*
  Modelo formal F1 da fila de tarefas persistente (REQ10).
  Cobre:
  - Lock exclusivo de instancia (flock: owner_proc \in Procs \cup {"none"})
  - Estados de tarefa ("pending", "running", "done", "failed")
  - Contador attempts limitado a MAX_ATTEMPTS
  - Reivindicacao atomica condicional (UPDATE ... WHERE status='pending')
  - Crash do processo dono e boot_recover (running -> pending se attempts < MAX_ATTEMPTS, senao failed)
*)
EXTENDS Naturals

CONSTANTS
    NumTasks,
    MAX_ATTEMPTS,
    MaxCrashes

ASSUME NumTasks \in Nat /\ NumTasks > 0
ASSUME MAX_ATTEMPTS \in Nat /\ MAX_ATTEMPTS > 0
ASSUME MaxCrashes \in Nat

Tasks == 1..NumTasks
Workers == {"w1", "w2"}
Procs == {"p1", "p2"}

VARIABLES
    task_status,
    attempts,
    owner_proc,
    boot_recovered,
    worker_task,
    crashes,
    double_claimed

vars == <<task_status, attempts, owner_proc, boot_recovered, worker_task, crashes, double_claimed>>

TaskStates == {"pending", "running", "done", "failed"}

TypeOK ==
    /\ task_status \in [Tasks -> TaskStates]
    /\ attempts \in [Tasks -> Nat]
    /\ owner_proc \in Procs \cup {"none"}
    /\ boot_recovered \in BOOLEAN
    /\ worker_task \in [Workers -> Tasks \cup {0}]
    /\ crashes \in 0..MaxCrashes
    /\ double_claimed \in BOOLEAN

Init ==
    /\ task_status = [t \in Tasks |-> "pending"]
    /\ attempts = [t \in Tasks |-> 0]
    /\ owner_proc = "none"
    /\ boot_recovered = FALSE
    /\ worker_task = [w \in Workers |-> 0]
    /\ crashes = 0
    /\ double_claimed = FALSE

(* Apenas o processo que obtiver flock exclusivo se torna dono da fila *)
AcquireLock(p) ==
    /\ owner_proc = "none"
    /\ owner_proc' = p
    /\ boot_recovered' = FALSE
    /\ UNCHANGED <<task_status, attempts, worker_task, crashes, double_claimed>>

(* Recuperacao atomica no boot antes de iniciar workers *)
BootRecover ==
    /\ owner_proc # "none"
    /\ ~boot_recovered
    /\ task_status' = [t \in Tasks |->
        IF task_status[t] = "running"
        THEN IF attempts[t] < MAX_ATTEMPTS THEN "pending" ELSE "failed"
        ELSE task_status[t]]
    /\ attempts' = [t \in Tasks |->
        IF task_status[t] = "running" /\ attempts[t] < MAX_ATTEMPTS
        THEN attempts[t] + 1
        ELSE attempts[t]]
    /\ boot_recovered' = TRUE
    /\ UNCHANGED <<owner_proc, worker_task, crashes, double_claimed>>

(* Reivindicacao atomica condicional: WHERE status = 'pending' *)
ClaimTask(w, t) ==
    /\ owner_proc # "none"
    /\ boot_recovered
    /\ worker_task[w] = 0
    /\ task_status[t] = "pending"
    /\ task_status' = [task_status EXCEPT ![t] = "running"]
    /\ worker_task' = [worker_task EXCEPT ![w] = t]
    /\ UNCHANGED <<attempts, owner_proc, boot_recovered, crashes, double_claimed>>

CompleteTaskDone(w) ==
    /\ owner_proc # "none"
    /\ boot_recovered
    /\ worker_task[w] # 0
    /\ LET t == worker_task[w] IN
       /\ task_status[t] = "running"
       /\ task_status' = [task_status EXCEPT ![t] = "done"]
       /\ worker_task' = [worker_task EXCEPT ![w] = 0]
       /\ UNCHANGED <<attempts, owner_proc, boot_recovered, crashes, double_claimed>>

CompleteTaskFail(w) ==
    /\ owner_proc # "none"
    /\ boot_recovered
    /\ worker_task[w] # 0
    /\ LET t == worker_task[w] IN
       /\ task_status[t] = "running"
       /\ task_status' = [task_status EXCEPT ![t] = "failed"]
       /\ worker_task' = [worker_task EXCEPT ![w] = 0]
       /\ UNCHANGED <<attempts, owner_proc, boot_recovered, crashes, double_claimed>>

(* Crash (SIGKILL/SIGTERM) libera flock no SO; tarefas running ficam orfas ate proximo BootRecover *)
CrashOwner ==
    /\ owner_proc # "none"
    /\ crashes < MaxCrashes
    /\ \E t \in Tasks : task_status[t] \in {"pending", "running"}
    /\ crashes' = crashes + 1
    /\ owner_proc' = "none"
    /\ boot_recovered' = FALSE
    /\ worker_task' = [w \in Workers |-> 0]
    /\ UNCHANGED <<task_status, attempts, double_claimed>>

TerminalIdle ==
    /\ \A t \in Tasks : task_status[t] \in {"done", "failed"}
    /\ UNCHANGED vars

Next ==
    \/ \E p \in Procs : AcquireLock(p)
    \/ BootRecover
    \/ \E w \in Workers, t \in Tasks : ClaimTask(w, t)
    \/ \E w \in Workers : CompleteTaskDone(w) \/ CompleteTaskFail(w)
    \/ CrashOwner
    \/ TerminalIdle

Fairness ==
    /\ WF_vars(\E p \in Procs : AcquireLock(p))
    /\ WF_vars(BootRecover)
    /\ \A w \in Workers :
        /\ WF_vars(\E t \in Tasks : ClaimTask(w, t))
        /\ WF_vars(CompleteTaskDone(w))

Spec == Init /\ [][Next]_vars /\ Fairness

(* ---- Invariantes de Seguranca ---- *)
NoDoubleClaim ==
    /\ ~double_claimed
    /\ \A w1, w2 \in Workers : w1 # w2 => (worker_task[w1] = 0 \/ worker_task[w1] # worker_task[w2])
    /\ \A w \in Workers : worker_task[w] # 0 => task_status[worker_task[w]] = "running"

BoundedAttempts ==
    \A t \in Tasks : attempts[t] <= MAX_ATTEMPTS

BootRecoverySafety ==
    (owner_proc # "none" /\ boot_recovered) =>
        \A t \in Tasks : task_status[t] = "running" => \E w \in Workers : worker_task[w] = t

(* ---- Estabilidade Terminal e Vivacidade ---- *)
TerminalStability ==
    [][\A t \in Tasks : task_status[t] \in {"done", "failed"} => task_status'[t] = task_status[t]]_vars

EventuallyAllTerminal ==
    <>(\A t \in Tasks : task_status[t] \in {"done", "failed"})

=============================================================================
