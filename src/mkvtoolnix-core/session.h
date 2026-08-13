/*
   mkvtoolnix-core — a merge configuration held open across operations

   The CLI loads a .mtxcfg, does one thing and saves. A front-end driving the
   RPC layer does not: it opens a configuration once and issues many operations
   against it, so the configuration has to live somewhere between requests.
   That is what a Session is.

   It also owns the object naming. The CLI addresses files and tracks
   positionally -- "2" is the third top-level file, "2.1" the second file
   appended to it -- which is fine for a one-shot command and wrong for an
   interactive front-end, because removing a file silently renumbers everything
   after it. A front-end holding "2" across a removal is now pointing at a
   different file and has no way to know.

   So a Session mints stable ids instead: "f3", "t17". They are assigned on
   first sight, survive every structure operation that does not delete the
   object, and are never reused within a session. They are also deliberately
   not the objectID values the .mtxcfg stores, which are raw pointers cast to
   integers (merge/mux_config.cpp:519-521) -- an on-disk detail that would
   become permanent the moment a front-end saw it.
*/

#pragma once

#include <condition_variable>
#include <mutex>
#include <optional>

#include "mkvtoolnix-core/undo.h"

#include "common/common_pch.h"

#include <QHash>
#include <QJsonArray>
#include <QSet>
#include <QString>

#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"

namespace mtx {
class kax_info_c;
}

namespace mtx::gui::Core {

// Mirrors Tab::setDefaultsFromSettingsForAddedFiles() (merge/input.cpp), which
// the GUI runs on freshly identified files before they reach the model.
void applyAddedFileSettings(Merge::SourceFile &file);

// Identifies one file, or returns nothing and leaves a message in `error`.
// Placement into the configuration is deliberately not done here: sequence
// reconstruction compares files against each other, so the whole batch has to
// be identified first -- which is also how the GUI does it,
// Tab::addOrAppendIdentifiedFiles() (merge/input.cpp:1574) taking a vector.
Merge::SourceFilePtr identifyFile(QString const &fileName, QString &error);

// Positional addressing, as the CLI uses it. "N" is the Nth top-level file,
// "N.M" the Mth file appended to it. Appended files are not in
// MuxConfig::m_files, so without the second form they cannot be named at all.
Merge::SourceFile *resolveFileByIndex(Merge::MuxConfig &config, QString const &spec);
Merge::Track      *resolveTrackByIndex(Merge::MuxConfig &config, QString const &spec);

class Session {
public:
  // Held by pointer, not by value. MuxConfig::m_tracks holds raw Track* that
  // point into the files, so a copy has to rebuild them; loadSettings() hands
  // back a shared_ptr already, and taking it whole sidesteps the question.
  Merge::MuxConfigPtr config{std::make_shared<Merge::MuxConfig>()};

  // Re-scan the configuration, minting ids for objects seen for the first time
  // and forgetting ids whose object is gone. Must run after anything that adds
  // or removes files or tracks; the ids of surviving objects do not change.
  void refreshIds();

  QString idFor(Merge::SourceFile const *file) const;
  QString idFor(Merge::Track const *track) const;

  // Nothing here dereferences a remembered pointer: an id that no longer names
  // a live object is not found, rather than found and stale.
  Merge::SourceFile *file(QString const &id) const;
  Merge::Track      *track(QString const &id) const;

  void reset();

  // ---- muxing -------------------------------------------------------------
  //
  // One at a time, off the dispatch thread. A mux is minutes, and a reply that
  // took minutes would stall every other request behind it -- the same reason
  // measuring is a thread, and the same reporting: the state says whether one
  // is running, so a front-end draws from the state rather than remembering
  // what "started" said.
  //
  // Test and set, like beginMeasuring: asking first and setting afterwards
  // leaves room between the two for a second merge.run.
  [[nodiscard]] bool beginMuxing();
  void endMuxing();
  bool muxing() const;

  /// Asks the running mux to stop. mkvmerge is killed: it has no protocol for
  /// being told, which is what the GUI does too.
  void stopMuxing();
  bool stoppingMux() const;

