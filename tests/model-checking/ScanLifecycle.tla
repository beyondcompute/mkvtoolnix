--------------------------- MODULE ScanLifecycle ---------------------------
EXTENDS Naturals, FiniteSets

CONSTANTS FileCount, WorkerCount, AtomicFinish, WaitForWorkers

Files == 1..FileCount
Slots == 1..WorkerCount
Idle == [phase |-> "idle", file |-> 0, abandoned |-> FALSE, canPublish |-> FALSE]
Pending == {"launching", "queued", "walking", "read-ok", "read-failed"}
HoldingScanLock == {"walking", "read-ok", "read-failed", "finishing"}

VARIABLES files, workers, cached, stage, lateResult
vars == <<files, workers, cached, stage, lateResult>>

Init ==
    /\ files = Files
    /\ workers = [w \in Slots |-> Idle]
    /\ cached = {}
    /\ stage = "running"
    /\ lateResult = FALSE

DispatchIdle == \A w \in Slots : workers[w].phase # "launching"
Measuring(f) == {w \in Slots : workers[w].phase \in Pending /\ workers[w].file = f}
LockHolders == {w \in Slots : workers[w].phase \in HoldingScanLock}

Reserve(f, w) ==
    /\ stage = "running"
    /\ DispatchIdle
    /\ f \in files \ cached
    /\ Measuring(f) = {}
    /\ workers[w] = Idle
    /\ workers' = [workers EXCEPT ![w] = [Idle EXCEPT !.phase = "launching", !.file = f]]
    /\ UNCHANGED <<files, cached, stage, lateResult>>

Launch(w) ==
    /\ workers[w].phase = "launching"
    /\ workers' = [workers EXCEPT ![w].phase = "queued"]
    /\ UNCHANGED <<files, cached, stage, lateResult>>

LaunchFailure(w) ==
    /\ workers[w].phase = "launching"
    /\ workers' = [workers EXCEPT ![w] = Idle]
    /\ UNCHANGED <<files, cached, stage, lateResult>>

\* Closing a file cancels its reservation. Undo reopens the same ID without
\* clearing that worker's cancellation.
Close(f) ==
    /\ stage = "running"
    /\ DispatchIdle
    /\ f \in files
    /\ files' = files \ {f}
    /\ workers' = [w \in Slots |->
         IF w \in Measuring(f) THEN [workers[w] EXCEPT !.abandoned = TRUE] ELSE workers[w]]
    /\ UNCHANGED <<cached, stage, lateResult>>

Restore(f) ==
    /\ stage = "running"
    /\ DispatchIdle
    /\ f \notin files
    /\ files' = files \cup {f}
    /\ UNCHANGED <<workers, cached, stage, lateResult>>

AcquireScanLock(w) ==
    /\ workers[w].phase = "queued"
    /\ LockHolders = {}
    /\ workers' = [workers EXCEPT ![w].phase =
                    IF stage = "stopping" \/ workers[w].abandoned THEN "finishing" ELSE "walking"]
    /\ UNCHANGED <<files, cached, stage, lateResult>>

ReadEnds(w, ok) ==
    /\ workers[w].phase = "walking"
    /\ workers' = [workers EXCEPT ![w].phase = IF ok THEN "read-ok" ELSE "read-failed",
                                   ![w].canPublish = ok /\ ~workers[w].abandoned]
    /\ UNCHANGED <<files, cached, stage, lateResult>>

Finish(w) ==
    LET scan == workers[w]
        publish == IF AtomicFinish
                   THEN scan.phase = "read-ok" /\ ~scan.abandoned
                   ELSE scan.canPublish
    IN /\ scan.phase \in {"read-ok", "read-failed"}
       /\ cached' = IF publish THEN cached \cup {scan.file} ELSE cached
       /\ lateResult' = (lateResult \/ (publish /\ (scan.abandoned \/ scan.file \notin files)))
       /\ workers' = [workers EXCEPT ![w].phase = "finishing"]
       /\ UNCHANGED <<files, stage>>

\* The worker can still touch the session after releasing its file reservation.
ReleaseScanLock(w) ==
    /\ workers[w].phase = "finishing"
    /\ workers' = [workers EXCEPT ![w].phase = "retiring"]
    /\ UNCHANGED <<files, cached, stage, lateResult>>

Retire(w) ==
    /\ workers[w].phase = "retiring"
    /\ workers' = [workers EXCEPT ![w] = Idle]
    /\ UNCHANGED <<files, cached, stage, lateResult>>

StartShutdown ==
    /\ stage = "running"
    /\ DispatchIdle
    /\ stage' = "stopping"
    /\ UNCHANGED <<files, workers, cached, lateResult>>

ReturnFromShutdown ==
    /\ stage = "stopping"
    /\ IF WaitForWorkers THEN \A w \in Slots : workers[w] = Idle
                        ELSE \A f \in Files : Measuring(f) = {}
    /\ stage' = "stopped"
    /\ UNCHANGED <<files, workers, cached, lateResult>>

Drain ==
    \/ \E w \in Slots :
         \/ AcquireScanLock(w)
         \/ \E ok \in BOOLEAN : ReadEnds(w, ok)
         \/ Finish(w)
         \/ ReleaseScanLock(w)
         \/ Retire(w)
    \/ ReturnFromShutdown

Next ==
    \/ \E f \in Files : Close(f) \/ Restore(f) \/ (\E w \in Slots : Reserve(f, w))
    \/ \E w \in Slots : Launch(w) \/ LaunchFailure(w)
    \/ StartShutdown
    \/ Drain
    \/ (stage = "stopped" /\ UNCHANGED vars)

\* Reads, notification writes and worker cleanup eventually make progress.
Spec == Init /\ [][Next]_vars /\ WF_vars(Drain)

TypeOK ==
    /\ files \subseteq Files
    /\ cached \subseteq Files
    /\ stage \in {"running", "stopping", "stopped"}
    /\ lateResult \in BOOLEAN
    /\ workers \in [Slots -> [phase : Pending \cup {"idle", "finishing", "retiring"},
                              file : Files \cup {0},
                              abandoned : BOOLEAN, canPublish : BOOLEAN]]

SingleWalk == Cardinality(LockHolders) <= 1
OneReservationPerFile == \A f \in Files : Cardinality(Measuring(f)) <= 1
NoLateResult == ~lateResult
WorkersRetiredAtExit == (stage = "stopped") => (\A w \in Slots : workers[w] = Idle)
ShutdownCompletes == (stage = "stopping") ~> (stage = "stopped")
=============================================================================
