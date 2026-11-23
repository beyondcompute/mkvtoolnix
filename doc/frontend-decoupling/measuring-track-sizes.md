# Measuring per-track sizes

A file may already contain per-track byte counts in its statistics tags.
When those values are absent, the core can measure the tracks by reading the
file. The [RPC reference](protocol.md#measuring) describes when it scans.

These measurements were taken on an M-series Mac with 24 GB RAM and an
internal SSD. The examples show why the best optimization depends on the
file and on the output the caller actually needs.

## Skip work the caller did not request

A profile of `mkvinfo --track-info` over a 7.6 GB file found 6,206 of 6,836
main-thread samples in Adler-32. Frame checksums were being computed even
though track statistics need frame sizes and timestamps. Computing hashes
only for checksum and summary output cut the cost of a 1.76 GB scan:

| Timing | Before | After |
|---|---:|---:|
| CPU | 5.41 s | 0.92 s |
| Cold wall time | 7.22 s | 2.60 s |
| Warm wall time | 5.9 s | 1.00 s |

The output matched byte for byte. Summary mode needs the hashes even when
an API caller enables summary without enabling checksum output. A later
audit of `2c5809c1a` compared 13 CLI modes, matched 20 hashes against zlib
across both Matroska block types and all four lacing modes, and confirmed
zero frame hashes on track-only scans. The core measured the same tracks
as `mkvinfo --track-info`.

## Reuse counts directly when the process boundary costs more

After removing unnecessary hashing, a 9.64 GB file with few tracks took
23.9 seconds wall time and 4.1 seconds CPU. On a 7.8 GB file with 26 tracks,
the old subprocess took 8.08 seconds wall time and 6.70 seconds CPU to
render and parse 317 MB of text. The file shape determines whether disk
reads or per-element processing dominate.

Using the shared info reader directly gave the core structured counts
and eliminated the text pipe and regex. A 1.36 GB file with three tracks
went from 1.08 seconds and 36 MB of text to 0.80 seconds, with identical
counts. Quiet output still leaves some formatting work in the reader.

Moving a reader into the core means taking responsibility for its
isolation. Diagnostics once corrupted the protocol on stdout, and parallel
scans crashed on shared reader state. Keep diagnostics off the wire,
contain worker failures, and serialize scans unless the reader can
safely run in parallel. The [scan lifecycle model](../../tests/model-checking/README.md)
covers cancellation and shutdown.

## Sampling trade-off

A prototype sampled whole clusters and scaled each track's share by the
known total cluster size. Reading all clusters reproduced exact byte
counts on the tested inputs. With less data, the total stayed useful but
the per-track split was approximate:

| Clusters sampled | Bytes read | Largest track error | Tracks above 5% share |
|---:|---:|---:|---:|
| 10 | ~10 MB | 2.7–4.7% | 2.7–20% |
| 100 | ~90–150 MB | 0.3–0.7% | 0.6–1.4% |
| 1,000 | ~0.8–1.5 GB | 0.02–0.2% | 0.09–0.2% |

With 100 samples, a 14.4 GB file took 2.3 seconds cold versus about
36 seconds for a full scan. Sparse subtitle tracks were often missed or
badly estimated. Finding the clusters can dominate the work too. On
one file, locating 19,259 clusters took 4.04 seconds while sampling took
0.05 seconds.

The project kept exact counts. Sampling would require a separate estimate
in the contract and a way to label uncertainty for tracks with little
data. If revisiting it, measure both the cost of finding the samples and
the errors on small tracks.

The original profiles, detailed sampling table, and experimental notes are
available in Git at
`git show f0c77784e:doc/frontend-decoupling/measuring-track-sizes.md`.
