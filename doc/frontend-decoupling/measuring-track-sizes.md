# Measuring per-track sizes: what it costs, and what it could cost

Research notes behind `merge.measure`. Companion to [README.md](README.md) (what is
true of MKVToolNix) and [learnings.md](learnings.md) (the transferable lessons).

A file carries per-track byte counts only if whoever muxed it wrote statistics tags.
mkvmerge writes them into everything it produces; ffmpeg and most web encoders do not.
For the rest, the number has to be arrived at by reading the file, and `merge.measure`
does that by running `mkvinfo --track-info` in a detached thread.

The question this document answers is how expensive that has to be. Measurements are
from an M-series Mac, 24 GB RAM, files on an internal SSD.

---

## 1. Ninety-one percent of it was a checksum nobody asked for

A `sample(1)` profile of `mkvinfo --track-info` over a 7.6 GB file put **6206 of 6836
main-thread samples inside `adler32_c::add_impl`** — 91% of the process, hashing every
byte of every frame.

`post_block` and `post_simple_block` computed the Adler-32 unconditionally and then
consulted `m_calc_checksums` only to decide whether to *print* it. `--track-info` never
asks for a checksum, so the entire cost was thrown away.

Fixed in `mkvinfo: do not checksum frames nobody asked to checksum`. On a 1.76 GB file:

| | before | after |
|---|---|---|
| processor time | 5.41 s | 0.92 s |
| wall time, cold cache | 7.22 s | 2.60 s |
| wall time, warm cache | 5.9 s | 1.00 s |

Output byte-identical (`cmp`). The gate is `m_calc_checksums || m_show_summary`, not
just the former: `show_frame_summary` reads `m_frame_adlers`, and while `--summary` sets
both flags, a library embedder can set summary mode alone.

**The lesson generalises past this function.** The cost was not in the algorithm, the
container parsing, or the I/O — the three places anyone would look. It was work being
done for an output mode that was not enabled, which is invisible to reading and obvious
to a profiler. Ten minutes of `sample` beat any amount of studying `kax_info.cpp`.

## 2. What the remaining time is, and it is not one thing

After the fix the profile splits by file shape, and the two halves want opposite fixes.

**Few tracks, large frames — bound by the disk.** A 9.64 GB file, cold: 23.9 s wall for
4.1 s of processor time. Twenty seconds of pure read wait at ~430 MB/s. No amount of
CPU work matters here; only reading fewer bytes would.

**Many tracks, small frames — bound by text generation.** A 7.8 GB file with 26 tracks
(H.264, nine audio, many subtitle): 8.08 s wall for **6.70 s of processor time**. The
profile has no single hot spot; it is `ui_show_element` at 1477 of 3420 main-thread
samples (43%), spread across `fmt::format`, `mm_io_c::puts`, `malloc`, and — worth
naming — `libintl_dcigettext` calling `getenv` on every translated string, with
`__findenv_locked` alone at 616 samples.

That work exists to produce **317 MB of text** for that one file, which the core then
throws away: `parseTrackStatistics` in `rpc.cpp` runs one regex over the whole thing and
keeps eleven numbers per track.

So the honest description of `merge.measure` today is: it spawns a process to render a
third of a gigabyte of human-readable prose in order to parse a few hundred integers
back out of it.

## 3. Doing it in-process

The obvious repair is not a faster mkvinfo but no mkvinfo. Walking clusters and
accumulating `tinfo.m_size` per track is a small amount of code that already exists in
`kax_info.cpp`; what makes it expensive is that every element it visits is also
formatted, translated and written out.

`kax_info_c` can already suppress that — `m_show_summary` short-circuits
`ui_show_element` — but not in a combination that yields track statistics with no
output. A `set_quiet()` that keeps the accounting and skips every `puts` would remove
the 43%, the subprocess, the 317 MB, and the regex, and would let the result be
`Session::Measurement` objects directly instead of captured stdout.

