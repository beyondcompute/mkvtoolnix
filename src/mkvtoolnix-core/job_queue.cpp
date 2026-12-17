#include "common/common_pch.h"

#include <QDir>
#include <QFileInfo>
#include <QSettings>

#include <algorithm>

#include "common/qt.h"
#include "mkvtoolnix-core/job_queue.h"
#include "mkvtoolnix-core/metadata_files.h"
#include "mkvtoolnix-gui/jobs/queue_file.h"
#include "mkvtoolnix-gui/merge/attachment.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/config_file.h"
#include "mkvtoolnix-gui/util/process_x.h"
#include "mkvtoolnix-gui/util/settings.h"

namespace mtx::gui::Core {

QString
describeStatus(QueuedJob::Status status) {
  switch (status) {
    case QueuedJob::Status::PendingManual: return Q("pending-manual");
    case QueuedJob::Status::PendingAuto:   return Q("pending-auto");
    case QueuedJob::Status::Running:       return Q("running");
    case QueuedJob::Status::DoneOk:        return Q("ok");
    case QueuedJob::Status::DoneWarnings:  return Q("warnings");
    case QueuedJob::Status::Failed:        return Q("failed");
    case QueuedJob::Status::Aborted:       return Q("aborted");
    case QueuedJob::Status::Disabled:      return Q("disabled");
  }

  return Q("unknown");
}

namespace {

QString
queueFileName(QString const &directory,
              QUuid const &uuid) {
  return Q("%1/%2.mtxcfg").arg(directory, uuid.toString());
}

// Mirrors Job::queueLocation().
QString
defaultQueueDirectory() {
  return Q("%1/%2").arg(Util::Settings::iniFileLocation()).arg(Q("jobQueue"));
}

QStringList
readQueueOrder() {
  auto registry = Util::Settings::registry();
  registry->sync();
  return registry->value(Q("jobQueue/order")).toStringList();
}

void
saveQueueOrder(QStringList const &order) {
  auto registry = Util::Settings::registry();
  registry->setValue(Q("jobQueue/order"), order);
  registry->sync();
}

// Field names and grouping come from Job::saveJob() and
// MuxJob::saveJobInternal(); anything written differently would produce a file
// the GUI cannot read.
void
saveJob(QueuedJob const &job) {
  auto settings = Util::ConfigFile::create(job.queueFiles.first(), true);

  settings->setValue(Q("uuid"),                 job.uuid);
  settings->setValue(Q("status"),               static_cast<unsigned int>(job.status));
  settings->setValue(Q("description"),          job.description);
  settings->setValue(Q("output"),               job.output);
  settings->setValue(Q("warnings"),             job.warnings);
  settings->setValue(Q("errors"),               job.errors);
  settings->setValue(Q("fullOutput"),           job.output);
  settings->setValue(Q("progress"),             job.progress);
  settings->setValue(Q("exitCode"),             job.exitCode);
  settings->setValue(Q("warningsAcknowledged"), 0);
  settings->setValue(Q("errorsAcknowledged"),   0);
  settings->setValue(Q("dateAdded"),            job.dateAdded);
  settings->setValue(Q("dateStarted"),          job.dateStarted);
  settings->setValue(Q("dateFinished"),         job.dateFinished);

  settings->setValue(Q("jobType"),              Q("MuxJob"));
  settings->setValue(Q("aborted"),              job.status == QueuedJob::Status::Aborted);
  settings->setValue(Q("approvedOutputFiles"),  job.approvedOutputFiles);
  if (!job.workingDirectory.isEmpty())
    settings->setValue(Q("workingDirectory"),   job.workingDirectory);

  settings->beginGroup(Q("muxConfig"));
  if (job.config)
    job.config->save(*settings);
  settings->endGroup();

  settings->save();
}

QueuedJobPtr
loadJob(QString const &fileName) {
  auto settings = Util::ConfigFile::open(fileName);

  if (!settings)
    return {};

  // Older versions wrote no jobType and only supported mux jobs
  // (Job::loadJob). Anything else -- an InfoJob -- is not ours to run.
  auto jobType = settings->value(Q("jobType")).toString();

  if (jobType.isEmpty() && settings->childGroups().contains(Q("muxConfig")))
    jobType = Q("MuxJob");

  if (jobType != Q("MuxJob"))
    return {};

  auto job          = std::make_shared<QueuedJob>();
  job->uuid         = settings->value(Q("uuid")).toUuid();
  if (job->uuid.isNull())
    return {};

  job->queueFiles   = { fileName };
  job->status       = static_cast<QueuedJob::Status>(settings->value(Q("status")).toUInt());
  job->description  = settings->value(Q("description")).toString();
  job->output       = settings->value(Q("output")).toStringList();
  job->warnings     = settings->value(Q("warnings")).toStringList();
  job->errors       = settings->value(Q("errors")).toStringList();
  job->progress     = settings->value(Q("progress")).toUInt();
  job->exitCode     = settings->value(Q("exitCode"), -1).toInt();
  job->dateAdded    = settings->value(Q("dateAdded")).toDateTime();
  job->dateStarted  = settings->value(Q("dateStarted")).toDateTime();
  job->dateFinished = settings->value(Q("dateFinished")).toDateTime();
  job->workingDirectory = settings->value(Q("workingDirectory")).toString();
  job->approvedOutputFiles = settings->value(Q("approvedOutputFiles")).toList();

  settings->beginGroup(Q("muxConfig"));
  job->config = std::make_shared<Merge::MuxConfig>();

  try {
    job->config->load(*settings);
  } catch (...) {
    return {};
  }

  settings->endGroup();

  return job;
}

}

JobQueue::JobQueue(QString const &queueDir)
  : m_directory{queueDir.isEmpty() ? defaultQueueDirectory() : queueDir}
{
}

bool
JobQueue::lockForWriting() {
  if (!m_writerLock)
    m_writerLock = Util::Settings::lockJobQueue(m_directory);

  return static_cast<bool>(m_writerLock);
}

void
JobQueue::load() {
  m_jobs.clear();

  // A listing can read through a live writer's lock. When nobody holds it,
  // any persisted Running state is an interrupted job.
  auto listingLock = (!m_writerLock && QDir{m_directory}.exists()) ? Util::Settings::lockJobQueue(m_directory) : nullptr;

  auto order = readQueueOrder();
  QHash<QString, int> positionOf;

  for (int idx = 0, count = order.size(); idx < count; ++idx)
    positionOf[order.at(idx)] = idx;

  QHash<QUuid, QueuedJobPtr> loaded;
  auto directory = QDir{m_directory};
  auto fileNames = directory.entryList(QStringList{} << Q("*.mtxcfg"), QDir::Files, QDir::Name);
  for (auto const &name : fileNames) {
    auto job = loadJob(directory.filePath(name));

    if (!job)
      continue;

    auto &previous = loaded[job->uuid];
    if (!previous)
      previous = job;
    else if (Jobs::preferQueueFile(QFileInfo{queueFileName(m_directory, job->uuid)}.fileName(),
                                   job->queueFiles.first(), job->status == QueuedJob::Status::PendingAuto,
                                   previous->queueFiles.first(), previous->status == QueuedJob::Status::PendingAuto)) {
      job->queueFiles += previous->queueFiles;
      previous = job;
    } else
      previous->queueFiles += job->queueFiles;
  }

  QList<QueuedJobPtr> known, unknown;
  for (auto const &job : loaded) {
    auto canonical = QFileInfo{queueFileName(m_directory, job->uuid)}.fileName();
    // A failed read of the canonical file must not hand control to an alias.
    if (((QFileInfo{job->queueFiles.first()}.fileName() != canonical) && fileNames.contains(canonical))
        || !job->config->findErrorInStructure().isEmpty())
      continue;

    if ((m_writerLock || listingLock) && (job->status == QueuedJob::Status::Running)) {
      job->status = QueuedJob::Status::Aborted;
      job->dateFinished = QDateTime::currentDateTime();
      if (m_writerLock)
        try {
          saveJob(*job);
        } catch (Util::ProcessX const &ex) {
          qInfo("Could not record an interrupted job: %s", ex.what());
        }
    }

    // A job on disk but absent from the order list is one the GUI never got to
    // record -- keep it rather than dropping it.
    (positionOf.contains(job->uuid.toString()) ? known : unknown) << job;
  }

  std::sort(known.begin(), known.end(), [&positionOf](auto const &a, auto const &b) {
    return positionOf[a->uuid.toString()] < positionOf[b->uuid.toString()];
  });

  std::sort(unknown.begin(), unknown.end(), [](auto const &a, auto const &b) {
    return (a->dateAdded == b->dateAdded) ? (a->queueFiles.first() < b->queueFiles.first()) : (a->dateAdded < b->dateAdded);
  });

  m_jobs = known + unknown;
}

namespace {

bool
absolutizePath(QString &path,
               QString const &baseDir,
               QString &error) {
  if (path.isEmpty())
    return true;

  auto const resolved = Merge::resolvePathParts(path, baseDir);
  if (!resolved.parentResolved) {
    error = Q("cannot resolve path with parent traversal: %1").arg(path);
    return false;
  }

  path = QDir::toNativeSeparators(resolved.path);
  return true;
}

bool
absolutizeSegmentReference(QString &ref,
                           QString const &baseDir,
                           QString &error) {
  auto const trimmedLeading = ref.trimmed();
  if (!trimmedLeading.startsWith(QLatin1Char{'='}))
    return true;

  auto const eq = ref.indexOf(QLatin1Char{'='});
  auto target = ref.mid(eq + 1);
  if (!absolutizePath(target, baseDir, error))
    return false;

  ref = QLatin1Char{'='} + target;
  return true;
}

bool
absolutizeSourceFile(Merge::SourceFile &file,
                     QString const &baseDir,
                     QString &error) {
  if (!absolutizePath(file.m_fileName, baseDir, error))
    return false;
  for (auto &part : file.m_playlistFiles) {
    auto path = part.filePath();
    if (!absolutizePath(path, baseDir, error))
      return false;
    part = QFileInfo{path};
  }
  for (auto const &track : file.m_tracks) {
    if (!absolutizePath(track->m_tags, baseDir, error)
        || !absolutizePath(track->m_timestamps, baseDir, error))
      return false;
  }
  for (auto const &child : file.m_appendedFiles) {
    if (!absolutizeSourceFile(*child, baseDir, error))
      return false;
  }
  for (auto const &part : file.m_additionalParts) {
    if (!absolutizeSourceFile(*part, baseDir, error))
      return false;
  }
  return true;
}

bool
absolutizeConfigPaths(Merge::MuxConfig &config,
                      QString const &baseDir,
                      QString &error) {
  if (!absolutizePath(config.m_destination, baseDir, error)
      || !absolutizePath(config.m_destinationAuto, baseDir, error)
      || !absolutizePath(config.m_firstInputFileName, baseDir, error)
      || !absolutizePath(config.m_configFileName, baseDir, error)
      || !absolutizePath(config.m_chapters, baseDir, error)
      || !absolutizePath(config.m_globalTags, baseDir, error)
      || !absolutizePath(config.m_segmentInfo, baseDir, error)
      || !absolutizeSegmentReference(config.m_previousSegmentUID, baseDir, error)
      || !absolutizeSegmentReference(config.m_nextSegmentUID, baseDir, error))
    return false;

  if (!config.m_segmentUIDs.trimmed().isEmpty()) {
    auto refs = config.m_segmentUIDs.split(QLatin1Char{','});
    for (auto &ref : refs) {
      if (!absolutizeSegmentReference(ref, baseDir, error))
        return false;
    }
    config.m_segmentUIDs = refs.join(QLatin1Char{','});
  }
  for (auto const &attachment : config.m_attachments) {
    if (!absolutizePath(attachment->m_fileName, baseDir, error))
      return false;
  }
  for (auto const &file : config.m_files) {
    if (!absolutizeSourceFile(*file, baseDir, error))
      return false;
  }
  return true;
}

} // namespace

QueuedJobPtr
JobQueue::add(Merge::MuxConfigPtr const &config,
              QString const &description,
              bool startNow,
              QSet<QString> const &extraManagedPaths,
              QString *error) {
  auto job         = std::make_shared<QueuedJob>();
  job->uuid        = QUuid::createUuid();
  job->status      = startNow ? QueuedJob::Status::PendingAuto : QueuedJob::Status::PendingManual;
  job->description = description;
  job->dateAdded        = QDateTime::currentDateTime();
  job->workingDirectory = QDir::currentPath();
  job->queueFiles       = { queueFileName(m_directory, job->uuid) };

  // Freeze relative paths at enqueue time so a runner started from another
  // working directory never reads or writes files in the wrong directory.
  auto frozen = std::make_shared<Merge::MuxConfig>(*config);
  QString resolveError;
  if (!absolutizeConfigPaths(*frozen, job->workingDirectory, resolveError)) {
    if (error)
      *error = resolveError;
    return {};
  }

  saveWithMetadata(frozen, job->queueFiles.first(), [&job](auto const &snapshot) {
    job->config = snapshot;
    saveJob(*job);
  }, QString{}, extraManagedPaths);
  m_jobs << job;

  // Retain the GUI's entries for job types this process cannot load or run.
  auto order = readQueueOrder();
  for (auto const &queued : m_jobs) {
    auto uuid = queued->uuid.toString();
    if (!order.contains(uuid))
      order << uuid;
  }
  saveQueueOrder(order);

  return job;
}

bool
JobQueue::remove(QUuid const &uuid) {
  for (int idx = 0, count = m_jobs.size(); idx < count; ++idx)
    if (m_jobs.at(idx)->uuid == uuid) {
      QSet<QString> candidateMetadataDirs;
      if (m_jobs.at(idx)->config)
        candidateMetadataDirs = referencedMetadataDirs(*m_jobs.at(idx)->config, m_directory);

      auto const &files = m_jobs.at(idx)->queueFiles;
      // Remove aliases first so a failure cannot expose an older state.
      for (auto it = files.crbegin(); it != files.crend(); ++it) {
        QFile file{*it};
        if (!file.remove())
          throw Util::ProcessX{to_utf8(QY("Removing the file '%1' failed. Error message from the system: %2").arg(*it, file.errorString()))};
      }
      m_jobs.removeAt(idx);
      auto order = readQueueOrder();
      order.removeAll(uuid.toString());
      saveQueueOrder(order);

      if (!candidateMetadataDirs.isEmpty()) {
        QSet<QString> stillReferenced;
        for (auto const &remaining : m_jobs)
          if (remaining->config)
            stillReferenced.unite(referencedMetadataDirs(*remaining->config, m_directory));
        removeUnreferencedMetadataDirs(candidateMetadataDirs, stillReferenced);
      }

      return true;
    }

  return false;
}

unsigned
JobQueue::runPending(MuxCallbacks const &callbacks,
                     unsigned *failed) {
  unsigned ran = 0;
  unsigned failedCount = 0;

  for (auto const &job : m_jobs) {
    if (job->status != QueuedJob::Status::PendingAuto)
      continue;

    job->status      = QueuedJob::Status::Running;
    job->dateStarted = QDateTime::currentDateTime();
    job->progress    = 0;

    // A crash during runMux must not leave this as PendingAuto on disk, where
    // the next process would silently run it a second time.
    saveJob(*job);

    auto outcome = runMux(*job->config, callbacks, false, job->approvedOutputFiles, false, job->workingDirectory);

    job->exitCode     = outcome.exitCode;
    job->output       = outcome.output;
    job->warnings     = outcome.warningLines;
    job->errors       = outcome.errorLines;
    job->dateFinished = QDateTime::currentDateTime();
    if ((outcome.status == MuxOutcome::Status::DoneOk) || (outcome.status == MuxOutcome::Status::DoneWarnings))
      job->progress = 100;
    job->status       = outcome.status == MuxOutcome::Status::DoneOk       ? QueuedJob::Status::DoneOk
                      : outcome.status == MuxOutcome::Status::DoneWarnings ? QueuedJob::Status::DoneWarnings
                      : outcome.status == MuxOutcome::Status::Aborted      ? QueuedJob::Status::Aborted
                      :                                                      QueuedJob::Status::Failed;

    ++ran;
    if ((job->status == QueuedJob::Status::Failed) || (job->status == QueuedJob::Status::Aborted))
      ++failedCount;

    // Written after every job, so an interrupted run leaves the queue
    // describing what actually happened rather than what was planned.
    saveJob(*job);
  }

  if (failed)
    *failed = failedCount;

  return ran;
}

}
