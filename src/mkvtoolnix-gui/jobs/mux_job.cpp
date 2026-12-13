#include "common/common_pch.h"

#include <iostream>

#include <QDir>
#include <QFileInfo>
#include <QRegularExpression>
#include <QStringList>
#include <QTemporaryFile>
#include <QTimer>

#include "common/qt.h"
#include "mkvtoolnix-core/file_extent.h"
#include "mkvtoolnix-gui/jobs/mux_job.h"
#include "mkvtoolnix-gui/jobs/mux_job_p.h"
#include "mkvtoolnix-gui/main_window/main_window.h"
#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/util/config_file.h"
#include "mkvtoolnix-gui/util/option_file.h"
#include "mkvtoolnix-gui/util/process_x.h"
#include "mkvtoolnix-gui/util/settings.h"

namespace mtx::gui::Jobs {

using namespace mtx::gui;

namespace {

QString
firstIncompleteInputError(Merge::MuxConfig const &config) {
  QString error;
  std::function<void(Merge::SourceFile const &)> inspect = [&](auto const &file) {
    if (!error.isEmpty())
      return;
    auto extent = Core::measureExtent(file.m_fileName);
    if (extent.isIncomplete()) {
      error = Core::describeIncompleteInput(file.m_fileName, extent)
            + Q(" ")
            + QY("Confirm recovery of incomplete inputs before starting the mux.");
      return;
    }
    for (auto const &part : file.m_additionalParts)
      inspect(*part);
    for (auto const &appended : file.m_appendedFiles)
      inspect(*appended);
  };
  for (auto const &file : config.m_files)
    inspect(*file);
  return error;
}

} // namespace

MuxJobPrivate::MuxJobPrivate(Job::Status pStatus,
                             mtx::gui::Merge::MuxConfigPtr const &pConfig)
  : JobPrivate{pStatus}
  , config{pConfig}
{
}

MuxJob::MuxJob(Status status,
               Merge::MuxConfigPtr const &config)
  : Job{*new MuxJobPrivate{status, config}}
{
  setupMuxJobConnections();
}

MuxJob::MuxJob(MuxJobPrivate &p)
  : Job{p}
{
  setupMuxJobConnections();
}

MuxJob::~MuxJob() {
}

void
MuxJob::setupMuxJobConnections() {
  auto p = p_func();

  connect(&p->process, &QProcess::readyReadStandardOutput,                                              this, &MuxJob::readAvailable);
  connect(&p->process, static_cast<void (QProcess::*)(int, QProcess::ExitStatus)>(&QProcess::finished), this, &MuxJob::processFinished);
  connect(&p->process, &QProcess::errorOccurred,                                                        this, &MuxJob::processError);
}

void
MuxJob::abort() {
  auto p = p_func();

  if (p->aborted || (QProcess::NotRunning == p->process.state()))
    return;

  p->aborted = true;
  p->process.close();
}

void
MuxJob::start() {
  auto p = p_func();
  p->aborted = false;
  p->bytesRead.clear();

  setStatus(Job::Running);
  setProgress(0);

  // Queued jobs with incomplete inputs fail at execution time rather than
  // silently recovering partial downloads without foreground consent.
  if (auto error = firstIncompleteInputError(*p->config); !error.isEmpty()) {
    failToStart(error);
    return;
  }

  auto options = p->config->buildMkvmergeOptions().effectiveOptions(Util::EscapeJSON);
  p->output = std::make_unique<Merge::MuxOutput>();
  if (auto error = p->output->prepare(*p->config, options, p->workingDirectory); !error.isEmpty()) {
    failToStart(error);
    return;
  }

  auto mkvmergeExe = Util::Settings::get().actualMkvmergeExe();
  if ((mkvmergeExe.contains(QLatin1Char{'/'}) || mkvmergeExe.contains(QLatin1Char{'\\'})) && QFileInfo{mkvmergeExe}.isRelative())
    mkvmergeExe = QFileInfo{mkvmergeExe}.absoluteFilePath();

  p->process.setWorkingDirectory({});
  if (!p->workingDirectory.isEmpty()) {
    if (QDir{p->workingDirectory}.exists())
      p->process.setWorkingDirectory(p->workingDirectory);
    else if (!Merge::activeAdditionalOptionTokens(*p->config).isEmpty()) {
      failToStart(QY("The job's working directory does not exist: %1").arg(p->workingDirectory));
      return;
    }
  }

  try {
    p->settingsFile = Util::OptionFile::createTemporary("MKVToolNix-GUI-MuxJob", options);
    saveQueueFile();
  } catch (Util::ProcessX const &ex) {
    failToStart(Q(ex.what()));
    return;
  }
  p->process.start(mkvmergeExe, QStringList{} << "--gui-mode" << QString{"@%1"}.arg(p->settingsFile->fileName()), QIODevice::ReadOnly);
}

void
MuxJob::processBytesRead() {
  auto p = p_func();

  p->bytesRead.replace("\r\n", "\n").replace('\r', '\n');

  int start = 0, numRead = p->bytesRead.size();

  while (start < numRead) {
    auto pos = p->bytesRead.indexOf('\n', start);
    if (-1 == pos)
      break;

    processLine(QString::fromUtf8(p->bytesRead.mid(start, pos - start)));

    start = pos + 1;
  }

  p->bytesRead.remove(0, start);
}

void
MuxJob::processLine(QString const &rawLine) {
  auto line = rawLine;

  line.replace(QRegularExpression{"[\r\n]+"}, "");

  if (line.startsWith("#GUI#warning ")) {
    line.replace(QRegularExpression{"^#GUI#warning *"}, "");
    Q_EMIT lineRead(line, WarningLine);
    return;
  }

  if (line.startsWith("#GUI#error ")) {
    line.replace(QRegularExpression{"^#GUI#error *"}, "");
    Q_EMIT lineRead(line, ErrorLine);
    return;
  }

  if (line.startsWith("#GUI#begin_scanning_playlists")) {
    Q_EMIT startedScanningPlaylists();
    return;
  }

  if (line.startsWith("#GUI#end_scanning_playlists")) {
    Q_EMIT finishedScanningPlaylists();
    return;
  }

  auto matches = QRegularExpression{"^#GUI#progress\\s+(\\d+)%"}.match(line);
  if (matches.hasMatch()) {
    setProgress(matches.captured(1).toUInt());
    return;
  }

  Q_EMIT lineRead(line, InfoLine);
}

void
MuxJob::readAvailable() {
  auto p = p_func();

  p->bytesRead += p->process.readAllStandardOutput();
  processBytesRead();
}

void
MuxJob::processFinished(int exitCode,
                        QProcess::ExitStatus exitStatus) {
  auto p = p_func();

  readAvailable();
  if (!p->bytesRead.isEmpty())
    processLine(QString::fromUtf8(p->bytesRead));

  p->exitCode = exitCode;
  auto status = p->aborted                         ? Job::Aborted
              : QProcess::NormalExit != exitStatus ? Job::Failed
              : 0 == exitCode                      ? Job::DoneOk
              : 1 == exitCode                      ? Job::DoneWarnings
              :                                      Job::Failed;

  if (p->output && ((status == Job::DoneOk) || (status == Job::DoneWarnings))) {
    if (!p->output->publish(!Util::Settings::get().m_warnBeforeOverwriting, p->approvedOutputFiles, [this, &status](QString const &message, bool warning) {
          Q_EMIT lineRead(message, warning ? WarningLine : ErrorLine);
          if (warning)
            status = Job::DoneWarnings;
        })) {
      status = Job::Failed;
      p->exitCode = 2;
    }
  }
  p->output.reset();
  p->settingsFile.reset();
  setStatus(status);

  if (p->quitAfterFinished)
    QTimer::singleShot(0, MainWindow::get(), []() { MainWindow::get()->close(); });
}

void
MuxJob::processError(QProcess::ProcessError error) {
  if (QProcess::FailedToStart == error)
    failToStart(QY("The mkvmerge executable was not found."));
}

void
MuxJob::failToStart(QString const &message) {
  auto p = p_func();
  p->output.reset();
  p->settingsFile.reset();
  p->exitCode = 2;
  Q_EMIT lineRead(message, ErrorLine);
  setStatus(Job::Failed);
}

void
MuxJob::maybeRemoveOutputFile() {
  // An aborted or failed mux only wrote into the staging directory. A file at
  // the destination may belong to someone else or be the last good output.
}

QString
MuxJob::destinationFileName()
  const {
  return p_func()->config->m_destination;
}

QString
MuxJob::displayableType()
  const {
  return QY("Multiplex job");
}

QString
MuxJob::displayableDescription()
  const {
  QFileInfo info{p_func()->config->m_destination};
  return QY("Multiplexing to file \"%1\" in directory \"%2\"").arg(info.fileName()).arg(QDir::toNativeSeparators(info.dir().path()));
}

bool
MuxJob::isEditable()
  const {
  return true;
}

void
MuxJob::saveJobInternal(Util::ConfigFile &settings)
  const {
  auto p = p_func();

  settings.setValue("jobType", "MuxJob");
  settings.setValue("aborted", p->aborted);
  settings.setValue("approvedOutputFiles", p->approvedOutputFiles);
  if (!p->workingDirectory.isEmpty())
    settings.setValue("workingDirectory", p->workingDirectory);

  settings.beginGroup("muxConfig");
  p->config->save(settings);
  settings.endGroup();
}

JobPtr
MuxJob::loadMuxJob(Util::ConfigFile &settings) {
  auto config = std::make_shared<Merge::MuxConfig>();

  settings.beginGroup("muxConfig");
  config->load(settings);
  settings.endGroup();

  auto job               = std::make_shared<MuxJob>(PendingManual, config);
  job->p_func()->aborted = settings.value("aborted", false).toBool();
  job->p_func()->workingDirectory = settings.value("workingDirectory").toString();
  job->setApprovedOutputFiles(settings.value("approvedOutputFiles").toList());
  job->loadJobBasis(settings);

  return std::static_pointer_cast<Job>(job);
}

Merge::MuxConfig const &
MuxJob::config()
  const {
  auto p = p_func();

  Q_ASSERT(!!p->config);
  return *p->config;
}

void
MuxJob::setApprovedOutputFiles(QVariantList const &files) {
  p_func()->approvedOutputFiles = files;
}

void
MuxJob::runProgramSetupVariables(ProgramRunner::VariableMap &variables)
  const{
  Job::runProgramSetupVariables(variables);
  config().runProgramSetupVariables(variables);
}

}
