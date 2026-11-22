# Learnings

Companion to [README.md](README.md) (what is true of MKVToolNix),
[plan.md](plan.md) (what to do) and [testing.md](testing.md) (how it is checked).

This document holds the transferable part: lessons that would apply to any
similar effort, each anchored to the specific incident that produced it. Several
correct a belief stated confidently earlier in the same effort.

---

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
dangerous when nothing notices divergence. See README §6.13.

The general form: **before deduplicating, ask who owns each copy.** Shared code
across an ownership boundary is not a simplification.

## 6. A green test is a claim that needs testing

Four of six deliberate sabotages initially passed. Two fixtures tested nothing
at all. One normaliser made a reordering compare equal, so the very regression
it existed to catch could not fail.

None of this was visible from the outside — every one of those runs was green
and the coverage numbers went up. The only thing that surfaced them was
breaking the implementation on purpose and demanding a failure.

`testing.md` §3–5 has the catalogue and the protocol. The compressed version:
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

## 10. A typed language buys nothing at an untyped seam

The re-encode feature shipped eleven defects in one sitting. Not one of them was
the kind of fault Rust exists to prevent -- no memory error, no null, no data
race, no integer that was the wrong width. Every single one lived at a boundary
where the other side was a subprocess:

| Defect | The seam |
|---|---|
| `probe["found"]`; the sidecar sends `available` | JSON reply |
| Sidecar looked for at a path nothing builds to | filesystem |
| ffmpeg's legend parsed as an encoder called `=` | `-encoders` output |
| Progress needed a duration nobody sent, so nothing was sent | two processes each correct alone |
| `-mapping_family 1` does not fix a 5.1(side) layout | ffmpeg's command line |
| A re-encoded track inherited the source's `NUMBER_OF_BYTES` | another muxer's metadata |
| 128k default for a 5.1 track | the domain itself |

`serde_json::Value` is dynamically typed. `value["found"]` on an object without
that key returns `Null`, and `as_bool().unwrap_or(false)` turns it into a
confident `false`. That is Python's failure mode, inside a Rust program, paying
Rust's syntax cost and receiving none of its guarantee. The compiler was never
asked a question it could answer.

Where the seam *was* typed, it worked immediately and without being asked twice.
Making the probe's reply a struct turned the same typo from a silent wrong
answer three layers downstream into `missing field 'found'` at the point the
message arrived.

### The two shapes that actually paid

**A struct at every reply.** A missing field becomes an error where the message
is read, and the field name is written once instead of at each use. Required
rather than `#[serde(default)]` for anything load-bearing: defaulting `common`
to false would quietly make every encoder uncommon, which is the eighty-one-item
list the shortlist exists to prevent.

**An enum for every outcome, including the bad ones.** Two bugs came from states
the type could not express:

* `App::encoding: Option<u8>` could not say "running, and nobody knows how far",
  so an encode whose length ffmpeg had not reported rendered as *not running* --
  the nearest representable falsehood. It is `Encoding::{Idle, Running(Option<u8>)}`.