  // ---- undo ---------------------------------------------------------------
  //
  // Beside the configuration rather than inside it: what can be taken back is a
  // fact about this session, not about the mux.
  UndoStack undo;

  // ---- what identification saw --------------------------------------------
  //
  // A file can be replaced or rewritten while it is open, and everything the
  // front-end shows about it -- the track list, the sizes, the durations, the
  // tag counts -- is from the identification done when it was added. Nothing
  // said so.
  //
  // So the length and mtime at that moment are remembered here, and every
  // state compares them against the file as it is now. Both, because two writes
  // inside one second share an mtime.
  //
  // This only reports. Reloading is a separate decision with real consequences
  // -- a re-identify can shift track ids, taking the copy flags, the order and
  // any renames with them -- and belongs wherever that rule is made, not in a
  // detector.
  struct Identified {
    uint64_t size{};
    int64_t modified{};
  };

  std::optional<Identified> identifiedAs(QString const &fileId) const;

  // Embedded global tags are not part of identification's track properties;
  // only their count is. Read their values once when a source receives its
  // session id, then let every state snapshot reuse that result.
  QJsonArray globalTagValues(QString const &fileId) const;
  /// Why a file's global tags could not be read, when they could not be.
  ///
  /// Kept rather than discarded: mkvmerge counts the tags of any container it
  /// understands, while the values are read back with a Matroska parser -- so an
  /// MP4 reports a count and yields no values, and without this the front-end
  /// cannot tell that from a file whose tags are genuinely empty.
  QString globalTagError(QString const &fileId) const;

  // ---- measurements -------------------------------------------------------
  //
  // What a scan of a file found: real per-track byte counts and bitrates, for
  // the files that carry no statistics tags. Kept beside the configuration
  // rather than in it -- they describe the source on disk, not the mux -- and
  // behind a mutex, because a scan runs on its own thread while the dispatch
  // thread is serving other requests.
  struct Measurement {
    uint64_t bytes{};
    uint64_t bitrate{};
    uint64_t blocks{};
  };

  // Keyed by file id and then by Matroska track number, which is what mkvinfo
  // reports and what identification hands back in `properties.number`.
  void recordMeasurements(QString const &fileId, QHash<uint64_t, Measurement> const &measured);
  std::optional<Measurement> measurementFor(QString const &fileId, uint64_t trackNumber) const;

  // Whether this file's numbers are already known, so a second `merge.measure`
  // does not read it again.
  //
  // Safe to key on the id alone because ids come from a counter that never goes
  // back: `refreshIds` mints `f%1` from `m_nextFile++`, and `reset` deliberately
  // leaves the counters alone so an id cannot come to mean a second object even
  // across `merge.new`. Cited rather than asserted, so the next reader checks it
  // in one hop instead of trusting this sentence -- which is how the claim this
  // replaces survived being false.
  //
  // Without it every call re-read every file from the top: the answer is kept
  // here rather than written into the track properties, which is what
  // `merge.measure` looks at to decide, so a finished scan left no trace where
  // the decision was made.
  bool measured(QString const &fileId) const;

  // Which files a scan is running on, right now.
  //
  // Kept here rather than by the front-end, which is where it used to live:
  // the front-end learned it from merge.measure's reply and forgot it on a
  // merge.measured notification, so a dropped notification left a spinner
  // turning forever and the core had to promise to send one even when the scan
  // failed -- a rule kept by hand. Reported in the state instead, so the next
  // state anyone asks for is the correction.
  // Test and set in one step, under the lock: true if this call began the scan,
  // false if one was already running. Asking first and inserting afterwards
  // would leave room between the two for a second `merge.measure` -- and two
  // calls did exactly that, walking every file twice and taking it out of the
  // set when the first of the two finished, so the state said nothing was being
  // scanned while something was.
  [[nodiscard]] bool beginMeasuring(QString const &fileId);
  void endMeasuring(QString const &fileId);
  QStringList measuring() const;

