--------------------------- MODULE ScanLifecycle ---------------------------
\* Historical design-time TLA+ model of the core scan/shutdown protocol.
\* Live concurrency and regression checks live in tests/corpus/rpc.rb and `just tsan`.
EXTENDS Naturals, FiniteSets

CONSTANTS FileCount, WorkerCount, AtomicFinish, WaitForWorkers, AtomicRetire

Files == 1..FileCount
Slots == 1..WorkerCount
Idle == [phase |-> "idle", file |-> 0, abandoned |-> FALSE,
         superseded |-> FALSE, canPublish |-> FALSE]
Pending == {"launching", "queued", "claimed", "walking", "read-ok", "read-failed"}
HoldingScanLock == {"claimed", "walking", "read-ok", "read-failed", "finishing"}

VARIABLES files, workers, cached, stage, lateResult, threadCount, sleeping
vars == <<files, workers, cached, stage, lateResult, threadCount, sleeping>>

Init ==
    /\ files = Files
    /\ workers = [w \in Slots |-> Idle]
    /\ cached = {}
    /\ stage = "running"
    /\ lateResult = FALSE
    /\ threadCount = 0
    /\ sleeping = FALSE

DispatchIdle == \A w \in Slots : workers[w].phase # "launching"
Measuring(f) == {w \in Slots : workers[w].phase \in Pending /\ workers[w].file = f
                              /\ ~workers[w].superseded}
LockHolders == {w \in Slots : workers[w].phase \in HoldingScanLock}
MuxingWorkers == {w \in Slots : workers[w].phase \in {"mux-running", "mux-notifying"}}

Reserve(f, w) ==
    /\ stage = "running"
    /\ DispatchIdle
    /\ f \in files \ cached
    /\ \A old \in Measuring(f) : workers[old].abandoned
    /\ workers[w] = Idle
    /\ workers' = [slot \in Slots |->
         IF slot = w THEN [Idle EXCEPT !.phase = "launching", !.file = f]
         ELSE IF slot \in Measuring(f) THEN [workers[slot] EXCEPT !.superseded = TRUE]
         ELSE workers[slot]]
    /\ threadCount' = threadCount + 1
    /\ UNCHANGED <<files, cached, stage, lateResult, sleeping>>

Launch(w) ==
    /\ workers[w].phase = "launching"
    /\ workers' = [workers EXCEPT ![w].phase = "queued"]
    /\ UNCHANGED <<files, cached, stage, lateResult, threadCount, sleeping>>

LaunchFailure(w) ==
    /\ workers[w].phase = "launching"
    /\ workers' = [workers EXCEPT ![w] = Idle]
    /\ threadCount' = threadCount - 1
    /\ UNCHANGED <<files, cached, stage, lateResult, sleeping>>

StartMux(w) ==
    /\ stage = "running"
    /\ DispatchIdle
    /\ MuxingWorkers = {}
    /\ workers[w] = Idle
    /\ workers' = [workers EXCEPT ![w] = [Idle EXCEPT !.phase = "mux-running"]]
    /\ threadCount' = threadCount + 1
    /\ UNCHANGED <<files, cached, stage, lateResult, sleeping>>

MuxFinishes(w) ==
    /\ workers[w].phase = "mux-running"
    /\ workers' = [workers EXCEPT ![w].phase = "mux-notifying"]
    /\ UNCHANGED <<files, cached, stage, lateResult, threadCount, sleeping>>

MuxNotify(w) ==
    /\ workers[w].phase = "mux-notifying"
    /\ workers' = [workers EXCEPT ![w].phase = "retiring"]
    /\ UNCHANGED <<files, cached, stage, lateResult, threadCount, sleeping>>

\* Closing a file cancels its reservation. Undo reopens the same ID without
\* clearing that worker's cancellation.
Close(f) ==
    /\ stage = "running"
    /\ DispatchIdle
    /\ f \in files
    /\ files' = files \ {f}
    /\ workers' = [w \in Slots |->
         IF w \in Measuring(f) THEN [workers[w] EXCEPT !.abandoned = TRUE] ELSE workers[w]]
    /\ UNCHANGED <<cached, stage, lateResult, threadCount, sleeping>>

Restore(f) ==
    /\ stage = "running"
    /\ DispatchIdle
    /\ f \notin files
    /\ files' = files \cup {f}
    /\ UNCHANGED <<workers, cached, stage, lateResult, threadCount, sleeping>>

AcquireScanLock(w) ==
    /\ workers[w].phase = "queued"
    /\ LockHolders = {}
    /\ workers' = [workers EXCEPT ![w].phase = "claimed"]
    /\ UNCHANGED <<files, cached, stage, lateResult, threadCount, sleeping>>

RegisterScanner(w) ==
    /\ workers[w].phase = "claimed"
    /\ workers' = [workers EXCEPT ![w].phase =
                    IF stage = "stopping" \/ workers[w].abandoned THEN "finishing" ELSE "walking"]
    /\ UNCHANGED <<files, cached, stage, lateResult, threadCount, sleeping>>

ReadEnds(w, ok) ==
    /\ workers[w].phase = "walking"
    /\ workers' = [workers EXCEPT ![w].phase = IF ok THEN "read-ok" ELSE "read-failed",
                                   ![w].canPublish = ok /\ ~workers[w].abandoned]
    /\ UNCHANGED <<files, cached, stage, lateResult, threadCount, sleeping>>

