#include "common/common_pch.h"

#include "common/kax_info.h"

#include <QDir>

#include "common/qt.h"
#include "mkvtoolnix-core/file_extent.h"
#include "mkvtoolnix-core/metadata_files.h"
#include "mkvtoolnix-core/session.h"
#include "mkvtoolnix-core/tags.h"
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
  auto parts = spec.split(Q("."));
  if (parts.isEmpty() || (parts.size() > 2))
    return nullptr;

  bool ok{};
  auto fileIdx = parts[0].toInt(&ok);

  if (!ok || (fileIdx < 0) || (fileIdx >= config.m_files.size()))
    return nullptr;

  auto file = config.m_files.at(fileIdx).get();

  if (parts.size() == 1)
    return file;

  auto appendedIdx = parts[1].toInt(&ok);

  return (ok && (appendedIdx >= 0) && (appendedIdx < file->m_appendedFiles.size()))
       ? file->m_appendedFiles.at(appendedIdx).get()
       : nullptr;
}

Merge::Track *
resolveTrackByIndex(Merge::MuxConfig &config,
                    QString const &spec) {
  if (spec == Q("root"))
    return nullptr;

  auto parts = spec.split(Q("."));
  if (parts.isEmpty() || (parts.size() > 2))
    return nullptr;

  bool ok{};
  auto trackIdx = parts[0].toInt(&ok);

  if (!ok || (trackIdx < 0) || (trackIdx >= config.m_tracks.size()))
    return nullptr;

  auto track = config.m_tracks.at(trackIdx);

  if (parts.size() == 1)
    return track;

  auto appendedIdx = parts[1].toInt(&ok);

  return (ok && (appendedIdx >= 0) && (appendedIdx < track->m_appendedTracks.size()))
       ? track->m_appendedTracks.at(appendedIdx)
       : nullptr;
}

void
Session::pruneDeadIds() {
  QSet<Merge::SourceFile const *> liveFiles;
  QSet<Merge::Track const *>      liveTracks;

  auto collectFile = [&liveFiles, &liveTracks](Merge::SourceFile const *file) {
    liveFiles.insert(file);
    for (auto const &track : file->m_tracks)
      liveTracks.insert(track.get());
    for (auto const &track : file->m_attachedFiles)
      liveTracks.insert(track.get());
  };

  if (config) {
    for (auto const &file : config->m_files) {
      collectFile(file.get());
      for (auto const &appended : file->m_appendedFiles)
        collectFile(appended.get());
      for (auto const &part : file->m_additionalParts)
        collectFile(part.get());
    }
  }

  for (auto it = m_fileIds.begin(); it != m_fileIds.end();) {
    if (!liveFiles.contains(it.key()) && !undo.holds(it.key())) {
      auto const id = it.value();
      m_extents.remove(id);
      m_identified.remove(id);
      m_globalTagValues.remove(id);
      m_globalTagErrors.remove(id);
      m_tagReadErrors.remove(id);
      {
        std::lock_guard<std::mutex> lock{m_measurementsMutex};
        m_measurements.remove(id);
      }
      it = m_fileIds.erase(it);
    } else
      ++it;
  }

  for (auto it = m_trackIds.begin(); it != m_trackIds.end();) {
    if (!liveTracks.contains(it.key()) && !undo.holds(it.key()))
      it = m_trackIds.erase(it);
    else
      ++it;
  }
}

bool
Session::recordUndo(QString const &label,
                    Snapshot const &before,
                    Merge::MuxConfig const &after,
                    bool continues) {
  auto recorded = undo.record(label, before, after, continues);
  pruneDeadIds();
  return recorded;
}

