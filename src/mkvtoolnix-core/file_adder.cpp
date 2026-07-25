#include "common/common_pch.h"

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

void
addFilesAndTracks(Merge::MuxConfig &config,
                  QVector<Merge::SourceFilePtr> const &files) {
  auto sortByType = Util::Settings::get().m_mergeSortFilesTracksByTypeWhenAdding;

  for (auto const &file : files) {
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

}
