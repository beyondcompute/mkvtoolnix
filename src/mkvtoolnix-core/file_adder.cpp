#include "common/common_pch.h"

#include <QDir>
#include <QFileInfo>

#include <algorithm>
#include <limits>
#include <map>
#include <numeric>
#include <tuple>

#include "common/sequenced_file_names.h"
#include "mkvtoolnix-core/file_adder.h"
#include "mkvtoolnix-core/file_remover.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/settings.h"

namespace mtx::gui::Core {

int
insertPriorityForTrack(Merge::Track const &track) {
  return track.isVideo()     ? 0
       : track.isAudio()     ? 1
       : track.isSubtitles() ? 2
       :                       3;
}

int
insertPriorityForSourceFile(Merge::SourceFile const &file) {
  return file.hasVideoTrack()     ? 0
       : file.hasAudioTrack()     ? 1
       : file.hasSubtitlesTrack() ? 2
       :                            3;
}

namespace {

// Both models use the same rule: walk the existing list and insert before the
// first entry with a strictly greater priority; if there is none, append. That
// makes the sort stable — entries of equal priority keep the order they were
// added in — which matters, because track order is user-visible.
template<typename Tlist, typename Telement, typename Tpriority>
void
insertSortedByType(Tlist &list,
                   Telement const &element,
                   Tpriority priority) {
  auto newPriority = priority(*element);

  for (int idx = 0, count = list.size(); idx < count; ++idx)
    if (priority(*list.at(idx)) > newPriority) {
      list.insert(idx, element);
      return;
    }

  list << element;
}

}

// Mirrors TrackModel::appendTracks(). Appended tracks do not join the top-level
// track list; each is attached to a track of the same type in the file being
// appended to, and only non-regular tracks (chapters, tags, attachments) go to
// the top level, because there is nothing type-wise to attach them to.
void
appendTracksTo(Merge::MuxConfig &config,
               Merge::SourceFile *appendToFile,
               QList<Merge::TrackPtr> const &tracks) {
  if (tracks.isEmpty())
    return;

  auto lastTrack = std::accumulate(config.m_tracks.begin(), config.m_tracks.end(), static_cast<Merge::Track *>(nullptr),
                                   [](Merge::Track *accu, Merge::Track *track) { return track->isRegular() ? track : accu; });

  if (!lastTrack)
    return;

  auto offsets = QHash<Merge::TrackType, int>{};

  for (auto const &trackPtr : tracks) {
    auto track = trackPtr.get();

    if (!track->isRegular()) {
      config.m_tracks << track;
      continue;
    }

    track->m_appendedTo = appendToFile->findNthOrLastTrackOfType(track->m_type, offsets[track->m_type]++);

    // No track of that type to attach to: fall back to the last regular track
    // and leave the new one out of the mux, which is what the GUI does.
    if (!track->m_appendedTo) {
      track->m_appendedTo = lastTrack;
      track->m_muxThis    = false;

    } else
      track->m_muxThis    = track->m_appendedTo->m_muxThis;

    track->m_appendedTo->m_appendedTracks << track;
  }
}

namespace {

// Mirrors SourceFileModel::appendFilesAndTracks().
void
appendFile(Merge::MuxConfig &config,
           Merge::SourceFile *appendToFile,
           Merge::SourceFilePtr const &file) {
  file->m_appended   = true;
  file->m_appendedTo = appendToFile;

  appendToFile->m_appendedFiles << file;

  appendTracksTo(config, appendToFile, file->m_tracks);
}

void
addFile(Merge::MuxConfig &config,
        Merge::SourceFilePtr const &file,
        bool sortByType) {
  if (sortByType)
    insertSortedByType(config.m_files, file,
                       [](Merge::SourceFile const &f) { return insertPriorityForSourceFile(f); });
  else
    config.m_files << file;

  for (auto const &track : file->m_tracks) {
    auto rawTrack = track.get();

    if (sortByType)
      insertSortedByType(config.m_tracks, rawTrack,
                         [](Merge::Track const &t) { return insertPriorityForTrack(t); });
    else
      config.m_tracks << rawTrack;
  }
}

}

void
appendFilesTo(Merge::MuxConfig &config,
              Merge::SourceFile *appendTo,
              QVector<Merge::SourceFilePtr> const &files) {
  if (!appendTo || appendTo->isAdditionalPart() || files.isEmpty())
    return;

  auto hasRegularTrack = std::any_of(config.m_tracks.begin(), config.m_tracks.end(),
                                     [](auto const *track) { return track->isRegular(); });
  if (!hasRegularTrack)
    return;

  // Only top-level files can be appended to.
  while (appendTo->m_appendedTo)
    appendTo = appendTo->m_appendedTo;

  for (auto const &file : files)
    appendFile(config, appendTo, file);
}

namespace {

QString
directoryKey(QString const &fileName) {
  auto dir       = QFileInfo{fileName}.absoluteDir();
  auto canonical = dir.canonicalPath();
  auto key       = QDir::cleanPath(canonical.isEmpty() ? dir.absolutePath() : canonical);
#if defined(SYS_APPLE)
  return key.normalized(QString::NormalizationForm_D).toLower();
#elif defined(SYS_WINDOWS)
  return key.toLower();
#else
  return key;
#endif
}

struct SequenceBucketKey {
  QString dirKey;
  int mode{};
  QString prefix;
  QString suffix;

