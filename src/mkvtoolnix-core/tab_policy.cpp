#include "common/common_pch.h"

#include "common/qt.h"
#include "mkvtoolnix-core/tab_policy.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/settings.h"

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
