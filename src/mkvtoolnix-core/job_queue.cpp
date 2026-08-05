#include "common/common_pch.h"

#include <QDir>
#include <QFileInfo>
#include <QSettings>

#include <algorithm>

#include "common/qt.h"
#include "mkvtoolnix-core/job_queue.h"
#include "mkvtoolnix-gui/util/config_file.h"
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

QString
QueuedJob::fileName(QString const &queueDir)
  const {
  return Q("%1/%2.mtxcfg").arg(queueDir).arg(uuid.toString());
}

namespace {

// Mirrors Job::queueLocation().
QString
defaultQueueDirectory() {
  return Q("%1/%2").arg(Util::Settings::iniFileLocation()).arg(Q("jobQueue"));
}

// Field names and grouping come from Job::saveJob() and
// MuxJob::saveJobInternal(); anything written differently would produce a file
// the GUI cannot read.
void
saveJob(QueuedJob const &job,
        QString const &fileName) {
  auto settings = Util::ConfigFile::create(fileName);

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

  if (jobType.isEmpty() && settings->childKeys().contains(Q("muxConfig")))
    jobType = Q("MuxJob");

  if (jobType != Q("MuxJob"))
    return {};

  auto job          = std::make_shared<QueuedJob>();
  job->uuid         = settings->value(Q("uuid")).toUuid();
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

void
JobQueue::load() {
  m_jobs.clear();

  auto order = Util::Settings::registry()->value(Q("jobQueue/order")).toStringList();
  QHash<QString, int> positionOf;

  for (int idx = 0, count = order.size(); idx < count; ++idx)
    positionOf[order.at(idx)] = idx;

  QList<QueuedJobPtr> known, unknown;

  for (auto const &name : QDir{m_directory}.entryList(QStringList{} << Q("*.mtxcfg"), QDir::Files)) {
    auto job = loadJob(Q("%1/%2").arg(m_directory).arg(name));

    if (!job)
      continue;

    // A job on disk but absent from the order list is one the GUI never got to
    // record -- keep it rather than dropping it.
    (positionOf.contains(job->uuid.toString()) ? known : unknown) << job;
  }

  std::sort(known.begin(), known.end(), [&positionOf](auto const &a, auto const &b) {
    return positionOf[a->uuid.toString()] < positionOf[b->uuid.toString()];
  });

  std::sort(unknown.begin(), unknown.end(), [](auto const &a, auto const &b) {
    return a->dateAdded < b->dateAdded;
  });

  m_jobs = known + unknown;
}

void
JobQueue::save()
  const {
  QDir{}.mkpath(m_directory);

  QStringList order;

  for (auto const &job : m_jobs) {
    saveJob(*job, job->fileName(m_directory));
    order << job->uuid.toString();
  }

  auto registry = Util::Settings::registry();
  registry->beginGroup(Q("jobQueue"));
  registry->setValue(Q("order"), order);
  registry->endGroup();
  registry->sync();
}

QueuedJobPtr
JobQueue::add(Merge::MuxConfigPtr const &config,
              QString const &description,
              bool startNow) {
  auto job         = std::make_shared<QueuedJob>();
  job->uuid        = QUuid::createUuid();
  job->status      = startNow ? QueuedJob::Status::PendingAuto : QueuedJob::Status::PendingManual;
  job->description = description;
  job->dateAdded   = QDateTime::currentDateTime();
  job->config      = config;

  m_jobs << job;

  return job;
}

bool
JobQueue::remove(QUuid const &uuid) {
  for (int idx = 0, count = m_jobs.size(); idx < count; ++idx)
    if (m_jobs.at(idx)->uuid == uuid) {
      QFile{m_jobs.at(idx)->fileName(m_directory)}.remove();
      m_jobs.removeAt(idx);
      return true;
    }

  return false;
}

unsigned
JobQueue::runPending(MuxCallbacks const &callbacks) {
  unsigned ran = 0;

  for (auto const &job : m_jobs) {
    if (job->status != QueuedJob::Status::PendingAuto)
      continue;

    job->status      = QueuedJob::Status::Running;
    job->dateStarted = QDateTime::currentDateTime();
    job->progress    = 0;

    // A crash during runMux must not leave this as PendingAuto on disk, where
    // the next process would silently run it a second time.
    save();

    auto outcome = runMux(*job->config, callbacks);

    job->exitCode     = outcome.exitCode;
    job->output       = outcome.output;
    job->warnings     = outcome.warningLines;
    job->errors       = outcome.errorLines;
    job->dateFinished = QDateTime::currentDateTime();
    job->progress     = 100;
    job->status       = outcome.status == MuxOutcome::Status::DoneOk       ? QueuedJob::Status::DoneOk
                      : outcome.status == MuxOutcome::Status::DoneWarnings ? QueuedJob::Status::DoneWarnings
                      : outcome.status == MuxOutcome::Status::Aborted      ? QueuedJob::Status::Aborted
                      :                                                      QueuedJob::Status::Failed;

    ++ran;

    // Written after every job, so an interrupted run leaves the queue
    // describing what actually happened rather than what was planned.
    save();
  }

  return ran;
}

}
