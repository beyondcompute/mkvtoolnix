# Scan lifecycle model (historical design-time model)

> **Historical model:** This TLA+ specification was written at design time to
> check the scan-reservation and shutdown protocol before implementation and is
> kept as an architectural reference. Live concurrency and regression checking
> runs in [tests/corpus/rpc.rb](../corpus/rpc.rb) (`merge.measure` stress &
> schedule tests) and `just tsan`.

The TLA+ model covers scan reservation, worker launch and cleanup, file removal
and Undo, and shutdown in [Session](../../src/mkvtoolnix-core/session.cpp)
and [the RPC worker](../../src/mkvtoolnix-core/rpc.cpp). The default bound is
two file IDs and three worker slots — enough to explore a retry while a
cancelled worker still holds the scan lock.

TLC checks that each file has at most one active reservation, at most one
worker holds the scan lock, and an abandoned or superseded scan cannot commit
a result (while results committed before closing a file remain cached for
Undo). Shutdown tracks a separate active worker count on a condition variable
and verifies that no worker can touch the session at exit and that shutdown
terminates under weak fairness of reads, notification writes, and worker
cleanup.

The model abstracts file reads as success or failure and assumes modeled
transitions match the C++ lock boundaries. Mux workers sharing `m_scanThreads`
are included (releasing workers and notifying outside the scan lock), whereas
detailed mux progress and filesystem behavior are outside scope.

The [real-core RPC suite](../corpus/rpc.rb) replays three model schedules with
a test gate: closing a file after a successful read and checking the Undo cache,
requesting shutdown after `measuring` clears while a worker is still cleaning
up, and scheduling a replacement scan via Undo before a cancelled worker reaches
its commit check.

## Running TLC

Requires Java 11 or newer and `TLA2TOOLS_JAR` pointing to the absolute path of
[the released TLC jar](https://github.com/tlaplus/tlaplus/releases/tag/v1.7.4).

```sh
TLA2TOOLS_JAR=/path/to/tla2tools.jar just tla
```

To test the larger bound (`FileCount = 3`, `WorkerCount = 3`) or verify the
three intentional invariant-violation variants (`SplitFinish` violating
`NoLateResult`, and `PrematureShutdown` / `SplitRetirement` violating
`WorkersRetiredAtExit`), run in a scratch copy:

```sh
model_dir=$(mktemp -d)
cp tests/model-checking/ScanLifecycle.tla tests/model-checking/ScanLifecycle.cfg "$model_dir"
(
  cd "$model_dir" || exit
  sed 's/AtomicFinish = TRUE/AtomicFinish = FALSE/' ScanLifecycle.cfg > SplitFinish.cfg
  sed 's/WaitForWorkers = TRUE/WaitForWorkers = FALSE/' ScanLifecycle.cfg > PrematureShutdown.cfg
  sed 's/AtomicRetire = TRUE/AtomicRetire = FALSE/' ScanLifecycle.cfg > SplitRetirement.cfg
  java -jar "$TLA2TOOLS_JAR" -config SplitFinish.cfg ScanLifecycle
  java -jar "$TLA2TOOLS_JAR" -config PrematureShutdown.cfg ScanLifecycle
  java -jar "$TLA2TOOLS_JAR" -config SplitRetirement.cfg ScanLifecycle
)
```
