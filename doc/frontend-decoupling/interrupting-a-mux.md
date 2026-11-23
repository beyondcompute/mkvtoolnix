# Mux output decisions

## Staging and stopping

mkvmerge can finalize cues and durations when interrupted. Writing directly to
the destination once left a playable fragment where a finished file was
expected. Stopping a mux now discards its staged output.

The staging directory sits beside the destination. A mux can produce several
files, and keeping them on the same filesystem allows publication by rename
without copying the media again. The saved project keeps the requested
destination. Publication checks the whole set and restores previous outputs
if moving the new files fails partway. Abrupt process termination can leave a
staging directory behind.

Pause, if implemented, would keep a process and its open files alive for the
current session. Resuming after exit would require mkvmerge support or a
different workflow.

## Overwriting

Staging hides the final path from mkvmerge's input-protection check. Check the
actual output names at publication, including split files, against sources
and metadata inputs. Qt and the core share that check because either can run
a job created by the other.

The GUI handoff test reproduced a queued job replacing a file created after
enqueueing. A separate test replaced an approved file at the same path.
These cases established why queued overwrite consent belongs to the file
the user approved. See the [queue contract](protocol.md#jobs) for the policy.

## Incomplete inputs

Keep incomplete inputs openable so people can inspect or recover the media
they have. Recovery requires a foreground choice. A 30-second source cut
inside a cluster produced 26.24 seconds with mkvmerge exit code 0. The core
surfaces partial recovery even in that case and discards staged output when
it detects a source change during recovery.
[Core recovery contract](protocol.md#the-configuration)

Judge recovery by packet coverage as well as duration. One sparse input
produced audio spanning 1:47:42 with 47:37 of gaps. Preserving timestamps
kept the surviving packets aligned. An automatic size scan took 26 seconds
on the same input, so it is skipped for known-incomplete sources. Buffered
resync reduced the mux from 24 seconds to about 2.3 seconds in local runs,
with matching packet payloads, timestamps, and resync diagnostics.