Finish(w) ==
    LET scan == workers[w]
        publish == IF AtomicFinish
                   THEN scan.phase = "read-ok" /\ ~scan.abandoned /\ ~scan.superseded
                   ELSE scan.canPublish
    IN /\ scan.phase \in {"read-ok", "read-failed"}
       /\ cached' = IF publish THEN cached \cup {scan.file} ELSE cached
       /\ lateResult' = (lateResult \/ (publish /\ (scan.abandoned \/ scan.superseded \/ scan.file \notin files)))
       /\ workers' = [workers EXCEPT ![w].phase = "finishing"]
       /\ UNCHANGED <<files, stage, threadCount, sleeping>>

\* The worker releases m_scanMutex before notify, leaving the lock for other workers.
ReleaseScanLock(w) ==
    /\ workers[w].phase = "finishing"
    /\ workers' = [workers EXCEPT ![w].phase = "notifying"]
    /\ UNCHANGED <<files, cached, stage, lateResult, threadCount, sleeping>>

Notify(w) ==
    /\ workers[w].phase = "notifying"
    /\ workers' = [workers EXCEPT ![w].phase = "retiring"]
    /\ UNCHANGED <<files, cached, stage, lateResult, threadCount, sleeping>>

\* scanThreadFinished decrements and signals while holding m_measurementsMutex.
\* The old implementation dropped the lock between these two operations.
Retire(w) ==
    /\ workers[w].phase = "retiring"
    /\ threadCount' = threadCount - 1
    /\ IF AtomicRetire
       THEN /\ workers' = [workers EXCEPT ![w] = Idle]
            /\ sleeping' = FALSE
       ELSE /\ workers' = [workers EXCEPT ![w].phase = "signal-pending"]
            /\ UNCHANGED sleeping
    /\ UNCHANGED <<files, cached, stage, lateResult>>

SignalAfterRetirement(w) ==
    /\ workers[w].phase = "signal-pending"
    /\ workers' = [workers EXCEPT ![w] = Idle]
    /\ sleeping' = FALSE
    /\ UNCHANGED <<files, cached, stage, lateResult, threadCount>>

StartShutdown ==
    /\ stage = "running"
    /\ DispatchIdle
    /\ stage' = "stopping"
    /\ UNCHANGED <<files, workers, cached, lateResult, threadCount, sleeping>>

CanReturn ==
    IF WaitForWorkers THEN threadCount = 0
                      ELSE \A f \in Files : Measuring(f) = {}

WaitForRetirement ==
    /\ stage = "stopping"
    /\ ~sleeping
    /\ ~CanReturn
    /\ sleeping' = TRUE
    /\ UNCHANGED <<files, workers, cached, stage, lateResult, threadCount>>

SpuriousWake ==
    /\ sleeping
    /\ sleeping' = FALSE
    /\ UNCHANGED <<files, workers, cached, stage, lateResult, threadCount>>

ReturnFromShutdown ==
    /\ stage = "stopping"
    /\ ~sleeping
    /\ CanReturn
    /\ stage' = "stopped"
    /\ UNCHANGED <<files, workers, cached, lateResult, threadCount, sleeping>>

WorkerProgress ==
    \E w \in Slots :
        \/ AcquireScanLock(w)
        \/ RegisterScanner(w)
        \/ \E ok \in BOOLEAN : ReadEnds(w, ok)
        \/ Finish(w)
        \/ ReleaseScanLock(w)
        \/ Notify(w)
        \/ Retire(w)
        \/ SignalAfterRetirement(w)
        \/ MuxFinishes(w)
        \/ MuxNotify(w)

Next ==
    \/ \E f \in Files : Close(f) \/ Restore(f) \/ (\E w \in Slots : Reserve(f, w))
    \/ \E w \in Slots : Launch(w) \/ LaunchFailure(w) \/ StartMux(w)
    \/ StartShutdown
    \/ WaitForRetirement
    \/ SpuriousWake
    \/ ReturnFromShutdown
    \/ WorkerProgress
    \/ (stage = "stopped" /\ UNCHANGED vars)

\* Worker progress assumes reads and notification writes eventually return.
\* Spurious wakes can happen, but shutdown cannot depend on them.
Spec == Init /\ [][Next]_vars /\ WF_vars(WorkerProgress) /\ WF_vars(ReturnFromShutdown)

TypeOK ==
    /\ files \subseteq Files
    /\ cached \subseteq Files
    /\ stage \in {"running", "stopping", "stopped"}
    /\ lateResult \in BOOLEAN
    /\ threadCount \in 0..WorkerCount
    /\ sleeping \in BOOLEAN
    /\ workers \in [Slots -> [phase : Pending \cup {"idle", "finishing", "notifying", "retiring", "signal-pending", "mux-running", "mux-notifying"},
                              file : Files \cup {0},
                              abandoned : BOOLEAN, superseded : BOOLEAN, canPublish : BOOLEAN]]

SingleWalk == Cardinality(LockHolders) <= 1
OneReservationPerFile == \A f \in Files : Cardinality(Measuring(f)) <= 1
WorkerCountMatches ==
    threadCount = Cardinality({w \in Slots : workers[w].phase \notin {"idle", "signal-pending"}})
NoLateResult == ~lateResult
WorkersRetiredAtExit == (stage = "stopped") => (\A w \in Slots : workers[w] = Idle)
NoOrphanedWorker == WorkersRetiredAtExit
ShutdownCompletes == (stage = "stopping") ~> (stage = "stopped")
=============================================================================