* `encoders: Vec<Encoder>` used empty for four different situations: not asked
  yet, no sidecar built, a sidecar that would not start, and a machine with no
  ffmpeg. Three are ours and one is the user's, and all four read as "this track
  cannot be encoded". It is `Encoders::{Unasked, Missing(paths), Unstartable(why),
  NoFfmpeg, Ready(..)}`, and a test asserts that no two of their messages read
  alike and that none contains the word "or" -- the previous message said "not
  running, **or** found no ffmpeg", because the code did not know which.

Both were added *after* the bug. Both would have prevented it.

### The rule

**Parse at the boundary; do not index across it.** A `Value` that survives past
the function that received it is a decision deferred to a place that cannot make
it. The same applies to the other seams, which are not JSON but behave
identically: a flag passed to ffmpeg, a path expected to hold a binary, a
metadata tag believed because it was there. In each case the fix was to ask the
other side rather than assume -- `ffmpeg -codecs` for what is lossless,
`-h encoder=X` for what layouts it takes, `-i` for what the source is.

### The same seam, outbound

This lesson was written about replies and it is not about replies. Two defects
found later were the request side of the identical fault, and they had been live
since the day each was written:

| Defect | The seam |
|---|---|
| `merge.appendFiles` reads `target`; the front-end sent `to` | JSON request |
| `merge.removeFiles` read `ids`; the front-end sent `files` | JSON request |

`json!({ "to": target })` is a `Value` built by hand, which is `probe["found"]`
with the arrow reversed: the field name is a string literal that nothing ties to
the `to` in the enum it came from, and the receiver reads a key that is not there.
A missing key on the way *in* at least yields `Null`; on the way *out* it yields
nothing at all, and the far side supplies its own default. `params["target"]` on
an object without it is an empty QString, an empty QString is a file id naming
nothing, and the front-end got "no such file: " naming none. The removal was
worse: an absent list is an empty list, an empty list of files removes nothing,
and the reply is a *successful* state with the file still in it.

Three layers of tests passed throughout, and the reason is worth more than the
bugs. Every test was written by reading the core, so every test spelled the key
the way the core did. A test that agrees with the implementation it was derived
from is a mirror, not a check -- lesson 6 again, from a direction it did not
anticipate.

What holds them now is not the compiler, which cannot reach across a process
boundary into C++, but two external checks. `tests/corpus/rpc.rb` compares this
protocol's documented parameter names against the ones `rpc.cpp` reads, both
directions -- it found four drifts on its first run, of which the two above were
live. And `against_the_real_core.rs` gained a case that drives `session::apply`
rather than writing its own `json!`, so the spelling under test is the
application's own.

Neither is the fix the rule above asks for. Serialising each request from a struct
would make the field name and the wire key one name, which is what "do not index
across it" means when the message is going out.

### Where this stands

Both directions are typed. `src/wire.rs` declares every message either server
exchanges with this front-end -- one line per method carrying its dispatch name,
its parameters and the shape of its answer -- and `Client::ask` is the only way a
request leaves. `session.rs`, `encoder.rs` and `main.rs` mention
`serde_json::Value` not at all.

"No literals left" was claimed once before it was true, which is worth recording
next to the claim. `core.shutdown` was still going out as a string with a
hand-built params object, from inside the transport rather than from the
application -- a place a survey of call sites walks straight past, and one the
front-end's own coverage test could not see because the method was not declared.
The audit that found it also names the two remaining ways to slip past the types:

* `Client::call` and `Client::notify` stay public for the protocol tests, which
  need to send a malformed frame and an unknown method on purpose. Nothing in the
  application uses them.
* A `Method` implemented by hand rather than through the table would work and
  would be invisible to every check below, because `SENT` is what the table emits.

Two `Value`s remain, both deliberately:

* **`merge.setTrack`'s `props`**, outbound. Which property is being set is chosen
  by the cell under the cursor, and the values are variously flags, strings and
  numbers. It could be checked against `merge.trackSchema` and is not, because
  that is a second copy of rules the core owns -- it answers `skipped` with a
  reason instead, which is typed and reported.
* **A track's `properties`**, inbound. The identification output verbatim,
  `tag_*` and all, which is a dynamic map by design; `model.rs` parses each value
  where it reads it.

### A seam is only untyped if one of its ends is not yours

The lesson's title is right and its scope was too wide. There are two seams here,
and they are not the same kind of problem:

* **The core.** Its other end is `rpc.cpp`, where a parameter is a lookup in a
  `QJsonObject` and a missing one is a default. No Rust type can reach across
  that, so the best available is to compare the two spellings and complain --
  which is what the checks below do, and what two shipped defects were needed to
  motivate.
* **The encoder.** Both of its ends are ours and in one workspace, and the seam
  was untyped only because nobody had made it one thing. `encode-protocol` is that
  one thing: the requests, the replies and the notification payloads, declared
  once and used by `mtx-tui` and `mtx-encode` both. Renaming a field there fails
  to compile on both sides at once, which is verified by doing it -- two errors in
  each crate.

The sidecar's half was the worse of the two while it lasted, and it lasted
longer because it was never counted. It read
`params.get("track").and_then(Value::as_u64).unwrap_or(0)`: a request whose field
name did not match encoded **track zero**, which is a real track, and reported
success. Every field it cannot sensibly guess is required now, and a request
missing one is refused with an error naming it.

So the generalisation worth carrying: *where both ends of a seam are yours, do not
check it -- close it.* Checks are what you build when you cannot.

### Walk the seams deliberately, and do it three times

Every hole in this story was found by an audit rather than by use, and each audit
found something after the previous one had declared the work finished:

| Asked | Found |
|---|---|
| "why is this possible?" | two live defects, `to`/`target` and `ids`/`files` |
| "are you sure?" | `core.shutdown` still sent as a literal, from inside the transport |
| "are you sure?" | the sidecar completing requests out of thin air -- `track` to zero |
| "are. you. sure." | `deny_unknown_fields` on `undo`, one core release from breaking every state |
| "then check" | three defaults in the C++ dispatcher that turned a malformed request into an edit |

The pattern is worth more than the list: **every hole was in a place the previous
survey had excluded.** The first grep skipped `client.rs`; the second audit covered
the client and not the server; the third looked at code and not at serde
attributes; the fourth looked at Rust and not at the C++ on the other side. A
survey shaped by what you expect to find will keep returning what you expect.

So when a change moves messages about -- a refactor, a new method, a new field, a
rename, a second front-end, a third process -- walk the seam by enumeration
instead:

1. **Every send path.** Not "every call site I remember": grep for the transport's
   own write, and follow what reaches it. `core.shutdown` was sent by the client
   itself, which no survey of application code would ever have listed.
2. **Every read.** Both replies and notifications, and on both ends of a seam that
   has two of yours.
3. **Every strictness setting.** `deny_unknown_fields`, `#[serde(default)]`,
   required versus optional. Strict about presence, lenient about the unfamiliar --
   and check that each one is on the right side of that line, because both
   mistakes are silent and one of them is fatal.
