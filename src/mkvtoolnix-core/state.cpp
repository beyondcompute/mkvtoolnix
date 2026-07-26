#include "common/common_pch.h"

#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>

#include "common/qt.h"
#include "mkvtoolnix-core/state.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"

namespace mtx::gui::Core {

namespace {

QString
nameForType(Merge::TrackType type) {
  switch (type) {
    case Merge::TrackType::Audio:      return Q("audio");
    case Merge::TrackType::Video:      return Q("video");
    case Merge::TrackType::Subtitles:  return Q("subtitles");
    case Merge::TrackType::Buttons:    return Q("buttons");
    case Merge::TrackType::Chapters:   return Q("chapters");
    case Merge::TrackType::GlobalTags: return Q("global-tags");
    case Merge::TrackType::Tags:       return Q("tags");
    case Merge::TrackType::Attachment: return Q("attachment");
  }

  return Q("unknown");
}

QJsonObject
describeTrack(Merge::Track const &track,
              int index) {
  QJsonObject object;

  object[Q("index")]     = index;
  object[Q("type")]      = nameForType(track.m_type);
  object[Q("codec")]     = track.m_codec;
  object[Q("language")]  = Q(track.m_language.format());
  object[Q("name")]      = track.m_name;
  object[Q("copy")]      = track.m_muxThis;
  object[Q("enabled")]   = track.m_trackEnabledFlag == 1;
  object[Q("default")]   = track.m_defaultTrackFlag;
  object[Q("forced")]    = track.m_forcedTrackFlag == 1;
  object[Q("appended")]  = track.isAppended();

  return object;
}

}

QString
describeState(Merge::MuxConfig const &config) {
  QJsonObject root, global;

  global[Q("destination")] = config.m_destination;
  global[Q("title")]       = config.m_title;
  global[Q("webm")]        = config.m_webmMode;
  global[Q("splitting")]   = config.isSplittingEnabled();
  root[Q("global")]        = global;

  QJsonArray files;

  auto describeFile = [](Merge::SourceFile const &file, bool appended) {
    QJsonObject object;
    object[Q("fileName")] = file.m_fileName;
    object[Q("container")] = file.container();
    object[Q("appended")] = appended;
    return object;
  };

  for (auto const &file : config.m_files) {
    files << describeFile(*file, false);

    // Appended files are not in m_files, so a front-end that only walked that
    // list would not see them at all.
    for (auto const &appended : file->m_appendedFiles)
      files << describeFile(*appended, true);
  }

  root[Q("files")] = files;

  // Tracks in mux order, with appended tracks following the one they attach to
  // — which is the order they will reach mkvmerge, and the only order a
  // front-end has any use for.
  QJsonArray tracks;
  auto index = 0;

  for (auto const &track : config.m_tracks) {
    tracks << describeTrack(*track, index++);

    for (auto const &appended : track->m_appendedTracks)
      tracks << describeTrack(*appended, index++);
  }

  root[Q("tracks")] = tracks;

  return QString::fromUtf8(QJsonDocument{root}.toJson(QJsonDocument::Indented));
}

}
