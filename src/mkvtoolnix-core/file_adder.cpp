#include "common/common_pch.h"

#include <numeric>

#include "common/sequenced_file_names.h"
#include "common/sorting.h"
#include "mkvtoolnix-core/file_adder.h"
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
  if (!appendTo || files.isEmpty())
    return;

  // Only top-level files can be appended to.
  while (appendTo->m_appendedTo)
    appendTo = appendTo->m_appendedTo;

  for (auto const &file : files)
    appendFile(config, appendTo, file);
}

void
addFilesAndTracks(Merge::MuxConfig &config,
                  QVector<Merge::SourceFilePtr> const &files) {
  auto &cfg                 = Util::Settings::get();
  auto sortByType           = cfg.m_mergeSortFilesTracksByTypeWhenAdding;
  auto reconstructSequences = cfg.m_mergeReconstructSequencesWhenAdding;
  auto filesToProcess       = files;

  // Sequence detection compares each file with the one before it, so the batch
  // has to be in natural order first: "file.9" must precede "file.10".
  if (reconstructSequences)
    mtx::sort::by(filesToProcess.begin(), filesToProcess.end(),
                  [](Merge::SourceFilePtr const &file) { return mtx::sort::natural_string_c<QString>{file->m_fileName}; });

  std::optional<mtx::sequenced_file_names::SequencedFileNameData> previousSequenceData;
  Merge::SourceFile *previouslyAdded{};

  for (auto const &file : filesToProcess) {
    auto sequenceData = mtx::sequenced_file_names::analyzeFileNameForSequenceData(file->m_fileName);

    if (   reconstructSequences
        && previousSequenceData
        && previouslyAdded
        && sequenceData
        && sequenceData->follows(*previousSequenceData)) {
      appendFile(config, previouslyAdded, file);
      previousSequenceData = sequenceData;

      continue;
    }

    addFile(config, file, sortByType);

    previouslyAdded      = file.get();
    previousSequenceData = sequenceData;
  }

  // Tab::addOrAppendIdentifiedFiles() (merge/input.cpp:1600) sets this once, on
  // the first batch. It feeds the automatic destination name, so a front-end
  // that skips it produces a configuration the GUI would not.
  if (config.m_firstInputFileName.isEmpty())
    config.m_firstInputFileName = config.determineFirstInputFileName(files);
}

}