  // Held for the duration of one file's walk.
  //
  // kax_info_c and the libraries under it were written for a program that reads
  // one file and exits -- element names live in a static map filled lazily by
  // whoever asks first -- and four concurrent walks killed the core. A
  // subprocess used to guarantee one walk at a time; in this process it is this
  // lock. Named here rather than left as a static inside the thread body, so
  // that what it protects is written down where the reader is.
  [[nodiscard]] std::unique_lock<std::mutex> lockForScanning();

  // Set once shutdown starts. A thread may already be queued behind the scan
  // lock; checking this after it acquires that lock prevents it from starting a
  // brand-new walk after stopScanning() has aborted the active one.
  bool stoppingScans() const;

  // A running scan, so shutdown can stop it -- and so that closing one file can
  // stop the scan of *that* file without touching another's. Registered by the
  // scan thread for the duration of its walk, with the file it is walking.
  //
  // Returns false when shutdown won the race just before registration, or when
  // the file was closed while this thread was queued behind another's walk.
  // Passing nullptr unregisters the scanner; its return value is not meaningful.
  bool scanningWith(mtx::kax_info_c *scanner, QString const &fileId = {});

  // Whether this file's scan was stopped because the file is no longer in the
  // configuration. Read by the scan thread when its walk ends, so it reports
  // "closed" rather than "could not be read": an aborted walk and a damaged file
  // look identical from the inside.
  bool abandoned(QString const &fileId) const;

  // Stops the scans of files that are no longer in the configuration, and
  // forgets what those scans had already found.
  //
  // Called by refreshIds() rather than by the methods that remove files, because
  // that is the one place every way of losing a file goes through -- and there
  // are several: closing a file takes everything appended to it with it, and
  // opening a saved configuration replaces all of them.
  void stopMeasuringGone();

  // A scan thread's whole life, which is longer than its walk and longer than
  // its file's time in the measuring set.
  //
  // Two different questions, and using one answer for both crashed the core:
  // the set says what a *client* should be told, so a file leaves it before its
  // notification goes out; this counter says whether a *thread* is still
  // touching the session, and it drops only when the thread has nothing left to
  // do. Shutdown waits on this one.
  void scanThreadStarted();
  void scanThreadFinished();

  // Stops any scan and waits for it to leave. Shutdown must do this before the
  // session goes away: the walk touches the session and the process's static
  // state, and returning from serve() while one was running took the whole core
  // down with a segfault -- every time, and only since the walk moved into this
  // process. A subprocess died with its parent; a thread does not.
  void stopScanning();

private:
  // One mutex for both: they are written by the same thread at the same two
  // moments, and a scan that has finished measuring but not yet left the set
  // would be a state a reader could see.
  mutable std::mutex m_measurementsMutex;
  std::mutex m_scanMutex;
  std::condition_variable m_scansFinished;
  mtx::kax_info_c *m_scanner{};
  unsigned int m_scanThreads{};
  bool m_stoppingScans{};
  QString m_scanningFile;
  QHash<QString, QHash<uint64_t, Measurement>> m_measurements;
  QSet<QString> m_measuring;
  // Files whose scan is no longer wanted because the file is gone. A set rather
  // than one id: several can be closed at once, and one of them can be the walk
  // in progress while the others are still queued behind it.
  QSet<QString> m_abandoned;

  // Recorded by refreshIds() the moment a file is first given an id, which is
  // the one place that knows a file is new.
  mutable std::mutex m_muxMutex;
  bool m_muxing{};
  bool m_stoppingMux{};

  QHash<QString, Identified> m_identified;
  QHash<QString, QJsonArray> m_globalTagValues;
  QHash<QString, QString>    m_globalTagErrors;

  QHash<Merge::SourceFile const *, QString> m_fileIds;
  QHash<Merge::Track const *, QString>      m_trackIds;
  QHash<QString, Merge::SourceFile *>       m_filesById;
  QHash<QString, Merge::Track *>            m_tracksById;
  unsigned int                              m_nextFile{}, m_nextTrack{};
};

}
