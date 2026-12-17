#include "common/common_pch.h"

#include <QHash>
#include <QList>

#include <matroska/KaxSemantic.h>
#include <matroska/KaxTrackEntryData.h>
#include <matroska/KaxTracks.h>

#include "common/ebml.h"
#include "common/kax_analyzer.h"
#include "common/qt.h"
#include "mkvtoolnix-core/track_binding.h"
#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"

namespace mtx::gui::Core {

namespace {

struct InspectedTrack {
  uint64_t trackType{};
  QString codecId;
  uint64_t uid{};
};

std::optional<unsigned int>
expectedMatroskaTrackType(Merge::TrackType type) {
  switch (type) {
    case Merge::TrackType::Video:     return track_video;
    case Merge::TrackType::Audio:     return track_audio;
    case Merge::TrackType::Subtitles: return track_subtitle;
    case Merge::TrackType::Buttons:   return track_buttons;
    default:                          return std::nullopt;
  }
}

QString
trackTypeLabel(Merge::TrackType type) {
  switch (type) {
    case Merge::TrackType::Video:     return Q("video");
    case Merge::TrackType::Audio:     return Q("audio");
    case Merge::TrackType::Subtitles: return Q("subtitle");
    case Merge::TrackType::Buttons:   return Q("buttons");
    default:                          return Q("regular");
  }
}

bool
readMatroskaTracks(QString const &fileName,
                   QList<InspectedTrack> &entries,
                   QString &error) {
  entries.clear();
  try {
    auto analyzer = std::make_shared<kax_analyzer_c>(to_utf8(fileName));
    auto ok = analyzer->set_parse_mode(kax_analyzer_c::parse_mode_fast)
                .set_open_mode(libebml::MODE_READ)
                .set_throw_on_error(true)
                .process();
    if (!ok) {
      error = Q("%1 could not be read").arg(fileName);
      return false;
    }

    auto element = analyzer->read_all(EBML_INFO(libmatroska::KaxTracks));
    auto tracks  = dynamic_cast<libmatroska::KaxTracks *>(element.get());
    if (!tracks)
      return true;

    for (auto const &child : *tracks) {
      auto entry = dynamic_cast<libmatroska::KaxTrackEntry *>(child);
      if (!entry)
        continue;

      entries << InspectedTrack{
        find_child_value<libmatroska::KaxTrackType>(*entry, 0u),
        Q(find_child_value<libmatroska::KaxCodecID>(*entry)),
        find_child_value<libmatroska::KaxTrackUID>(*entry, uint64_t{0}),
      };
    }

    return true;
  } catch (std::exception const &ex) {
    error = QString::fromUtf8(ex.what());
    return false;
  } catch (...) {
    error = Q("%1 could not be inspected").arg(fileName);
    return false;
  }
}

bool
verifyAgainstEntries(QString const &fileName,
                     QList<InspectedTrack> const &entries,
                     int64_t trackId,
                     Merge::TrackType expectedType,
                     QString const &expectedCodecId,
                     uint64_t expectedUid,
                     QString &error,
                     QString *actualCodecId = nullptr) {
  if (trackId < 0) {
    error = Q("Invalid %1 track ID %2.").arg(trackTypeLabel(expectedType)).arg(trackId);
    return false;
  }

  if (trackId >= static_cast<int64_t>(entries.size())) {
    error = Q("Track ID %1 no longer exists in %2; reopen the file to refresh its tracks.").arg(trackId).arg(fileName);
    return false;
  }

  auto const &actual = entries.at(static_cast<qsizetype>(trackId));
  auto const wantedType = expectedMatroskaTrackType(expectedType);
  if (wantedType && (actual.trackType != *wantedType)) {
    error = Q("Track ID %1 in %2 is no longer a %3 track; reopen the file to refresh its tracks.")
              .arg(trackId).arg(fileName, trackTypeLabel(expectedType));
    return false;
  }

  if (!expectedCodecId.isEmpty() && (actual.codecId != expectedCodecId)) {
    error = Q("Track ID %1 in %2 no longer matches the expected codec (%3); reopen the file to refresh its tracks.")
              .arg(trackId).arg(fileName, expectedCodecId);
    return false;
  }

  if (expectedUid != 0) {
    if (actual.uid == 0) {
      error = Q("Track ID %1 in %2 no longer has a track UID; reopen the file to refresh its tracks.").arg(trackId).arg(fileName);
      return false;
    }
    if (actual.uid != expectedUid) {
      error = Q("Track ID %1 in %2 changed (track UID mismatch); reopen the file to refresh its tracks.").arg(trackId).arg(fileName);
      return false;
    }
  }

  if (actualCodecId)
    *actualCodecId = actual.codecId;

  return true;
}

} // namespace

QList<ExpectedMatroskaSource>
collectMatroskaConfigBindings(Merge::MuxConfig const &config,
                              QString const &workingDirectory) {
  QList<ExpectedMatroskaSource> sources;
  QHash<QString, qsizetype> indexByPath;

  auto appendFile = [&](Merge::SourceFile const &file) {
    if (file.m_type != mtx::file_type_e::matroska)
      return;

    QList<ExpectedMatroskaTrack> expectedTracks;
    for (auto const &track : file.m_tracks) {
      if (!track->isRegular() || !track->m_muxThis)
        continue;
      expectedTracks << ExpectedMatroskaTrack{
        track->m_id,
        track->m_type,
        track->m_properties.value(Q("codec_id")).toString(),
        track->m_properties.value(Q("uid")).toULongLong(),
      };
    }

    if (expectedTracks.isEmpty())
      return;

    auto const resolved = Merge::resolvePathPreservingLeaf(file.m_fileName, workingDirectory);
    if (auto it = indexByPath.constFind(resolved); it != indexByPath.cend()) {
      sources[*it].tracks += expectedTracks;
      return;
    }

    indexByPath.insert(resolved, sources.size());
    sources << ExpectedMatroskaSource{resolved, std::move(expectedTracks)};
  };

  for (auto const &file : config.m_files) {
    appendFile(*file);
    for (auto const &appended : file->m_appendedFiles)
      appendFile(*appended);
  }

  return sources;
}

bool
verifyMatroskaSources(QList<ExpectedMatroskaSource> const &sources,
                      QString &error) {
  for (auto const &source : sources) {
    QList<InspectedTrack> entries;
    if (!readMatroskaTracks(source.path, entries, error))
      return false;

    for (auto const &track : source.tracks) {
      if (!verifyAgainstEntries(source.path,
                                entries,
                                track.trackId,
                                track.type,
                                track.codecId,
                                track.uid,
                                error))
        return false;
    }
  }

  return true;
}

bool
captureAndVerifyMatroskaConfigBindings(Merge::MuxConfig const &config,
                                       QString const &workingDirectory,
                                       QList<TrackedMatroskaSource> &captured,
                                       QString &error) {
  captured.clear();
  auto sources = collectMatroskaConfigBindings(config, workingDirectory);
  if (sources.isEmpty())
    return true;

  QList<TrackedMatroskaSource> next;
  next.reserve(sources.size());
  // Measure extents before reading KaxTracks so a concurrent replacement between
  // measurement and verification is seen as an extent change before publication.
  for (auto const &source : sources)
    next << TrackedMatroskaSource{source, measureExtent(source.path)};

  if (!verifyMatroskaSources(sources, error))
    return false;

  captured = std::move(next);
  return true;
}

bool
verifyMatroskaTrackBinding(QString const &fileName,
                           int64_t trackId,
                           Merge::TrackType expectedType,
                           QString const &expectedCodecId,
                           uint64_t expectedUid,
                           QString &error,
                           QString *actualCodecId) {
  if (trackId < 0) {
    error = Q("Invalid %1 track ID %2.").arg(trackTypeLabel(expectedType)).arg(trackId);
    return false;
  }

  QList<InspectedTrack> entries;
  if (!readMatroskaTracks(fileName, entries, error))
    return false;

  return verifyAgainstEntries(fileName,
                              entries,
                              trackId,
                              expectedType,
                              expectedCodecId,
                              expectedUid,
                              error,
                              actualCodecId);
}

bool
verifyMatroskaConfigBindings(Merge::MuxConfig const &config,
                             QString const &workingDirectory,
                             QString &error) {
  return verifyMatroskaSources(collectMatroskaConfigBindings(config, workingDirectory), error);
}

}
