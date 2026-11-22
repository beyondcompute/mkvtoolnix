#include "common/common_pch.h"

#include <QProcess>

#if !defined(SYS_WINDOWS)
# include <csignal>
# include <sys/types.h>
#endif
#include <QTemporaryFile>
#include <QRegularExpression>

#include "common/qt.h"
#include "mkvtoolnix-core/mux_runner.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/util/command_line_options.h"
#include "mkvtoolnix-gui/util/option_file.h"
#include "mkvtoolnix-gui/util/settings.h"
#include "mkvtoolnix-gui/util/string.h"

namespace mtx::gui::Core {

QString
MuxOutcome::describe()
  const {
  switch (status) {
    case Status::DoneOk:       return Q("ok");
    case Status::DoneWarnings: return Q("warnings");
    case Status::Failed:       return Q("failed");
    case Status::Aborted:      return Q("aborted");
  }

  return Q("unknown");
}

namespace {

// Mirrors MuxJob::processLine(). The #GUI# markers are mkvmerge's contract with
// its front-ends, emitted only under --gui-mode.
void
processLine(QString const &rawLine,
            MuxOutcome &outcome,
            MuxCallbacks const &callbacks) {
  auto line = rawLine;
  line.replace(QRegularExpression{Q("[\r\n]+")}, Q(""));

  if (line.isEmpty())
    return;

  auto report = [&outcome, &callbacks](QString const &text, char kind) {
    outcome.output << text;

    if (callbacks.line)
      callbacks.line(text, kind);
  };

  if (line.startsWith(Q("#GUI#warning "))) {
    line.replace(QRegularExpression{Q("^#GUI#warning *")}, Q(""));
    ++outcome.warnings;
    outcome.warningLines << line;
    report(line, 'w');
    return;
  }

  if (line.startsWith(Q("#GUI#error "))) {
    line.replace(QRegularExpression{Q("^#GUI#error *")}, Q(""));
    ++outcome.errors;
    outcome.errorLines << line;
    report(line, 'e');
    return;
  }

  // Playlist scanning is a front-end notification with no textual payload; the
  // GUI shows a dialog, so there is nothing for a report to carry.
  if (line.startsWith(Q("#GUI#begin_scanning_playlists")) || line.startsWith(Q("#GUI#end_scanning_playlists")))
    return;

  auto match = QRegularExpression{Q("^#GUI#progress\\s+(\\d+)%")}.match(line);

  if (match.hasMatch()) {
    if (callbacks.progress)
      callbacks.progress(match.captured(1).toUInt());

    return;
  }

  report(line, 'i');
}


}

MuxOutcome
runMux(Merge::MuxConfig const &config,
       MuxCallbacks const &callbacks,
       bool overwrite,
       QVariantList const &approvedFiles) {
  MuxOutcome outcome;

  auto options = config.buildMkvmergeOptions().effectiveOptions(Util::EscapeJSON);
  Merge::MuxOutput output;
  auto report = [&outcome, &callbacks](QString const &message, bool warning) {
    outcome.output << message;
    if (warning) {
      ++outcome.warnings;
      outcome.warningLines << message;
      outcome.status = MuxOutcome::Status::DoneWarnings;
    } else {
      ++outcome.errors;
      outcome.errorLines << message;
      outcome.status = MuxOutcome::Status::Failed;
    }
    if (callbacks.line)
      callbacks.line(message, warning ? 'w' : 'e');
  };

  if (auto error = output.prepare(config, options); !error.isEmpty()) {
    report(error, false);
    return outcome;
  }

  // MuxJob::start() passes the options through a temporary JSON file rather
  // than argv, which is what keeps very long command lines working.
  auto optionsFile = Util::OptionFile::createTemporary(Q("mkvtoolnix-core-mux"), options);

  QProcess process;
  process.start(Util::Settings::get().actualMkvmergeExe(),
                QStringList{} << Q("--gui-mode") << Q("@%1").arg(optionsFile->fileName()),
                QIODevice::ReadOnly);

  if (!process.waitForStarted(-1)) {
    ++outcome.errors;
    auto message = QY("The mkvmerge executable was not found.");
    outcome.output << message;
    outcome.errorLines << message;

    if (callbacks.line)
      callbacks.line(outcome.output.last(), 'e');

    outcome.status = MuxOutcome::Status::Failed;
    return outcome;
  }

  if (callbacks.progress)
    callbacks.progress(0);

  // mkvmerge emits progress as it goes, so the output is consumed while the
  // process runs rather than collected at the end.
  QByteArray pending;

  auto drain = [&](bool flush) {
    pending += process.readAllStandardOutput();

    while (true) {
      auto idx = pending.indexOf('\n');

      if (idx < 0)
        break;

      processLine(QString::fromUtf8(pending.left(idx)), outcome, callbacks);
      pending.remove(0, idx + 1);
    }

    if (flush && !pending.isEmpty()) {
      processLine(QString::fromUtf8(pending), outcome, callbacks);
      pending.clear();
    }
  };

  // Woken periodically rather than waiting for output, so that a request to
  // stop is noticed while mkvmerge is quiet -- which it is for most of a large
  // mux, since progress arrives in whole percents.
  auto aborted = false;

  while (true) {
    if (callbacks.stopping && callbacks.stopping()) {
      // SIGINT, not kill. mkvmerge handles it (output_control.cpp:255) by
      // sanitising what it has written: the cues are rendered, the duration is
      // filled in with the largest timestamp seen, and the EBML head is
      // updated. What is left at the destination is a short file that plays.
      //
      // SIGKILL runs no handler, so what it leaves is a truncated file that
      // looks finished -- and SIGTERM is no better here, since mkvmerge does
      // not handle that one.
      //
      // Escalated if it does not go: the handler itself warns that it may hang,
      // and a stop that does not stop is worse than an unsanitised file.
      aborted = true;

#if defined(SYS_WINDOWS)
      process.kill();
#else
      ::kill(static_cast<pid_t>(process.processId()), SIGINT);

      if (!process.waitForFinished(10'000))
        process.kill();
#endif

      break;
    }

    if (!process.waitForReadyRead(200)) {
      if (QProcess::NotRunning == process.state())
        break;
      continue;
    }

    drain(false);
  }

  process.waitForFinished(-1);
  drain(true);

  if (aborted) {
    outcome.status = MuxOutcome::Status::Aborted;
    return outcome;
  }

  outcome.exitCode = process.exitCode();

  // Mirrors MuxJob::processFinished(): mkvmerge exits 0 for success, 1 when it
  // produced warnings, anything else is a failure.
  auto exit_status = process.exitStatus();

  outcome.status = QProcess::NormalExit != exit_status ? MuxOutcome::Status::Failed
                 : 0 == outcome.exitCode                        ? MuxOutcome::Status::DoneOk
                 : 1 == outcome.exitCode                        ? MuxOutcome::Status::DoneWarnings
                 :                                                MuxOutcome::Status::Failed;

  // Into place, and only now. Everything mkvmerge produced is here: one file,
  // or the several that splitting names for itself. They move together, keeping
  // the names it chose, which are already the names the destination would have
  // given them.
  if ((MuxOutcome::Status::DoneOk == outcome.status) || (MuxOutcome::Status::DoneWarnings == outcome.status))
    output.publish(overwrite, approvedFiles, report);

  // Deliberately no progress(100) here. MuxJob does not synthesise one --
  // only InfoJob does (info_job.cpp:110) -- so the final progress a front-end
  // sees is whatever mkvmerge last reported.
  return outcome;
}

}
