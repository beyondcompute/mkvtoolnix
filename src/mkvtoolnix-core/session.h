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

#include <mutex>
#include <optional>

#include "common/common_pch.h"

#include <QHash>
#include <QSet>
#include <QString>

#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"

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

  // Which files a scan is running on, right now.
  //
  // Kept here rather than by the front-end, which is where it used to live:
  // the front-end learned it from merge.measure's reply and forgot it on a
  // merge.measured notification, so a dropped notification left a spinner
  // turning forever and the core had to promise to send one even when the scan
  // failed -- a rule kept by hand. Reported in the state instead, so the next
  // state anyone asks for is the correction.
  void beginMeasuring(QString const &fileId);
  void endMeasuring(QString const &fileId);
  QStringList measuring() const;

private:
  // One mutex for both: they are written by the same thread at the same two
  // moments, and a scan that has finished measuring but not yet left the set
  // would be a state a reader could see.
  mutable std::mutex m_measurementsMutex;
  QHash<QString, QHash<uint64_t, Measurement>> m_measurements;
  QSet<QString> m_measuring;

  QHash<Merge::SourceFile const *, QString> m_fileIds;
  QHash<Merge::Track const *, QString>      m_trackIds;
  QHash<QString, Merge::SourceFile *>       m_filesById;
  QHash<QString, Merge::Track *>            m_tracksById;
  unsigned int                              m_nextFile{}, m_nextTrack{};
};

}
