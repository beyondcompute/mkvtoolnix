# Scan lifecycle model

The model follows scan reservation, worker launch and cleanup, file removal
and Undo, and shutdown in [Session](../../src/mkvtoolnix-core/session.cpp)
and [the RPC worker](../../src/mkvtoolnix-core/rpc.cpp). The checked model
allows two file IDs and three worker slots so it can explore a retry while a
previous worker is still retiring.

TLC checks that each file has at most one pending scan, only one worker holds
the scan lock, an abandoned scan cannot commit a result, and shutdown returns
only after every scan worker retires. A result committed before closing a file
can remain cached for Undo. Shutdown eventually returns if file reads,
notification writes, and worker cleanup can make progress.

The model abstracts the file read as a success or failure and assumes the
modeled transitions match the locking in the C++ implementation. The mux
worker and filesystem behavior are outside this check.

The [real-core RPC suite](../corpus/rpc.rb) replays both failing schedules
with a test-only gate. One test closes a file after a successful read and
checks the result cache after Undo. The other requests shutdown after the
measuring flag clears and releases the worker only once shutdown is waiting.

## Run TLC

Use Java 11 or newer and point the shell variable `TLA2TOOLS_JAR` to the absolute
path of [the released TLC jar](https://github.com/tlaplus/tlaplus/releases/tag/v1.7.4).
From the repository root, copy the inputs to a scratch directory for the run.

```sh
model_dir=$(mktemp -d)
cp tests/model-checking/ScanLifecycle.tla tests/model-checking/ScanLifecycle.cfg "$model_dir"
(cd "$model_dir" && java -jar "$TLA2TOOLS_JAR" -workers 2 ScanLifecycle)
```

To exercise the invariants, generate two variants in that directory. The
first uses the eligibility decision from before the scan commits. TLC finds
that closing the file between those steps violates `NoLateResult`.
The second waits only for pending scans. TLC finds that a worker can still
be cleaning up when shutdown returns, violating
`WorkersRetiredAtExit`.

```sh
(
  cd "$model_dir" || exit
  sed 's/AtomicFinish = TRUE/AtomicFinish = FALSE/' ScanLifecycle.cfg > SplitFinish.cfg
  sed 's/WaitForWorkers = TRUE/WaitForWorkers = FALSE/' ScanLifecycle.cfg > PrematureShutdown.cfg
  java -jar "$TLA2TOOLS_JAR" -config SplitFinish.cfg ScanLifecycle
  java -jar "$TLA2TOOLS_JAR" -config PrematureShutdown.cfg ScanLifecycle
)
```
