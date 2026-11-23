# Learnings

Patterns from the frontend split, with the incident that made each one worth
keeping. See the [architecture notes](README.md) and [testing strategy](testing.md).

## 1. Reading the code is not knowing the behaviour

Every function involved here is open source and was read before being
reimplemented. That was not sufficient, six times:

| What was read | What was wrong |
|---|---|
| `Settings::load()`, grepped for `qApp\|QApplication\|QFont` | Zero hits, declared headless-safe. Three GUI dependencies sat one indirection away (`defaultUiFont()` → `App::font()`) |
| `SourceFileModel::addFilesAndTracks()` | Faithfully mirrored — and missed that `Tab` sets `m_firstInputFileName` three lines *after* calling it |
| `setDefaultsColor()` | Plainly says `color_matrix_coefficients`; the fixture was written `colour_` |
| `Track::m_hearingImpairedFlagWasSet` | Read as "was it set". It holds the *container's* value; the emission test is a change detector |
| `enableMuxingTracksByTheseTypes` | Read as a value. It is read with `toList()`, so a single INI entry parses as a string and yields an empty list |
| `MainWindow::get()` usage in the models | Assumed a null return would do, since `connect()` short-circuits. It is also dereferenced for the palette |

Two of these are transcription slips, which no amount of care fully prevents.
The other four are structural, and worth naming:

**Nothing tells you where to stop reading.** The `firstInputFileName` miss is
the clearest case: the model was read correctly and completely, and the bug was
in its caller. Depth of reading does not help when the question is *breadth*.

**Grep cannot establish a closure.** A search for direct references answers
"does this file mention X", not "can this code reach X". For the link question,
`nm`-based symbol closure gave the real answer in minutes, and an actual link
gave the certain one. For call graphs the equivalent is running the thing.

**Names encode intent, not semantics.** `<flag>WasSet` and
`enableMuxingTracksByTheseTypes` both read as exactly what they are not. In
untyped carriers — `QVariantMap` property bags, `QSettings` values — this is not
even a compile error, which is why a fixture using them can be entirely inert
while looking thorough.

## 2. Measure before prioritising

Three times, measurement contradicted a confident plan:

- **Upstream churn.** The initial worry was that refactoring the GUI would make
  rebases painful. Measured: over two years upstream made 60 commits to
  `src/common` and 28 to `src/merge`, but **16** to `gui/merge` and **5** to
  `gui/jobs`. The parts under active development were exactly the parts not
  needing changes. That inverted the risk assessment.
- **Test coverage.** The intent was to keep adding track-property fixtures.
  Measured: `Attachment::buildMkvmergeOptions` had **never executed** and
  `setDefaultsNonRegular` had never run. Attachments — an entire feature — were
  the cheapest large win, and would not have been guessed.
- **Link closure.** The plan's riskiest assumption was that the headless binary
  would not drag in `MainWindow`. Measured with `nm`: 22 objects, 5 stubs, no
  `MainWindow`. That converted the plan's biggest unknown into a footnote before
  any code was written.

The corollary: *estimates about a codebase are worth roughly one measurement
each.* All three measurements took minutes.

## 3. The cheapest ground truth is somebody else's five minutes

The single most valuable verification in this effort was asking the user to open
the GUI, add two files, and save the configuration. That produced a real
`.mtxcfg` to diff against, and immediately exposed a field
(`firstInputFileName`) that static analysis, careful reading and a full corpus
had all missed.

The elaborate version — a headless harness linking the real Qt models — was
worth building, and it now covers far more. But it came *second*, and it was
easier to build knowing what the answer should look like. Reaching for
automation before establishing one known-good data point is the wrong order.

A useful sharpener: the two files were deliberately chosen to be of *different
track types* with *language-bearing names*, so that a single save exercised
identification, the defaults engine, BCP 47 normalisation and type ordering at
once. Ground truth is cheap, but discriminating ground truth still needs design.

## 4. Build the oracle before the product

The plan's original sequence was: refactor, then add a protocol, then build a
front-end. The inversion that worked was to build the headless binary **as a
test oracle first**, and only later as something a front-end talks to.

