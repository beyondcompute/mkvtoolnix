#include "common/common_pch.h"

#include <QDir>
#include <QFileInfo>
#include <QProcess>

#if !defined(SYS_WINDOWS)
# include <csignal>
# include <sys/types.h>
#endif
#include <QTemporaryFile>
#include <QRegularExpression>

#include "common/qt.h"
#include "mkvtoolnix-core/chapters_xml.h"
#include "mkvtoolnix-core/destination.h"
#include "mkvtoolnix-core/file_extent.h"
#include "mkvtoolnix-core/mux_runner.h"
#include "mkvtoolnix-core/tab_policy.h"
#include "mkvtoolnix-core/track_binding.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/util/command_line_options.h"
#include "mkvtoolnix-gui/util/option_file.h"
#include "mkvtoolnix-gui/util/process_x.h"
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

struct IncompleteInput {
  QString path;
  FileExtent extent;
};

template <typename Fn>
void
eachSourceFile(Merge::MuxConfig const &config,
               Fn const &visit) {
  std::function<void(Merge::SourceFile const &)> inspect = [&](auto const &file) {
    visit(file);
    for (auto const &part : file.m_additionalParts)
      inspect(*part);
    for (auto const &appended : file.m_appendedFiles)
      inspect(*appended);
  };
  for (auto const &file : config.m_files)
    inspect(*file);
}

QList<IncompleteInput>
incompleteInputs(Merge::MuxConfig const &config) {
  QList<IncompleteInput> inputs;
  eachSourceFile(config, [&](Merge::SourceFile const &file) {
    auto extent = measureExtent(file.m_fileName);
    if (extent.isIncomplete())
      inputs.push_back({file.m_fileName, extent});
  });

  return inputs;
}

QString
describeIncompleteInput(IncompleteInput const &input) {
  return Core::describeIncompleteInput(input.path, input.extent);
}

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

MuxInputCheck
inspectMuxInputs(Merge::MuxConfig const &config) {
  QStringList missingMessages;
  QStringList incompleteMessages;

  eachSourceFile(config, [&](Merge::SourceFile const &file) {
    auto extent = measureExtent(file.m_fileName);
    if (extent.completeness() == FileExtent::Completeness::Missing)
      missingMessages << QY("Input file '%1' does not exist.").arg(file.m_fileName);
    else if (extent.isIncomplete())
      incompleteMessages << describeIncompleteInput({file.m_fileName, extent});
  });

  if (!config.m_chapters.trimmed().isEmpty()) {
    if (auto checked = validateChaptersFile(config.m_chapters); !checked.ok)
      missingMessages << checked.error;
  }

  if (!incompleteMessages.isEmpty())
    incompleteMessages << QY("Confirm recovery of incomplete inputs before starting the mux.");

  return {missingMessages.join(u' '), incompleteMessages.join(u' ')};
}