  bool operator<(SequenceBucketKey const &other) const {
    return std::tie(dirKey, mode, prefix, suffix)
         < std::tie(other.dirKey, other.mode, other.prefix, other.suffix);
  }
};

struct InputGroup {
  int slot{};
  QVector<int> memberIndices;
};

}

void
addFilesAndTracks(Merge::MuxConfig &config,
                  QVector<Merge::SourceFilePtr> const &files) {
  auto &cfg                 = Util::Settings::get();
  auto sortByType           = cfg.m_mergeSortFilesTracksByTypeWhenAdding;
  auto reconstructSequences = cfg.m_mergeReconstructSequencesWhenAdding;

  if (!reconstructSequences) {
    for (auto const &file : files)
      addFile(config, file, sortByType);

  } else {
    std::map<SequenceBucketKey, std::map<unsigned int, QVector<int>>> buckets;
    QVector<InputGroup> groups;

    for (int idx = 0, count = files.size(); idx < count; ++idx) {
      auto const &file  = files[idx];
      auto sequenceData = mtx::sequenced_file_names::analyzeFileNameForSequenceData(file->m_fileName);
      if (!sequenceData) {
        groups.push_back({ idx, { idx } });
        continue;
      }

      SequenceBucketKey key{
        directoryKey(file->m_fileName),
        static_cast<int>(sequenceData->mode),
        sequenceData->prefix,
        sequenceData->suffix,
      };
      buckets[key][sequenceData->number].push_back(idx);
    }

    auto flushRun = [&](QVector<QPair<unsigned int, QVector<int>>> const &run) {
      auto unambiguous = (run.size() >= 2)
        && std::all_of(run.begin(), run.end(), [](auto const &entry) { return entry.second.size() == 1; });

      if (unambiguous) {
        InputGroup grouped;
        grouped.slot = std::numeric_limits<int>::max();
        for (auto const &entry : run) {
          auto memberIdx = entry.second.first();
          grouped.slot = std::min(grouped.slot, memberIdx);
          grouped.memberIndices.push_back(memberIdx);
        }
        groups.push_back(std::move(grouped));
        return;
      }

      for (auto const &entry : run)
        for (auto memberIdx : entry.second)
          groups.push_back({ memberIdx, { memberIdx } });
    };

    for (auto const &[key, byNumber] : buckets) {
      Q_UNUSED(key);
      QVector<QPair<unsigned int, QVector<int>>> run;

      for (auto const &[number, indices] : byNumber) {
        if (   !run.isEmpty()
            && (   (run.back().first == std::numeric_limits<unsigned int>::max())
                || (number != (run.back().first + 1)))) {
          flushRun(run);
          run.clear();
        }
        run.push_back({ number, indices });
      }

      if (!run.isEmpty())
        flushRun(run);
    }

    std::sort(groups.begin(), groups.end(), [](InputGroup const &a, InputGroup const &b) {
      return a.slot < b.slot;
    });

    for (auto const &group : groups) {
      auto const &firstFile = files[group.memberIndices.first()];
      addFile(config, firstFile, sortByType);
      auto *parent = firstFile.get();

      for (int pos = 1, n = group.memberIndices.size(); pos < n; ++pos) {
        auto const &nextFile  = files[group.memberIndices[pos]];
        auto hasRegularTrack  = std::any_of(config.m_tracks.begin(), config.m_tracks.end(),
                                            [](auto const *track) { return track->isRegular(); });
        if (hasRegularTrack)
          appendFile(config, parent, nextFile);
        else {
          addFile(config, nextFile, sortByType);
          parent = nextFile.get();
        }
      }
    }
  }

  // Tab::addOrAppendIdentifiedFiles() (merge/input.cpp:1600) sets this once, on
  // the first batch. It feeds the automatic destination name, so a front-end
  // that skips it produces a configuration the GUI would not.
  if (config.m_firstInputFileName.isEmpty())
    config.m_firstInputFileName = config.determineFirstInputFileName(files);
}

namespace {

// The shared pointer that owns this file, wherever it is listed. Holding it
// across the removal below is the whole trick: the configuration lets go, the
// object stays, and it stays *at the same address* -- which is what keeps its id,
// since session.h keys those by address.
Merge::SourceFilePtr
ownerOf(Merge::MuxConfig const &config,
        Merge::SourceFile const *file) {
  auto find = [file](QList<Merge::SourceFilePtr> const &list) -> Merge::SourceFilePtr {
    for (auto const &held : list)
      if (held.get() == file)
        return held;

    return {};
  };

  if (auto held = find(config.m_files); held)
    return held;

  for (auto const &parent : config.m_files) {
    if (auto held = find(parent->m_appendedFiles); held)
      return held;

    if (auto held = find(parent->m_additionalParts); held)
      return held;
  }

  return {};
}

// What removal leaves behind. It takes a file out of its parent's list and its
// tracks out of theirs, but never clears the links pointing back the other way --
// it did not have to, because the object was about to be destroyed. Reusing the
// object means somebody has to, and this is the one place that does.
//
// A field missed here is a pointer from a live file to a relationship that no
// longer exists, which is the failure mode this whole design is trying to avoid.
// The round-trip scenario in tests/corpus/rpc.rb is what catches one: it compares
// a file that has been appended and un-appended against one freshly added.
void
detachLinks(Merge::SourceFile &file) {
  file.m_appended       = false;
  file.m_additionalPart = false;
  file.m_appendedTo     = nullptr;

  for (auto const &track : file.m_tracks) {
    track->m_appendedTo = nullptr;

    // Empty already, because removeTracks() orphans a removed track's children
    // before it goes. Cleared anyway rather than asserted: a stale entry here is
    // a pointer into a track that may since have been destroyed.
    track->m_appendedTracks.clear();
  }
}

// Out of the configuration without letting it die. Empty when the file is not in
// the configuration at all, which a caller that resolved it through the session
// cannot produce.
Merge::SourceFilePtr
takeOut(Merge::MuxConfig &config,
        Merge::SourceFile *file) {
  auto held = ownerOf(config, file);

  if (!held)
    return {};

  removeFiles(config, { file }, FileRemoval::Move);
  detachLinks(*held);

  return held;
}

}

void
unappendFiles(Merge::MuxConfig &config,
              QList<Merge::SourceFile *> const &files) {
  // One at a time, and added back as it comes out so each file preserves its
  // caller order (modulo type-sorting when enabled).
  for (auto const &file : files)
    if (auto held = takeOut(config, file); held)
      addFilesAndTracks(config, { held });
}

void
appendOpenFiles(Merge::MuxConfig &config,
                Merge::SourceFile *appendTo,
                QList<Merge::SourceFile *> const &files) {
  if (!appendTo)
    return;

  QVector<Merge::SourceFilePtr> moved;

  for (auto const &file : files)
    if (auto held = takeOut(config, file); held)
      moved << held;

  appendFilesTo(config, appendTo, moved);
}

}
