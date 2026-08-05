#include "common/common_pch.h"

#include <QProcess>

#if !defined(SYS_WINDOWS)
# include <csignal>
# include <sys/types.h>
#endif
#include <QDir>
#include <QFileInfo>
#include <QTemporaryFile>
#include <QUuid>
#include <QRegularExpression>

#include "common/at_scope_exit.h"
#include "common/qt.h"
#include "mkvtoolnix-core/mux_runner.h"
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

struct PromotedOutput {
  QString source;
  QString destination;
  QString backup;
  bool hadDestination{};
  bool installed{};
};

void
promoteOutputs(QDir const &working,
               QDir const &parent,
               MuxOutcome &outcome,
               MuxCallbacks const &callbacks) {
  QList<PromotedOutput> outputs;
  auto transaction = QUuid::createUuid().toString(QUuid::WithoutBraces);

  for (auto const &name : working.entryList(QDir::Files | QDir::NoDotAndDotDot)) {
    auto destination = parent.filePath(name);
    outputs << PromotedOutput{
      working.filePath(name),
      destination,
      parent.filePath(Q(".mkvtoolnix-core-backup-%1-%2").arg(transaction, name)),
      QFileInfo::exists(destination),
      false,
    };
  }

  auto reportFailure = [&outcome, &callbacks](QString const &destination) {
    ++outcome.errors;
    auto message = QY("The file could not be moved into place: %1").arg(destination);
    outcome.output << message;
    outcome.errorLines << message;

    if (callbacks.line)
      callbacks.line(outcome.output.last(), 'e');

    outcome.status = MuxOutcome::Status::Failed;
  };

  for (auto &output : outputs) {
    // Keep the previous output recoverable until the replacement is in place.
    // This is especially important for split jobs: if output three fails, the
    // first two must not leave the destination as a mixture of old and new.
    if (output.hadDestination && !QFile::rename(output.destination, output.backup)) {
      reportFailure(output.destination);
      break;
    }

    if (!QFile::rename(output.source, output.destination)) {
      if (output.hadDestination)
        QFile::rename(output.backup, output.destination);

      reportFailure(output.destination);
      break;
    }

    output.installed = true;
  }

  if (outcome.status == MuxOutcome::Status::Failed) {
    for (auto it = outputs.rbegin(); it != outputs.rend(); ++it) {
      if (!it->installed)
        continue;

      QFile::remove(it->destination);
      if (it->hadDestination)
        QFile::rename(it->backup, it->destination);
    }

    return;
  }

  // Only after every new output is secure can the old set be discarded.
  for (auto const &output : outputs) {
    if (!output.hadDestination || QFile::remove(output.backup))
      continue;

    ++outcome.warnings;
    auto message = QY("The previous output could not be removed: %1").arg(output.backup);
    outcome.output << message;
    outcome.warningLines << message;
    if (callbacks.line)
      callbacks.line(outcome.output.last(), 'w');

    if (outcome.status == MuxOutcome::Status::DoneOk)
      outcome.status = MuxOutcome::Status::DoneWarnings;
  }
}

}

MuxOutcome
runMux(Merge::MuxConfig const &config,
       MuxCallbacks const &callbacks) {
  MuxOutcome outcome;

  // Written into a working directory beside the destination, and moved into
  // place only when the mux finishes cleanly. Writing straight to the
  // destination means every interruption leaves something wearing the finished
  // file's name -- and mkvmerge sanitises what it has written on SIGINT, so
  // that something plays and looks finished.
  //
  // A directory rather than a `.part` file because splitting produces several
  // outputs, named by mkvmerge from the one path it was given. Beside the
  // destination rather than in the system's temporary area so the move is a
  // rename within one filesystem: atomic, and not a second copy of fifty
  // gigabytes.
  QFileInfo wanted{config.m_destination};
  QDir parent{wanted.absolutePath()};

  auto workingName = Q(".mkvtoolnix-core-%1").arg(QUuid::createUuid().toString(QUuid::WithoutBraces).left(8));
  auto working     = QDir{parent.filePath(workingName)};

  auto staged = !config.m_destination.isEmpty() && parent.exists() && parent.mkpath(workingName);
  auto target = staged ? working.filePath(wanted.fileName()) : config.m_destination;

  // The configuration keeps the real destination: merge.buildOptions has to go
  // on showing what was asked for, and a .mtxcfg saved from this session must
  // open in the GUI pointing at the right place. So the substitution is made in
  // the options, at the moment of running, and nowhere else.
  auto options = config.buildMkvmergeOptions().effectiveOptions(Util::EscapeJSON);

  if (staged) {
    auto at = options.indexOf(Q("--output"));

    if ((at >= 0) && ((at + 1) < options.size()))
      options[at + 1] = target;
    else
      staged = false;
  }

  at_scope_exit_c cleanUp([&]() {
    // Whatever is left is removed. A stopped mux leaves a playable fragment --
    // that is what the SIGINT handler produces -- and a playable fragment is
    // exactly the kind of thing that gets mistaken for the output. Anything
    // moved out of here has already gone.
    if (staged)
      working.removeRecursively();
  });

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
  if (staged && ((MuxOutcome::Status::DoneOk == outcome.status) || (MuxOutcome::Status::DoneWarnings == outcome.status))) {
    promoteOutputs(working, parent, outcome, callbacks);
  }

  // Deliberately no progress(100) here. MuxJob does not synthesise one --
  // only InfoJob does (info_job.cpp:110) -- so the final progress a front-end
  // sees is whatever mkvmerge last reported.
  return outcome;
}

}