MuxOutcome
runMux(Merge::MuxConfig const &config,
       MuxCallbacks const &callbacks,
       bool overwrite,
       QVariantList const &approvedFiles,
       bool allowIncomplete,
       QString const &workingDirectory) {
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

  if (auto readinessError = checkReadyToMux(config); readinessError) {
    report(*readinessError, false);
    return outcome;
  }

  auto inputs = incompleteInputs(config);
  if (!allowIncomplete && !inputs.isEmpty()) {
    report(describeIncompleteInput(inputs.first()) + Q(" ") + QY("Confirm recovery of incomplete inputs before starting the mux."), false);
    return outcome;
  }

  for (auto const &input : inputs)
    report(describeIncompleteInput(input) + Q(" ") + QY("Recovering available data."), true);

  if (auto error = Merge::MuxOutput::checkExistingDestinations(config, options, overwrite, approvedFiles, workingDirectory); !error.isEmpty()) {
    report(error, false);
    return outcome;
  }

  struct MatroskaSourceExtent {
    QString path;
    FileExtent extent;
  };
  QList<MatroskaSourceExtent> matroskaExtents;
  {
    QSet<QString> seenPaths;
    auto collectMatroska = [&](Merge::SourceFile const &file) {
      if (file.m_type != mtx::file_type_e::matroska)
        return;
      auto const hasActiveRegular = std::any_of(file.m_tracks.cbegin(), file.m_tracks.cend(),
                                                [](auto const &track) { return track->isRegular() && track->m_muxThis; });
      if (!hasActiveRegular)
        return;
      auto const resolved = Merge::resolvePathPreservingLeaf(file.m_fileName, workingDirectory);
      if (!seenPaths.contains(resolved)) {
        seenPaths.insert(resolved);
        matroskaExtents << MatroskaSourceExtent{resolved, measureExtent(resolved)};
      }
    };
    for (auto const &file : config.m_files) {
      collectMatroska(*file);
      for (auto const &appended : file->m_appendedFiles)
        collectMatroska(*appended);
    }
  }
  if (QString bindingError; !verifyMatroskaConfigBindings(config, workingDirectory, bindingError)) {
    report(bindingError, false);
    return outcome;
  }

  if (auto error = output.prepare(config, options, workingDirectory); !error.isEmpty()) {
    report(error, false);
    return outcome;
  }

  if (!config.m_chapters.isEmpty()) {
    auto path = Merge::resolvePathPreservingLeaf(config.m_chapters, workingDirectory);
    if (effectiveWebmMode(config)) {
      if (auto warning = webmChapterWarning(path); !warning.isEmpty())
        report(warning, true);
    }

    QStringList embeddedChapterFiles;
    auto collectEmbeddedChapters = [&embeddedChapterFiles, &workingDirectory](Merge::SourceFile const &file) {
      if (file.m_type != mtx::file_type_e::matroska)
        return;
      auto hasActiveChapters = std::any_of(file.m_tracks.cbegin(), file.m_tracks.cend(),
                                           [](auto const &track) { return track->isChapters() && track->m_muxThis; });
      if (hasActiveChapters)
        embeddedChapterFiles << Merge::resolvePathPreservingLeaf(file.m_fileName, workingDirectory);
    };
    for (auto const &file : config.m_files) {
      collectEmbeddedChapters(*file);
      for (auto const &appended : file->m_appendedFiles)
        collectEmbeddedChapters(*appended);
    }
    if (auto warning = chaptersUidCollisionWarning(path, embeddedChapterFiles); !warning.isEmpty())
      report(warning, true);
  }

  // MuxJob::start() passes the options through a temporary JSON file rather
  // than argv, which is what keeps very long command lines working.
  std::unique_ptr<QTemporaryFile> optionsFile;
  try {
    optionsFile = Util::OptionFile::createTemporary(Q("mkvtoolnix-core-mux"), options);
  } catch (Util::ProcessX const &error) {
    report(Q(error.what()), false);
    return outcome;
  }

  QProcess process;
  auto mkvmergeExe = Util::Settings::get().actualMkvmergeExe();
  if ((mkvmergeExe.contains(QLatin1Char{'/'}) || mkvmergeExe.contains(QLatin1Char{'\\'})) && QFileInfo{mkvmergeExe}.isRelative())
    mkvmergeExe = QFileInfo{mkvmergeExe}.absoluteFilePath();

  if (!workingDirectory.isEmpty()) {
    if (QDir{workingDirectory}.exists())
      process.setWorkingDirectory(workingDirectory);
    else if (!Merge::activeAdditionalOptionTokens(config).isEmpty()) {
      report(QY("The job's working directory does not exist: %1").arg(workingDirectory), false);
      return outcome;
    }
  }

  process.start(mkvmergeExe,
                QStringList{} << Q("--gui-mode") << Q("@%1").arg(optionsFile->fileName()),
                QIODevice::ReadOnly);

  if (!process.waitForStarted(-1)) {
    report(QY("The mkvmerge executable was not found."), false);
    return outcome;
  }

  if (callbacks.progress)
    callbacks.progress(0);

  // mkvmerge emits progress as it goes, so the output is consumed while the
  // process runs rather than collected at the end.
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

      processLine(QString::fromUtf8(pending.left(idx)), outcome, callbacks);
      pending.remove(0, idx + 1);
    }

    if (flush && !pending.isEmpty()) {
      processLine(QString::fromUtf8(pending), outcome, callbacks);
      pending.clear();
    }
  };

  QObject::connect(&process, &QProcess::readyReadStandardError, &process, [&process, &appendStderr]() {
    appendStderr(process.readAllStandardError());
  });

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
      auto pid = process.processId();
      if (pid > 0) {
        ::kill(static_cast<pid_t>(pid), SIGINT);

        if (!process.waitForFinished(10'000))
          process.kill();
      }
#endif

      break;
    }

    if (!process.waitForReadyRead(200)) {
      drain(false);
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
  if ((MuxOutcome::Status::DoneOk == outcome.status) && outcome.warnings)
    outcome.status = MuxOutcome::Status::DoneWarnings;

  if ((MuxOutcome::Status::Failed == outcome.status) && (0 == outcome.errors)) {
    QStringList stderrLines;
    for (auto const &raw : QString::fromUtf8(stderrData).split(QLatin1Char{'\n'})) {
      auto trimmed = raw.trimmed();
      if (!trimmed.isEmpty())
        stderrLines << trimmed;
    }
    if (QProcess::NormalExit != exit_status) {
      report(QY("mkvmerge terminated unexpectedly (crashed or killed by signal)."), false);
      for (auto const &line : stderrLines)
        report(line, false);
    } else if (!stderrLines.isEmpty()) {
      for (auto const &line : stderrLines)
        report(line, false);
    } else {
      report(QY("mkvmerge exited with code %1.").arg(outcome.exitCode), false);
    }
  }

  // Into place, and only now. Everything mkvmerge produced is here: one file,
  // or the several that splitting names for itself. They move together, keeping
  // the names it chose, which are already the names the destination would have
  // given them.
  if ((MuxOutcome::Status::DoneOk == outcome.status) || (MuxOutcome::Status::DoneWarnings == outcome.status)) {
    for (auto const &input : inputs) {
      auto current = measureExtent(input.path);
      auto const &original = input.extent;
      if ((current.onDisk != original.onDisk) || (current.allocated != original.allocated)
          || (current.modified != original.modified) || (current.declared != original.declared)) {
        report(QY("Input file '%1' changed during recovery. Wait for it to finish or use a stable copy.").arg(input.path), false);
        return outcome;
      }
    }

    auto matroskaChanged = false;
    for (auto const &snapshot : matroskaExtents) {
      auto current = measureExtent(snapshot.path);
      if ((current.onDisk != snapshot.extent.onDisk)
          || (current.allocated != snapshot.extent.allocated)
          || (current.modified != snapshot.extent.modified)
          || (current.declared != snapshot.extent.declared)) {
        matroskaChanged = true;
        break;
      }
    }
    if (matroskaChanged) {
      if (QString bindingError; !verifyMatroskaConfigBindings(config, workingDirectory, bindingError)) {
        report(bindingError, false);
        return outcome;
      }
    }

    auto published = output.publish(overwrite, approvedFiles, report);
    outcome.recoveredIncompleteInput = published && !inputs.isEmpty();
  }

  // Deliberately no progress(100) here. MuxJob does not synthesise one --
  // only InfoJob does (info_job.cpp:110) -- so the final progress a front-end
  // sees is whatever mkvmerge last reported.
  return outcome;
}

}
