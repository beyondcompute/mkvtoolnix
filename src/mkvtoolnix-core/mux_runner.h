/*
   mkvtoolnix-core — headless front-end support

   Running a mux and reporting on it.

   Mirrors Jobs::MuxJob, rather than linking it. Job and MuxJob would link with
   only two more stubs, but Job::setStatus() reaches App::programRunner() on
   completion, and ProgramRunner's methods are virtual — so a stand-in would
   have to be a vtable-compatible shadow of an upstream class, matching its
   declaration order. That breaks silently when upstream reorders a virtual,
   which is the worst failure mode available. Linking the real one instead pulls
   in Jobs::Model, Jobs::Tool, MainWindow::jobTool and MediaPlayer: the whole job
   UI.

   So this follows the same duplicate-and-detect-drift strategy as the item
   model mirrors. What is duplicated is small and stable: the #GUI# line
   protocol and the exit-code mapping, both of which are a contract between
   mkvmerge and its front-ends rather than internal detail.

   Deliberately *not* here: the queue itself — scheduling, persistence,
   concurrency, the on-disk job directory. This runs one mux and reports what
   happened. See plan.md phase 4.
*/

#pragma once

#include "common/common_pch.h"

#include <functional>
#include <QVariant>

#include "mkvtoolnix-core/track_binding.h"
#include "mkvtoolnix-gui/merge/mux_config.h"

namespace mtx::gui::Core {

struct MuxOutcome {
  // The subset of Jobs::Job::Status a single run can produce.
  enum class Status {
    DoneOk,
    DoneWarnings,
    Failed,
    Aborted,
  };

  Status      status{Status::Failed};
  int         exitCode{-1};
  unsigned    warnings{};
  unsigned    errors{};
  bool        recoveredIncompleteInput{};
  QStringList output;      // every line, in order, with #GUI# markers stripped
  QStringList warningLines;
  QStringList errorLines;

  QString describe() const;
};

struct MuxCallbacks {
  std::function<void(unsigned)>                progress;   // 0..100
  std::function<void(QString const &, char)>   line;       // 'i'nfo, 'w'arning, 'e'rror

  /// Asked between reads: true means stop. mkvmerge is killed rather than asked
  /// politely -- it has no protocol for being told to stop, and the GUI's own
  /// abort does the same (Jobs::MuxJob::abort calls terminate on the process).
  ///
  /// Without this the loop waits on the process for as long as the mux takes,
  /// which is why `Status::Aborted` existed with nothing able to produce it.
  std::function<bool()>                        stopping;
};

struct MuxInputCheck {
  QString missingMessage;
  QString incompleteMessage;
};

MuxInputCheck inspectMuxInputs(Merge::MuxConfig const &config);

// Writes the configuration to a temporary options file and runs
// "mkvmerge --gui-mode @file", exactly as MuxJob::start() does, reporting
// progress and output through the callbacks as it goes.
MuxOutcome runMux(Merge::MuxConfig const &config, MuxCallbacks const &callbacks = {}, bool overwrite = false,
                  QVariantList const &approvedFiles = {}, bool allowIncomplete = false,
                  QString const &workingDirectory = {},
                  QList<TrackedMatroskaSource> const *preVerifiedSources = nullptr);

}
