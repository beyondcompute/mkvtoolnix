/*
   mkvtoolnix-core — headless front-end support

   The job queue, on disk.

   Mirrors the persistence half of Jobs::Model and Jobs::Job. The GUI keeps one
   <uuid>.mtxcfg per job under <ini location>/jobQueue, plus an ordering list in
   the settings registry under jobQueue/order — jobs present on disk but absent
   from that list are appended afterwards, sorted by date added, which is how a
   queue survives a crash mid-write.

   The field names, grouping and file naming are reproduced from Job::saveJob()
   and MuxJob::saveJobInternal(), and a queue written here round-trips through
   this code across processes.

   Interoperability is verified by running the GUI's own Jobs::Job::loadJob over
   what this writes -- see the job-file scenarios in tests/corpus/differential.rb,
   which check the uuid, status and description it recovers.

   **Single writer.** Nothing here locks. The GUI holds its queue in memory and
   rewrites it wholesale, so two processes managing one directory would lose
   jobs. Until that is designed, run one or the other, not both — see plan.md
   phase 4.
*/

#pragma once

#include "common/common_pch.h"

#include <QDateTime>
#include <QUuid>

#include "mkvtoolnix-core/mux_runner.h"
#include "mkvtoolnix-gui/merge/mux_config.h"

namespace mtx::gui::Core {

struct QueuedJob {
  // The subset of Jobs::Job::Status that survives a restart. The numeric values
  // are the GUI's, because they are what is written to disk.
  enum class Status {
    PendingManual = 0,
    PendingAuto,
    Running,
    DoneOk,
    DoneWarnings,
    Failed,
    Aborted,
    Disabled,
  };

  QUuid       uuid;
  Status      status{Status::PendingManual};
  QString     description;
  QStringList output;
  QStringList warnings;
  QStringList errors;
  unsigned    progress{};
  int         exitCode{-1};
  QDateTime   dateAdded, dateStarted, dateFinished;

  Merge::MuxConfigPtr config;

  QString fileName(QString const &queueDir) const;
};

using QueuedJobPtr = std::shared_ptr<QueuedJob>;

class JobQueue {
public:
  explicit JobQueue(QString const &queueDir = {});

  QString directory() const { return m_directory; }

  // Reads every *.mtxcfg in the queue directory, ordered by the registry's
  // jobQueue/order, with anything unlisted appended by date added.
  void load();
  void save() const;

  QList<QueuedJobPtr> const &jobs() const { return m_jobs; }

  // Queues a configuration. startNow chooses between the two pending states,
  // which is the GUI's "add to queue" versus "start muxing".
  QueuedJobPtr add(Merge::MuxConfigPtr const &config, QString const &description, bool startNow);

  bool remove(QUuid const &uuid);

  // Runs pending-automatic jobs in order until none remain, saving after each
  // so that an interrupted run leaves an accurate queue behind.
  unsigned runPending(MuxCallbacks const &callbacks = {});

private:
  QString             m_directory;
  QList<QueuedJobPtr> m_jobs;
};

QString describeStatus(QueuedJob::Status status);

}