void
Session::reset() {
  config = std::make_shared<Merge::MuxConfig>();
  m_fileIds.clear();
  m_trackIds.clear();
  m_filesById.clear();
  m_tracksById.clear();
  m_extents.clear();
  m_identified.clear();
  m_globalTagValues.clear();
  m_globalTagErrors.clear();
  m_tagReadErrors.clear();
  m_scratchTagsDir.reset();
  m_standaloneChaptersEdits.clear();
  m_publishedMetadataCache.clear();
  {
    std::lock_guard<std::mutex> lock{m_measurementsMutex};
    m_measurements.clear();
  }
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
    if (id.isEmpty()) {
      id = Q("f%1").arg(m_nextFile++);

      // Minting an id is the one moment we know this file is new, so it is the
      // moment to record what it looked like when we identified it.
      auto extent      = measureExtent(file->m_fileName);
      m_identified[id] = Identified{extent.onDisk, extent.modified};
      m_extents[id]    = extent;

      auto tagDetailsComeFromIdentification = (file->m_type == mtx::file_type_e::flac)
                                              || (file->m_type == mtx::file_type_e::ogm)
                                              || (file->m_type == mtx::file_type_e::qtmp4);
      auto lacksTagDetails = [](auto const &track) {
        return (track->isGlobalTags() || track->isTags()) && (track->m_size > 0) && track->m_simpleTags.isEmpty();
      };

      // Older configurations saved only the count for these containers.
      // Re-identify once and retain the saved row's selection and settings.
      if (tagDetailsComeFromIdentification && std::any_of(file->m_tracks.begin(), file->m_tracks.end(), lacksTagDetails)) {
        QString why;
        if (auto current = identifyFile(file->m_fileName, why); current) {
          for (auto const &track : file->m_tracks) {
            if (!lacksTagDetails(track))
              continue;

            auto matching = std::find_if(current->m_tracks.begin(), current->m_tracks.end(), [&track](auto const &candidate) {
              return track->isGlobalTags() ? candidate->isGlobalTags() : candidate->isTags() && (candidate->m_id == track->m_id);
            });
            if (matching != current->m_tracks.end())
              track->m_simpleTags = (*matching)->m_simpleTags;
          }
        } else if (!why.isEmpty())
          m_tagReadErrors[id] = why;

      } else if (!tagDetailsComeFromIdentification && std::any_of(file->m_tracks.begin(), file->m_tracks.end(), [](auto const &track) { return track->isGlobalTags(); })) {
        QString why;
        if (auto values = readTagValues(file->m_fileName, {}, why); values)
          m_globalTagValues[id] = *values;
        else if (!why.isEmpty())
          m_globalTagErrors[id] = why;
      }
    }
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
  //
  // Except the ones the undo stack is holding. A closed file is not destroyed --
  // a record owns it -- and it has to come back as itself, with the id the
  // front-end still has in its cursor and in whatever it measured. So the id
  // survives as long as the object does, and the object lives exactly as long as
  // some record names it.
  //
  // The lookup below does *not* keep them: a file waiting to be restored is not
  // in the configuration, and `merge.setCopy` on one of its tracks should find
  // nothing rather than edit something nobody can see.
  // The lookups are built from the live sets *first*, and deliberately: a file
  // the stack is holding is closed, and `merge.setCopy` on one of its tracks must
  // find nothing rather than edit something nobody can see.
  m_filesById.clear();
  for (auto it = files.begin(); it != files.end(); ++it)
    m_filesById[it.value()] = const_cast<Merge::SourceFile *>(it.key());

  m_tracksById.clear();
  for (auto it = tracks.begin(); it != tracks.end(); ++it)
    m_tracksById[it.value()] = const_cast<Merge::Track *>(it.key());

  for (auto it = m_fileIds.begin(); it != m_fileIds.end(); ++it)
    if (!files.contains(it.key()) && undo.holds(it.key()))
      files[it.key()] = it.value();

  for (auto it = m_trackIds.begin(); it != m_trackIds.end(); ++it)
    if (!tracks.contains(it.key()) && undo.holds(it.key()))
      tracks[it.key()] = it.value();

  m_fileIds  = files;
  m_trackIds = tracks;

  // Here rather than in the methods that remove files, because this is where a
  // file stops existing as far as anything outside the configuration can tell --
  // and there are more ways for that to happen than "remove": closing a file
  // takes everything appended to it, and opening a saved configuration replaces
  // the lot. Every one of them ends here, so none of them can forget.
  //
  // Left running, the walk read gigabytes for a file nobody had open, held the
  // scan lock against the file opened next, and kept the front-end's spinner
  // turning for a row that was no longer on screen.
  stopMeasuringGone();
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


bool
Session::beginMuxing() {
  std::lock_guard<std::mutex> lock{m_muxMutex};

  if (m_muxing || m_extracting)
    return false;

  m_muxing       = true;
  m_stoppingMux  = false;

  return true;
}

void
Session::endMuxing() {
  std::lock_guard<std::mutex> lock{m_muxMutex};
  m_muxing      = false;
  m_stoppingMux = false;
}

bool
Session::muxing()
  const {
  std::lock_guard<std::mutex> lock{m_muxMutex};
  return m_muxing;
}

void
Session::stopMuxing() {
  std::lock_guard<std::mutex> lock{m_muxMutex};
  m_stoppingMux = true;
}

bool
Session::stoppingMux()
  const {
  std::lock_guard<std::mutex> lock{m_muxMutex};
  return m_stoppingMux;
}

bool
Session::beginExtracting() {
  std::lock_guard<std::mutex> lock{m_muxMutex};

  if (m_muxing || m_extracting)
    return false;

  m_extracting      = true;
  m_stoppingExtract = false;

  return true;
}

void
Session::endExtracting() {
  std::lock_guard<std::mutex> lock{m_muxMutex};
  m_extracting      = false;
  m_stoppingExtract = false;
}

bool
Session::extracting()
  const {
  std::lock_guard<std::mutex> lock{m_muxMutex};
  return m_extracting;
}

void
Session::stopExtracting() {
  std::lock_guard<std::mutex> lock{m_muxMutex};
  m_stoppingExtract = true;
}

bool
Session::stoppingExtract()
  const {
  std::lock_guard<std::mutex> lock{m_muxMutex};
  return m_stoppingExtract;
}

std::optional<Session::Identified>
Session::identifiedAs(QString const &fileId)
  const {
  auto found = m_identified.find(fileId);
  if (found == m_identified.end())
    return {};

  return *found;
}

FileExtent
Session::extentFor(QString const &fileId,
                   QString const &fileName,
                   bool refresh)
  const {
  if (!refresh) {
    auto found = m_extents.constFind(fileId);
    if (found != m_extents.cend())
      return *found;
  }

  auto extent       = measureExtent(fileName);
  m_extents[fileId] = extent;
  return extent;
}

QJsonArray
Session::globalTagValues(QString const &fileId)
  const {
  return m_globalTagValues.value(fileId);
}

QString
Session::globalTagError(QString const &fileId) const {
  return m_globalTagErrors.value(fileId);
}

QString
Session::tagReadError(QString const &fileId) const {
  return m_tagReadErrors.value(fileId);
}

std::optional<uint64_t>
Session::beginMeasuring(QString const &fileId) {
  std::lock_guard<std::mutex> lock{m_measurementsMutex};

  auto scan = m_measuring.constFind(fileId);
  if (m_measurements.contains(fileId) || ((scan != m_measuring.cend()) && !scan->cancelled))
    return {};

  auto generation = ++m_nextScanGeneration;
  m_measuring.insert(fileId, ScanReservation{generation});
  return generation;
}

std::unique_lock<std::mutex>
Session::lockForScanning() {
  return std::unique_lock<std::mutex>{m_scanMutex};
}

bool
Session::stoppingScans()
  const {
  std::lock_guard<std::mutex> lock{m_measurementsMutex};
  return m_stoppingScans;
}

bool
Session::scanningWith(mtx::kax_info_c *scanner,
                      QString const &fileId,
                      uint64_t generation) {
  std::lock_guard<std::mutex> lock{m_measurementsMutex};

  if (!scanner) {
    if ((generation == 0) || (m_scannerGeneration == generation)) {
      m_scanner = nullptr;
      m_scannerGeneration = 0;
    }
    return true;
  }

  // One locked step for "is this still wanted" and "here is the scanner to stop
  // if it stops being wanted". Closing the file between those two steps could
  // miss the scanner and let it finish the entire walk.
  auto scan = m_measuring.constFind(fileId);
  if (m_stoppingScans || (scan == m_measuring.cend()) || (scan->generation != generation) || scan->cancelled)
    return false;

  m_scanner = scanner;
  m_scannerGeneration = generation;
  return true;
}

void
Session::stopMeasuringGone() {
  std::lock_guard<std::mutex> lock{m_measurementsMutex};

  for (auto scan = m_measuring.begin(); scan != m_measuring.end(); ++scan) {
    if (m_filesById.contains(scan.key()))
      continue;

    scan->cancelled = true;

    // An active scanner can stop the walk. A queued worker checks cancellation
    // when it registers.
    if (m_scanner && (m_scannerGeneration == scan->generation))
      m_scanner->abort();
  }
}

void
Session::scanThreadStarted() {
  std::lock_guard<std::mutex> lock{m_measurementsMutex};
  ++m_scanThreads;
}

void
Session::scanThreadFinished() {
  // Shutdown can destroy the session as soon as it observes zero. Notify
  // while holding the lock so it cannot race destruction of the condition.
  std::lock_guard<std::mutex> lock{m_measurementsMutex};
  --m_scanThreads;
  m_scansFinished.notify_all();
}

bool
Session::stopScanning(std::function<void()> onWait,
                      std::chrono::milliseconds timeout) {
  // A mux is registered as one of these threads too, and waiting for one to
  // finish on its own is waiting for the whole mux. Asked first, and through
  // its own lock -- taken and released before the wait below, so the two never
  // overlap.
  stopMuxing();
  stopExtracting();

  std::unique_lock<std::mutex> lock{m_measurementsMutex};

  m_stoppingScans = true;

  if (m_scanner)
    m_scanner->abort();

  // Waits for the threads, not for the measuring set: a file leaves that set
  // before its notification is sent, and waiting on it let shutdown return
  // while a thread still had work to do against a session that was about to
  // stop existing. The threads are detached, so there is nothing to join --
  // this is the join.
  if ((m_scanThreads > 0) && onWait) {
    auto waitCb = std::move(onWait);
    lock.unlock();
    waitCb();
    lock.lock();
  }

  return m_scansFinished.wait_for(lock, timeout, [this]() {
    return m_scanThreads == 0;
  });
}

Session::ScanFinish
Session::finishMeasuring(QString const &fileId,
                         uint64_t generation,
                         QHash<uint64_t, Measurement> const *measured) {
  std::lock_guard<std::mutex> lock{m_measurementsMutex};
  auto scan = m_measuring.find(fileId);
  if ((scan == m_measuring.end()) || (scan->generation != generation))
    return ScanFinish::Superseded;

  auto closed = scan->cancelled;
  if (measured && !closed)
    m_measurements[fileId] = *measured;
  m_measuring.erase(scan);
  return closed ? ScanFinish::Closed : ScanFinish::Finished;
}

QStringList
Session::measuring()
  const {
  std::lock_guard<std::mutex> lock{m_measurementsMutex};

  auto files = m_measuring.keys();
  // Sorted, because a hash has no order and a front-end diffing two states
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

QString
Session::ensureScratchTagsDir(QString &error) {
  if (!m_scratchTagsDir) {
    auto dir = std::make_unique<QTemporaryDir>();
    if (!dir->isValid()) {
      error = Q("could not create a temporary directory for exported tags: %1").arg(dir->errorString());
      return {};
    }
    m_scratchTagsDir = std::move(dir);
  }
  return m_scratchTagsDir->path();
}

QString
Session::scratchTagsDirPath()
  const {
  return m_scratchTagsDir ? m_scratchTagsDir->path() : QString{};
}

unsigned int
Session::nextTagExportId() {
  return ++m_nextTagExportId;
}

void
Session::markStandaloneChaptersEdit(QString const &path) {
  auto key = metadataPathKey(path);
  if (!key.isEmpty())
    m_standaloneChaptersEdits.insert(key);
}

QSet<QString> const &
Session::standaloneChaptersEdits()
  const {
  return m_standaloneChaptersEdits;
}

QHash<QString, QString> &
Session::publishedMetadataCache() {
  return m_publishedMetadataCache;
}

}
