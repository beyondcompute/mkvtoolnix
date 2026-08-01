#include "common/common_pch.h"

#include "common/qt.h"
#include "mkvtoolnix-core/session.h"
#include "mkvtoolnix-gui/util/file_identifier.h"
#include "mkvtoolnix-gui/util/settings.h"

namespace mtx::gui::Core {

void
applyAddedFileSettings(Merge::SourceFile &file) {
  auto &cfg = Util::Settings::get();

  for (auto const &track : file.m_tracks) {
    if (cfg.m_disableCompressionForAllTrackTypes)
      track->m_compression = Merge::TrackCompression::None;

    if (cfg.m_disableDefaultTrackForSubtitles && track->isSubtitles())
      track->m_defaultTrackFlag = false;
  }
}

Merge::SourceFilePtr
identifyFile(QString const &fileName,
             QString &error) {
  Util::FileIdentifier identifier{fileName};

  if (!identifier.identify()) {
    error = Q("%1: %2").arg(identifier.errorTitle()).arg(identifier.errorText());
    return {};
  }

  auto sourceFile = identifier.file();

  applyAddedFileSettings(*sourceFile);

  return sourceFile;
}

Merge::SourceFile *
resolveFileByIndex(Merge::MuxConfig &config,
                   QString const &spec) {
  auto parts   = spec.split(Q("."));
  auto fileIdx = parts[0].toInt();

  if ((fileIdx < 0) || (fileIdx >= config.m_files.size()))
    return nullptr;

  auto file = config.m_files.at(fileIdx).get();

  if (parts.size() == 1)
    return file;

  auto appendedIdx = parts[1].toInt();

  return ((appendedIdx >= 0) && (appendedIdx < file->m_appendedFiles.size()))
       ? file->m_appendedFiles.at(appendedIdx).get()
       : nullptr;
}

Merge::Track *
resolveTrackByIndex(Merge::MuxConfig &config,
                    QString const &spec) {
  if (spec == Q("root"))
    return nullptr;

  auto parts    = spec.split(Q("."));
  auto trackIdx = parts[0].toInt();

  if ((trackIdx < 0) || (trackIdx >= config.m_tracks.size()))
    return nullptr;

  auto track = config.m_tracks.at(trackIdx);

  if (parts.size() == 1)
    return track;

  auto appendedIdx = parts[1].toInt();

  return ((appendedIdx >= 0) && (appendedIdx < track->m_appendedTracks.size()))
       ? track->m_appendedTracks.at(appendedIdx)
       : nullptr;
}

void
Session::reset() {
  config = std::make_shared<Merge::MuxConfig>();
  m_fileIds.clear();
  m_trackIds.clear();
  m_filesById.clear();
  m_tracksById.clear();
  // Counters are deliberately not reset: an id must not come to mean a
  // different object within one session, even across merge.new.
}

void
Session::refreshIds() {
  QHash<Merge::SourceFile const *, QString> files;
  QHash<Merge::Track const *, QString>      tracks;

  auto noteTrack = [this, &tracks](Merge::Track *track) {
    auto id = m_trackIds.value(track, {});
    if (id.isEmpty())
      id = Q("t%1").arg(m_nextTrack++);
    tracks[track] = id;
  };

  auto noteFile = [this, &files, &noteTrack](Merge::SourceFile *file) {
    auto id = m_fileIds.value(file, {});
    if (id.isEmpty())
      id = Q("f%1").arg(m_nextFile++);
    files[file] = id;

    for (auto const &track : file->m_tracks)
      noteTrack(track.get());
    for (auto const &track : file->m_attachedFiles)
      noteTrack(track.get());
  };

  for (auto const &file : config->m_files) {
    noteFile(file.get());

    for (auto const &appended : file->m_appendedFiles)
      noteFile(appended.get());
    for (auto const &part : file->m_additionalParts)
      noteFile(part.get());
  }

  // Assigning wholesale rather than erasing entry by entry is what drops the
  // ids of objects that were removed, without ever touching their memory.
  m_fileIds  = files;
  m_trackIds = tracks;

  m_filesById.clear();
  for (auto it = m_fileIds.begin(); it != m_fileIds.end(); ++it)
    m_filesById[it.value()] = const_cast<Merge::SourceFile *>(it.key());

  m_tracksById.clear();
  for (auto it = m_trackIds.begin(); it != m_trackIds.end(); ++it)
    m_tracksById[it.value()] = const_cast<Merge::Track *>(it.key());
}

QString
Session::idFor(Merge::SourceFile const *file)
  const {
  return m_fileIds.value(file, {});
}

QString
Session::idFor(Merge::Track const *track)
  const {
  return m_trackIds.value(track, {});
}

Merge::SourceFile *
Session::file(QString const &id)
  const {
  return m_filesById.value(id, nullptr);
}

Merge::Track *
Session::track(QString const &id)
  const {
  return m_tracksById.value(id, nullptr);
}


void
Session::recordMeasurements(QString const &fileId,
                            QHash<uint64_t, Measurement> const &measured) {
  std::lock_guard<std::mutex> lock{m_measurementsMutex};
  m_measurements[fileId] = measured;
}

void
Session::beginMeasuring(QString const &fileId) {
  std::lock_guard<std::mutex> lock{m_measurementsMutex};
  m_measuring.insert(fileId);
}

void
Session::endMeasuring(QString const &fileId) {
  std::lock_guard<std::mutex> lock{m_measurementsMutex};
  m_measuring.remove(fileId);
}

QStringList
Session::measuring()
  const {
  std::lock_guard<std::mutex> lock{m_measurementsMutex};

  QStringList files{m_measuring.begin(), m_measuring.end()};
  // Sorted, because a set has no order and a front-end diffing two states
  // should not see a change where there is none.
  files.sort();

  return files;
}

std::optional<Session::Measurement>
Session::measurementFor(QString const &fileId,
                        uint64_t trackNumber)
  const {
  std::lock_guard<std::mutex> lock{m_measurementsMutex};

  auto file = m_measurements.constFind(fileId);
  if (file == m_measurements.constEnd())
    return {};

  auto track = file->constFind(trackNumber);
  return track == file->constEnd() ? std::optional<Measurement>{} : *track;
}

}