That paid off in three ways. It made the corpus possible, which made every
subsequent refactor verifiable. It produced value even with no front-end in
existence — `rake tests:corpus` after a rebase is worth having on its own. And
it kept the expensive knowledge in a form that survives abandoning the approach:
if the sidecar were dropped tomorrow, the goldens still specify the behaviour
any reimplementation must reproduce.

## 5. Duplication is safe exactly when drift is detected

The instinct on finding the same logic in two places is to extract a shared
unit. That instinct is wrong when the two places have different owners.

Upstream owns the Qt models; this fork owns the headless mirrors. Extracting a
shared unit would put a call to our code inside a file upstream maintains — a
guaranteed conflict on every future change to it — while the behavioural change
would *still* need porting by hand. Keeping a separate copy gets a clean merge
and the same hand-port.

So the copies stay, deliberately mirror-shaped, each naming the model function
it mirrors, and the price is `tests/corpus/differential.rb`. Duplication is only
dangerous when nothing notices divergence. [Ownership decisions](README.md#ownership-and-shared-policy)

The general form: **before deduplicating, ask who owns each copy.** Shared code
across an ownership boundary is not a simplification.

## 6. A green test is a claim that needs testing

Four of six deliberate sabotages initially passed. Two fixtures tested nothing
at all. One normaliser made a reordering compare equal, so the very regression
it existed to catch could not fail.

None of this was visible from the outside — every one of those runs was green
and the coverage numbers went up. The only thing that surfaced them was
breaking the implementation on purpose and demanding a failure.

See [checks that catch the intended failure](testing.md#check-that-a-failure-would-be-visible).
**coverage says a line ran, not that anything would notice if it changed.**

## 7. Ownership decides what is observable

Deleting the append cascade from `removeFiles()` changed no output whatsoever —
not because the test was weak, but because `m_appendedFiles` is owned by the
parent, so destroying the parent takes the subtree regardless.

That is a genuine finding about the code, and it looks identical to a testing
failure from a green run. The distinction matters: a weak scenario should be
strengthened, whereas unobservable code should be marked as such rather than
credited as verified. Both were happening here and telling them apart required
reasoning about ownership, not more tests.

## 8. Constraints in the build system shape the architecture

`Rakefile:104` places every `.o` next to its source with no per-target object
directory. One line, and it eliminates the entire category of compile-time
seams: no file can be compiled twice with different flags, so `#ifdef HEADLESS`
is not available. Every seam in this design is link-time (omit the object,
supply a stub) or runtime (a flag checked during execution) as a direct result.

Worth checking early. It is the sort of constraint that invalidates an
architecture after it is written, not before.

## 9. Do not infer from side effects when you can call the function

The job queue was briefly, and wrongly, documented as incompatible with the
GUI's.

The reasoning looked sound: point the real GUI at a directory the core had
written, and afterwards its settings contained `jobQueue/order=@Invalid()` — an
empty list, therefore zero jobs loaded, therefore the files were rejected. A
debugger even confirmed `Job::loadJob` was reached four times for two files, so
the failure appeared to be inside the load. That went into a header comment and
a commit message as an established negative result.

It was an artifact of how the process was stopped. `Model::saveJobs()` is
connected to `MainWindow::aboutToClose`, so it runs only on a clean close — and
the GUI had been killed with SIGTERM by a `timeout`. The order key was simply
stale. Nothing had failed.

The clean answer took one step: call `Jobs::Job::loadJob` directly, from the
harness that already links GUI objects. It accepts the files and recovers the
right uuid, status and description. Two more stubs were needed to link
`job.o` — the same technique already used for the models.

Two lessons, and the second is the general one:

- **A negative result deserves the same scrutiny as a positive one.** This one
  was believed because it was *inconvenient*, which felt like evidence of
  honesty. It was not evidence of anything.
- **Observing a side effect is weaker than invoking the code.** The order key
  is three layers away from the question — load, then model state, then a save
  that only happens on one particular exit path. Each layer is a place for an
  unrelated explanation to enter. Calling `loadJob` has none.

It is now a standing check in `differential.rb`: every job file the core writes
is fed to the GUI's own loader, and the recovered status is asserted. Verified
to fail by writing a bogus `jobType`.

## 10. Validate messages at both ends of a process boundary

A renamed field in an encoder reply became a confident false value. A
misspelled request key used to default to stream zero, which could encode the
wrong track and report success. The same pattern made a missing file list
look like a successful no-op. Required fields should fail during decoding,
before a command changes state. Accept extra fields where the protocol
allows future additions.

Give distinct outcomes distinct representations. An encoder can be running
with unknown progress, unavailable on this machine, or unable to start.
Collapsing those into a missing percentage or empty list made the interface
describe the wrong problem.

Share message types when both sides can use them, as the Rust encoder and TUI
do. Across languages, validate each side against the documented contract and
drive the actual client against the real server. Direct RPC tests once spelled
parameters the same way as the server, so they passed while the application's
own request was wrong. [Core contract](protocol.md) · [Testing strategy](testing.md)

When changing a protocol, walk send paths in the transport as well as the
application. Audit requests, replies, notifications, and defaults on both
sides. Shutdown was still sending an undeclared message after the normal
application calls had been typed. Reintroduce a known defect to check that
the test fails at the boundary it claims to cover.

## 11. Process notes

**A 4 MB binary reached a commit.** `git add src/mkvtoolnix-core/` swept in the
built executable. Caught by checking file sizes before pushing anything; fixed
by rewriting two local commits and adding a `.gitignore` entry. Worth a glance
at `git diff --cached --stat` on any directory-wide add.

**Reconfiguring can fail safely.** Re-running `./configure` to enable gtest
failed on Ogg, because `mac-build.sh` exports per-dependency flags a bare
invocation lacks. It left `build-config` untouched — but the backup taken
beforehand is what made that verifiable rather than hoped for.

**Enabling the unit tests proved nothing about this work.** 290 tests pass and
cover `src/common`, `src/merge` and `src/propedit` — none of the code written
here. Establishing a baseline is worthwhile; mistaking it for coverage is not.

## 12. Test which files an operation changes

The mux runner staged its media output. `--redirect-output` could truncate an
existing destination before the publish check. Adding a job under the queue's
writer lock rewrote completed jobs and reset their GUI warning acknowledgements.
Both failures were visible in the files left after the call.

When moving an operation behind a new core, check which files it creates or
changes. Seed existing files with known contents, check that unrelated files
stay byte-identical, and assert what remains on failure. Use the real child
process for option parsing and filename collisions, and a fake when you need
precise timing. [RPC regression tests](../../tests/corpus/rpc.rb)

## 13. Check the media as well as the reported result

An audio tag row disappeared after a language edit. Comparing extracted XML
and remuxing with the language unchanged showed that the only original audio
tag, `DURATION`, had become a generated statistic. Identification excludes
statistics from its editable tag count. A custom audio `COMMENT` survived the
same remux and kept the row visible.

A sparse input produced an audio file whose header spanned nearly the entire
movie. Packet timestamps revealed more than 47 minutes of gaps, and decoding
found a damaged packet. A control input truncated at EOF produced a shorter
file with exit code 0. Compare the metadata, packet coverage and tool outcome
before drawing conclusions from any one of them. [Recovery decision](interrupting-a-mux.md#incomplete-inputs)

## 14. Test the steps that can happen between two successful operations

The scan model originally combined decrementing the worker count and signaling
the waiter. That removed the interval in which shutdown could observe zero
workers while the last worker still needed the session. Modeling the count,
lifetime, and wake-up separately exposed premature exit and a missing-wake
stall. Check that a model's atomic steps correspond to the implementation's
lock boundaries, then replay important schedules against the real core.
[Scan lifecycle model](../../tests/model-checking/README.md)

The Undo tests had a similar gap. Their generator sent a continuation only
after a successful move. A real drag could start with a blocked move and then
absorb an unrelated title edit on its first successful step. Exercise blocked
steps and intervening edits in a gesture, and group only around a move
checkpoint the core has confirmed. [Move checkpoints](protocol.md#files-and-tracks)
