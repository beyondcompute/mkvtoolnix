#include "common/common_pch.h"

#include <QDir>
#include <QTemporaryFile>

#include "common/qt.h"
#include "mkvtoolnix-core/chapters_xml.h"
#include "mkvtoolnix-core/destination.h"
#include "mkvtoolnix-core/file_extent.h"
#include "mkvtoolnix-core/mux_runner.h"
#include "mkvtoolnix-core/tab_policy.h"
#include "mkvtoolnix-core/tool_process.h"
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

  return Q("failed");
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
       QString const &workingDirectory,
       QList<TrackedMatroskaSource> const *preVerifiedSources) {
  MuxOutcome outcome;
  outcome.status = MuxOutcome::Status::DoneOk;

  auto options = config.buildMkvmergeOptions().effectiveOptions(Util::EscapeJSON);
  Merge::MuxOutput output;
  auto report = [&outcome, &callbacks](QString const &message, bool warning) {
    reportToolLine(outcome, callbacks, message, warning ? 'w' : 'e', true);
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

  if (auto error = output.prepare(config, options, workingDirectory, preVerifiedSources); !error.isEmpty()) {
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

  QString effectiveWorkingDir;
  if (!workingDirectory.isEmpty()) {
    if (QDir{workingDirectory}.exists())
      effectiveWorkingDir = workingDirectory;
    else if (!Merge::activeAdditionalOptionTokens(config).isEmpty()) {
      report(QY("The job's working directory does not exist: %1").arg(workingDirectory), false);
      return outcome;
    }
  }

  ToolProcessOptions processOptions;
  processOptions.toolName               = Q("mkvmerge");
  processOptions.executable             = Util::Settings::get().actualMkvmergeExe();
  processOptions.arguments              = {Q("--gui-mode"), Q("@%1").arg(optionsFile->fileName())};
  processOptions.workingDirectory       = effectiveWorkingDir;
  processOptions.progressBase           = 0;
  processOptions.progressSpan           = 100;
  processOptions.parsePlainWarningError = false;
  processOptions.errorLineFailsOutcome  = false;

  if (runToolProcess(processOptions, outcome, callbacks) == MuxOutcome::Status::Aborted)
    return outcome;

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

    auto published = output.publish(overwrite, approvedFiles, report);
    outcome.recoveredIncompleteInput = published && !inputs.isEmpty();
  }

  // Deliberately no progress(100) here. MuxJob does not synthesise one --
  // only InfoJob does (info_job.cpp:110) -- so the final progress a front-end
  // sees is whatever mkvmerge last reported.
  return outcome;
}

}