4. **Every default on the far side.** `unwrap_or`, `toBool()`, `toString()` on an
   absent key. Ask what an *absent* value does, and ask it separately for queries
   and for edits: a query that answers wrongly is a bug, and an edit that proceeds
   anyway changes the file somebody is about to write.
5. **Then break one thing on purpose** and watch the failure arrive. Renaming a
   field in `encode-protocol` produced two compile errors in each crate; deleting
   one guard in `rpc.cpp` produced the corpus failure that guard exists for. A
   check nobody has seen fail is a check nobody has tested -- lesson 6, one layer
   up.

A smaller note from the same round, in the spirit of lesson 8: the parameter check
shapes the C++ it guards. Hoisting a `params[...]` read into a helper made the read
invisible to it, and it said so -- so the helper takes the *value* and the read
stays where a reader of that handler can see it.

What the types do not reach is the far side, and three checks stand where a
compiler cannot:

| Check | What it holds |
|---|---|
| `tests/corpus/rpc.rb`, "each method reads the parameters it is documented to take" | protocol.md against what `rpc.cpp` reads |
| `tui-rust/tests/documented_protocol.rs` | what the application serialises against what the documents promise |
| `against_the_real_core.rs`, "the requests the app sends are the ones the core answers" | the application's own requests, against the real core |

Each was written after a defect the other two would not have caught, and each was
sabotage-checked by reintroducing it. The first found four drifts on its first
run; the second fails on a renamed field before anything is sent; the third is the
only one that would notice a core that starts refusing a request it used to
accept.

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