This has not been done. It is the recommended next step if measuring is ever felt to be
slow again, and it is worth noting that it is a pure subtraction — no new parser, no new
accuracy question.

## 4. Sampling: measured, and deliberately not adopted

The alternative to reading faster is reading less. Investigated properly, with numbers,
and then declined; recorded here so it does not get re-derived from scratch.

**The method.** Walk the level-1 elements by seeking — reading only the id and size of
each, never a payload — to get the exact offset and size of every cluster. Fully read
*K* clusters spread across the file, accumulate payload bytes per track, and scale each
track's share by the exactly-known total cluster size. Because the estimate is a share
of an exact total, the per-track numbers always sum to the right figure; only the split
between them is estimated.

A prototype (Python, ~150 lines, in the session scratchpad rather than the tree)
reproduced `mkvinfo --track-info`'s per-track byte counts **exactly, on every track of
every file tried**, when run over all clusters — so the errors below are sampling error
alone, not parser error.

**Accuracy against the exact counts**, two files (1.9 GB / 11 tracks, 15.5 GB / 4 tracks):

| K | bytes read | biggest track | tracks >5% share | tracks <1% share |
|---|---|---|---|---|
| 10 | ~10 MB | 2.7–4.7% | 2.7–20% | meaningless |
| 30 | ~30 MB | 1.2–1.8% | 1.4–5.3% | meaningless |
| **100** | ~90–150 MB | **0.3–0.7%** | **0.6–1.4%** | meaningless |
| 300 | ~250–450 MB | 0.1–0.5% | 0.4–0.5% | still bad |
| 1000 | ~0.8–1.5 GB | 0.02–0.2% | 0.09–0.2% | ~1–4% |

Cold wall-clock at K=100: a 14.4 GB file in **2.3 s** against ~36 s for a full scan; a
7.05 GB file in **4.1 s** against ~18 s.

**What the numbers say.**

- 99% on video and audio is cheap and reliable. K=100 costs ~1% of the file.
- **Subtitles cannot be sampled at all.** They are sparse and bursty, so a hundred
  clusters either miss a track entirely or land on a dialogue-heavy stretch; errors run
  past 100%. Their true sizes are tens of kilobytes in a multi-gigabyte file, so the
  answer is to report them as negligible rather than to sample harder — the residual
  trick does not help either, since the video track's 0.3% absolute error is three
  orders of magnitude larger than a whole subtitle track.
- Uniform stride slightly beat stratified-random. No randomisation needed.
- **The cluster walk, not the sampling, becomes the cost.** On a 19,259-cluster file the
  walk took 4.04 s cold (~0.21 ms per seek) while the sampling took 0.05 s. Eliminating
  it is possible — SeekHead locates the non-cluster level-1 elements in O(1), giving the
  cluster region's size without visiting each cluster, and Cues gives cluster offsets to
  sample at directly. That is the difference between ~4× and ~90×.

**Why it was not adopted.** After §1 the scan is fast enough that trading exactness for
speed buys little, and it would buy it at a real price: two numbers in the codebase
meaning "size", a front-end obliged to mark some of them approximate, and subtitle rows
that must say nothing. §3 is strictly better — it is faster *and* exact.

**If it is ever built, it belongs in the core, not in Rust.** Not for tidiness: the TUI's
governing rule is that no merge logic exists in the front-end, because a second
implementation drifts silently and only the C++ side has a corpus to defend it. "How
many bytes does this track occupy" is exactly such a rule. Behind `merge.measure` the
front-end needs no change at all, and every other front-end gets it for free.

## 5. Adler-32 itself is slow, separately

`adler32_c::add_impl` is a byte-at-a-time loop with two `%` operations per byte. The
standard deferred-modulo form (zlib's) runs 5552 bytes between reductions and is
typically an order of magnitude faster.

This no longer affects `--track-info`, but it is the whole cost of `--checksums`,
`--summary` and `--check-mode`. Untouched here; noted so the next person profiling those
does not rediscover it.
