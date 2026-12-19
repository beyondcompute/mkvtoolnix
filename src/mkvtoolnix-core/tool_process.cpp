#include "common/common_pch.h"

#include <QFileInfo>
#include <QProcess>
#include <QRegularExpression>

#if !defined(SYS_WINDOWS)
# include <csignal>
# include <sys/types.h>
#endif

#include <algorithm>
#include <chrono>

#include "common/qt.h"
#include "mkvtoolnix-core/tool_process.h"

namespace mtx::gui::Core {

void
reportToolLine(MuxOutcome &outcome,
               MuxCallbacks const &callbacks,
               QString const &text,
               char kind,
               bool errorLineFailsOutcome) {
  outcome.output << text;
  if (kind == 'w') {
    ++outcome.warnings;
    outcome.warningLines << text;
    if (outcome.status == MuxOutcome::Status::DoneOk)
      outcome.status = MuxOutcome::Status::DoneWarnings;
  } else if (kind == 'e') {
    ++outcome.errors;
    outcome.errorLines << text;
    if (errorLineFailsOutcome)
      outcome.status = MuxOutcome::Status::Failed;
  }

  if (callbacks.line)
    callbacks.line(text, kind);
}

namespace {

void
processToolLine(QString const &rawLine,
                ToolProcessOptions const &options,
                MuxOutcome &outcome,
                MuxCallbacks const &callbacks) {
  auto line = rawLine;
  line.replace(QRegularExpression{Q("[\r\n]+")}, Q(""));
  if (line.isEmpty())
    return;

  if (line.startsWith(Q("#GUI#warning "))) {
    line.replace(QRegularExpression{Q("^#GUI#warning *")}, Q(""));
    reportToolLine(outcome, callbacks, line, 'w', options.errorLineFailsOutcome);
    return;
  }

  if (line.startsWith(Q("#GUI#error "))) {
    line.replace(QRegularExpression{Q("^#GUI#error *")}, Q(""));
    reportToolLine(outcome, callbacks, line, 'e', options.errorLineFailsOutcome);
    return;
  }

  if (line.startsWith(Q("#GUI#begin_scanning_playlists")) || line.startsWith(Q("#GUI#end_scanning_playlists")))
    return;

  auto match = QRegularExpression{Q("^#GUI#progress\\s+(\\d+)%")}.match(line);
  if (match.hasMatch()) {
    if (callbacks.progress) {
      auto raw    = std::min<unsigned>(match.captured(1).toUInt(), 100);
      auto scaled = options.progressBase + (raw * options.progressSpan) / 100;
      callbacks.progress(std::min<unsigned>(scaled, 100));
    }
    return;
  }

  if (options.parsePlainWarningError) {
    // mkvextract emits "Warning: ..." and "Error: ..." without #GUI# prefixes
    // on stdout when a line is emitted outside the GUI wrapper.
    if (line.startsWith(Q("Warning: "), Qt::CaseInsensitive)) {
      reportToolLine(outcome, callbacks, line, 'w', options.errorLineFailsOutcome);
      return;
    }
    if (line.startsWith(Q("Error: "), Qt::CaseInsensitive)) {
      reportToolLine(outcome, callbacks, line, 'e', options.errorLineFailsOutcome);
      return;
    }
  }

  reportToolLine(outcome, callbacks, line, 'i', options.errorLineFailsOutcome);
}

} // namespace

MuxOutcome::Status
runToolProcess(ToolProcessOptions const &options,
               MuxOutcome &outcome,
               MuxCallbacks const &callbacks) {
  auto executable = options.executable;
  if ((executable.contains(QLatin1Char{'/'}) || executable.contains(QLatin1Char{'\\'})) && QFileInfo{executable}.isRelative())
    executable = QFileInfo{executable}.absoluteFilePath();

  QProcess process;
  if (!options.workingDirectory.isEmpty())
    process.setWorkingDirectory(options.workingDirectory);

  process.start(executable, options.arguments, QIODevice::ReadOnly);

  if (!process.waitForStarted(-1)) {
    reportToolLine(outcome, callbacks, Q("The %1 executable was not found.").arg(options.toolName), 'e', true);
    outcome.status = MuxOutcome::Status::Failed;
    return MuxOutcome::Status::Failed;
  }

  if (callbacks.progress)
    callbacks.progress(options.progressBase);

  // Consume output while the process runs so progress and cancellation stay live.
  QByteArray pending;
  QByteArray stderrData;
  constexpr qsizetype kMaxStderrBytes = 16 * 1024;
  auto appendStderr = [&](QByteArray const &chunk) {
    if (chunk.isEmpty() || (stderrData.size() >= kMaxStderrBytes))
      return;
    stderrData.append(chunk.left(kMaxStderrBytes - stderrData.size()));
  };

  auto drain = [&](bool flush) {
    appendStderr(process.readAllStandardError());
    pending += process.readAllStandardOutput();

    while (true) {
      auto idx = pending.indexOf('\n');
      if (idx < 0)
        break;

      processToolLine(QString::fromUtf8(pending.left(idx)), options, outcome, callbacks);
      pending.remove(0, idx + 1);
    }

    if (flush && !pending.isEmpty()) {
      processToolLine(QString::fromUtf8(pending), options, outcome, callbacks);
      pending.clear();
    }
  };

  QObject::connect(&process, &QProcess::readyReadStandardError, &process, [&process, &appendStderr]() {
    appendStderr(process.readAllStandardError());
  });

  // Woken periodically rather than waiting for output, so that a request to
  // stop is noticed while the tool is quiet.
  auto aborted = false;
  while (true) {
    if (callbacks.stopping && callbacks.stopping()) {
      // SIGINT, not kill. Give the process a chance to exit cleanly and release
      // file handles (escalating to SIGKILL after 10 s if it hangs). Either way,
      // callers discard staging directories without publishing to the destination.
      aborted = true;
#if defined(SYS_WINDOWS)
      process.kill();
#else
      auto pid = process.processId();
      if (pid > 0) {
        ::kill(static_cast<pid_t>(pid), SIGINT);
        if (!process.waitForFinished(10'000))
          process.kill();
      }
#endif
      break;
    }

    auto waitStart = std::chrono::steady_clock::now();
    if (!process.waitForReadyRead(200)) {
      drain(false);
      if (QProcess::NotRunning == process.state())
        break;
      if (callbacks.stopping && callbacks.stopping())
        continue;

      // QProcess::waitForReadyRead() returns false immediately once stdout hits
      // EOF even if the child is still alive; waitForFinished sleeps instead of
      // spinning at 100% CPU.
      auto elapsed = std::chrono::steady_clock::now() - waitStart;
      if (elapsed < std::chrono::milliseconds{50}) {
        if (process.waitForFinished(200))
          break;
      }
      continue;
    }

    drain(false);
  }

  if (aborted) {
    if (!process.waitForFinished(5'000)) {
      process.kill();
      process.waitForFinished(2'000);
    }
  } else {
    process.waitForFinished(-1);
  }
  drain(true);

  if (aborted) {
    outcome.status = MuxOutcome::Status::Aborted;
    return outcome.status;
  }

  outcome.exitCode = process.exitCode();
  auto exitStatus  = process.exitStatus();
  auto stageStatus = QProcess::NormalExit != exitStatus ? MuxOutcome::Status::Failed
                   : 0 == outcome.exitCode             ? MuxOutcome::Status::DoneOk
                   : 1 == outcome.exitCode             ? MuxOutcome::Status::DoneWarnings
                   :                                     MuxOutcome::Status::Failed;

  if (stageStatus == MuxOutcome::Status::Failed) {
    outcome.status = MuxOutcome::Status::Failed;
    if (outcome.errors == 0) {
      QStringList stderrLines;
      for (auto const &raw : QString::fromUtf8(stderrData).split(QLatin1Char{'\n'})) {
        auto trimmed = raw.trimmed();
        if (!trimmed.isEmpty())
          stderrLines << trimmed;
      }
      if (QProcess::NormalExit != exitStatus) {
        reportToolLine(outcome, callbacks, Q("%1 terminated unexpectedly (crashed or killed by signal).").arg(options.toolName), 'e', true);
        for (auto const &line : stderrLines)
          reportToolLine(outcome, callbacks, line, 'e', true);
      } else if (!stderrLines.isEmpty()) {
        for (auto const &line : stderrLines)
          reportToolLine(outcome, callbacks, line, 'e', true);
      } else {
        reportToolLine(outcome, callbacks, Q("%1 exited with code %2.").arg(options.toolName).arg(outcome.exitCode), 'e', true);
      }
    }
    return MuxOutcome::Status::Failed;
  }

  if ((stageStatus == MuxOutcome::Status::DoneWarnings) || (outcome.warnings > 0)) {
    if (outcome.status != MuxOutcome::Status::Failed)
      outcome.status = MuxOutcome::Status::DoneWarnings;
  }

  return outcome.status;
}

}
