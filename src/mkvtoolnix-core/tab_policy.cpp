#include "common/common_pch.h"

#include "common/list_utils.h"
#include "common/qt.h"
#include "mkvtoolnix-core/tab_policy.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/settings.h"

#include <array>

namespace mtx::gui::Core {

namespace {

// The single-argument Tab::setTitleMaybe(): first non-empty wins, and only if
// the preference is on and nothing has been set yet.
void
setTitleMaybe(Merge::MuxConfig &config,
              QString const &title) {
  if (   !Util::Settings::get().m_autoSetFileTitle
      || title.isEmpty()
      || !config.m_title.isEmpty())
    return;

  config.m_title = title;
}

}

void
applyTitleFromFiles(Merge::MuxConfig &config,
                    QVector<Merge::SourceFilePtr> const &files) {
  for (auto const &file : files) {
    setTitleMaybe(config, file->m_properties.value(Q("title")).toString());

    if (mtx::file_type_e::ogm != file->m_type)
      continue;

    // OGM carries no container title, so the first named video track stands in.
    for (auto const &track : file->m_tracks)
      if (track->isVideo() && !track->m_name.isEmpty()) {
        setTitleMaybe(config, track->m_name);
        break;
      }
  }
}

bool
ensureAtLeastOneTrackEnabled(Merge::MuxConfig &config) {
  if (!Util::Settings::get().m_mergeEnsureAtLeastOneTrackEnabled)
    return false;

  // Note the braces. The GUI's copy of this declared the array without them,
  // leaving it indeterminate; with a dirtied stack it reads as all-true and the
  // feature silently does nothing. Fixed there too.
  std::array<bool, 3>              hasEnabledTrack{};
  std::array<Merge::Track *, 3>    firstTrack{};

  for (auto const &sourceFile : config.m_files) {
    if (sourceFile->m_appended)
      continue;

    for (auto const &track : sourceFile->m_tracks) {
      if (!mtx::included_in(track->m_type, Merge::TrackType::Video, Merge::TrackType::Audio, Merge::TrackType::Subtitles))
        continue;

      auto idx = track->m_type == Merge::TrackType::Video ? 0
               : track->m_type == Merge::TrackType::Audio ? 1
               :                                            2;

      if (track->m_trackEnabledFlag == 1)
        hasEnabledTrack[idx] = true;

      if (!firstTrack[idx])
        firstTrack[idx] = track.get();
    }
  }

  auto modified = false;

  for (auto idx = 0u; idx < hasEnabledTrack.size(); ++idx)
    if (!hasEnabledTrack[idx] && firstTrack[idx]) {
      firstTrack[idx]->m_trackEnabledFlag = 1;
      modified                            = true;
    }

  return modified;
}

std::optional<QString>
checkMissingAudioTrack(Merge::MuxConfig const &config) {
  auto policy = Util::Settings::get().m_mergeWarnMissingAudioTrack;

  if (policy == Util::Settings::MergeMissingAudioTrackPolicy::Never)
    return {};

  auto haveAudioTrack = false;

  for (auto const &file : config.m_files)
    for (auto const &track : file->m_tracks) {
      if (!track->isAudio())
        continue;

      if (track->m_muxThis)
        return {};

      haveAudioTrack = true;
    }

  if (!haveAudioTrack && (policy == Util::Settings::MergeMissingAudioTrackPolicy::IfAudioTrackPresent))
    return {};

  return Q("%1 %2")
    .arg(QY("With the current multiplex settings the destination file will not contain an audio track."))
    .arg(QY("Do you want to continue?"));
}

bool
setMuxThis(Merge::Track &track,
           bool muxThis) {
  // An appended track can only be included if the track it is appended to is.
  auto effective = muxThis && (!track.m_appendedTo || track.m_appendedTo->m_muxThis);

  if (effective == track.m_muxThis)
    return effective;

  track.m_muxThis = effective;

  // Everything appended to this track follows it.
  for (auto const &appended : track.m_appendedTracks)
    appended->m_muxThis = effective;

  return effective;
}

}
