# Scan lifecycle model

The model follows scan reservation, worker launch and cleanup, file removal
and Undo, and shutdown in [Session](../../src/mkvtoolnix-core/session.cpp)
and [the RPC worker](../../src/mkvtoolnix-core/rpc.cpp). The default bound is
two file IDs and three worker slots, enough to explore a retry while a
cancelled worker still holds the scan lock.

TLC checks that each file has at most one current reservation, only one worker
holds the scan lock, and an abandoned or superseded scan cannot commit a result.
A result committed before closing a file can remain cached for Undo. Shutdown
uses a separate worker count and waits on a condition variable. The model
checks that no worker can still touch the session at exit and that the wait
eventually ends if reads, notification writes, and worker cleanup can make
progress.

The model abstracts the file read as a success or failure and assumes the
modeled transitions match the locking in the C++ implementation. Mux workers
sharing `m_scanThreads` are included (releasing workers and notifying outside
the scan lock), while detailed mux progress and filesystem behavior are
outside this check.

The [real-core RPC suite](../corpus/rpc.rb) replays two model counterexamples
with a test-only gate. One test closes a file after a successful read and
checks the result cache after Undo. The other requests shutdown after the
measuring flag clears and releases the worker only once shutdown is waiting.
Another test verifies that Undo can schedule a replacement before the cancelled
worker reaches its commit check.
The later retirement and wake-up review exercised its additional schedules
in TLC.

## Run TLC

Use Java 11 or newer and point the shell variable `TLA2TOOLS_JAR` to the absolute
path of [the released TLC jar](https://github.com/tlaplus/tlaplus/releases/tag/v1.7.4).
From the repository root, copy the inputs to a scratch directory for the run.

```sh
model_dir=$(mktemp -d)
cp tests/model-checking/ScanLifecycle.tla tests/model-checking/ScanLifecycle.cfg "$model_dir"
(cd "$model_dir" && java -jar "$TLA2TOOLS_JAR" -workers 2 ScanLifecycle)
```

For the larger run, set `FileCount = 3` in the scratch copy of
`ScanLifecycle.cfg` and keep `WorkerCount = 3`.

To exercise the invariants, generate three variants in that directory.
`SplitFinish` uses a stale eligibility decision and violates `NoLateResult`.
`PrematureShutdown` waits only for pending scans, allowing shutdown with a
worker still cleaning up. `SplitRetirement` drops the lock after decrementing
the worker count, so shutdown can see zero while the last worker still needs to
signal the condition variable. Both shutdown variants violate
`WorkersRetiredAtExit`.

```sh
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
