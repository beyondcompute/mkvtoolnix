#include "common/common_pch.h"

#include <QDir>
#include <QFile>
#include <QFileInfo>
#include <QProcess>
#include <QRegularExpression>
#include <QTemporaryDir>
#include <QUuid>

#if !defined(SYS_WINDOWS)
# include <csignal>
# include <sys/types.h>
#endif

#include <algorithm>

#include <matroska/KaxSemantic.h>
#include <matroska/KaxTrackEntryData.h>
#include <matroska/KaxTracks.h>

#include "common/ebml.h"
#include "common/kax_analyzer.h"
#include "common/qt.h"
#include "mkvtoolnix-core/attachments.h"
#include "mkvtoolnix-core/subtitle_extractor.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/settings.h"

namespace mtx::gui::Core {

std::optional<QString>
subtitleExtensionFor(QString const &codec,
                     QString const &codecId) {
  auto const id = codecId.trimmed().toUpper();
  if ((id == Q("S_TEXT/UTF8")) || (id == Q("S_TEXT/ASCII")))
    return Q("srt");
  if ((id == Q("S_TEXT/SSA")) || (id == Q("S_SSA")))
    return Q("ssa");
  if ((id == Q("S_TEXT/ASS")) || (id == Q("S_ASS")))
    return Q("ass");
  if (id == Q("S_TEXT/WEBVTT"))
    return Q("vtt");
  if (id == Q("S_TEXT/USF"))
    return Q("usf");

  if ((codec == Q("SubRip/SRT")) || (codec == Q("Timed Text")))
    return Q("srt");
  if (codec == Q("SubStationAlpha"))
    return Q("ass");
  if (codec == Q("WebVTT"))
    return Q("vtt");
  if (codec == Q("UniversalSubtitleFormat"))
    return Q("usf");

  return {};
}

std::optional<QString>
extractableSubtitleExtension(Merge::Track const &track,
                             QString *reason) {
  if (!track.isRegular() || !track.isSubtitles()) {
    if (reason)
      *reason = Q("only regular subtitle tracks can be extracted");
    return {};
  }

  if (track.isAppended()) {
    if (reason)
      *reason = Q("appended subtitle tracks cannot be extracted individually");
    return {};
  }

  if (!track.m_file) {
    if (reason)
      *reason = Q("that subtitle track belongs to no source file");
    return {};
  }

  auto const fileType = track.m_file->m_type;
  if ((fileType == mtx::file_type_e::srt)
      || (fileType == mtx::file_type_e::ssa)
      || (fileType == mtx::file_type_e::usf)
      || (fileType == mtx::file_type_e::webvtt)
      || (fileType == mtx::file_type_e::microdvd)) {
    if (reason)
      *reason = Q("standalone subtitle files cannot be extracted");
    return {};
  }

  auto const codecId = track.m_properties.value(Q("codec_id")).toString();
  if (auto ext = subtitleExtensionFor(track.m_codec, codecId); ext)
    return ext;

  if (reason)
    *reason = Q("subtitle codec '%1' is not extractable as text").arg(track.m_codec);
  return {};
}

namespace {

void
reportLine(MuxOutcome &outcome,
           MuxCallbacks const &callbacks,
           QString const &text,
           char kind) {
  outcome.output << text;
  if (kind == 'w') {
    ++outcome.warnings;
    outcome.warningLines << text;
    if (outcome.status == MuxOutcome::Status::DoneOk)
      outcome.status = MuxOutcome::Status::DoneWarnings;
  } else if (kind == 'e') {
    ++outcome.errors;
    outcome.errorLines << text;
    outcome.status = MuxOutcome::Status::Failed;
  }

  if (callbacks.line)
    callbacks.line(text, kind);
}

void
processToolLine(QString const &rawLine,
                unsigned progressBase,
                unsigned progressSpan,
                MuxOutcome &outcome,
                MuxCallbacks const &callbacks) {
  auto line = rawLine;
  line.replace(QRegularExpression{Q("[\r\n]+")}, Q(""));
  if (line.isEmpty())
    return;

  if (line.startsWith(Q("#GUI#warning "))) {
    line.replace(QRegularExpression{Q("^#GUI#warning *")}, Q(""));
    reportLine(outcome, callbacks, line, 'w');
    return;
  }

  if (line.startsWith(Q("#GUI#error "))) {
    line.replace(QRegularExpression{Q("^#GUI#error *")}, Q(""));
    reportLine(outcome, callbacks, line, 'e');
    return;
  }

  if (line.startsWith(Q("#GUI#begin_scanning_playlists")) || line.startsWith(Q("#GUI#end_scanning_playlists")))
    return;

  auto match = QRegularExpression{Q("^#GUI#progress\\s+(\\d+)%")}.match(line);
  if (match.hasMatch()) {
    if (callbacks.progress) {
      auto raw     = std::min<unsigned>(match.captured(1).toUInt(), 100);
      auto scaled  = progressBase + (raw * progressSpan) / 100;
      callbacks.progress(std::min<unsigned>(scaled, 100));
    }
    return;
  }

  // mkvextract emits "Warning: ..." and "Error: ..." without #GUI# prefixes
  // on stdout when a line is emitted outside the GUI wrapper.
  if (line.startsWith(Q("Warning: "), Qt::CaseInsensitive)) {
    reportLine(outcome, callbacks, line, 'w');
    return;
  }
  if (line.startsWith(Q("Error: "), Qt::CaseInsensitive)) {
    reportLine(outcome, callbacks, line, 'e');
    return;
  }

  reportLine(outcome, callbacks, line, 'i');
}

MuxOutcome::Status
runToolProcess(QString const &toolName,
               QString const &executable,
               QStringList const &arguments,
               unsigned progressBase,
               unsigned progressSpan,
               MuxOutcome &outcome,
               MuxCallbacks const &callbacks) {
  QProcess process;
  process.start(executable, arguments, QIODevice::ReadOnly);

  if (!process.waitForStarted(-1)) {
    reportLine(outcome, callbacks, Q("The %1 executable was not found.").arg(toolName), 'e');
    return MuxOutcome::Status::Failed;
  }

  if (callbacks.progress)
    callbacks.progress(progressBase);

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

      processToolLine(QString::fromUtf8(pending.left(idx)), progressBase, progressSpan, outcome, callbacks);
      pending.remove(0, idx + 1);
    }

    if (flush && !pending.isEmpty()) {
      processToolLine(QString::fromUtf8(pending), progressBase, progressSpan, outcome, callbacks);
      pending.clear();
    }
  };

  QObject::connect(&process, &QProcess::readyReadStandardError, &process, [&process, &appendStderr]() {
    appendStderr(process.readAllStandardError());
  });

  auto aborted = false;
  while (true) {
    if (callbacks.stopping && callbacks.stopping()) {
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
        reportLine(outcome, callbacks, Q("%1 terminated unexpectedly (crashed or killed by signal).").arg(toolName), 'e');
        for (auto const &line : stderrLines)
          reportLine(outcome, callbacks, line, 'e');
      } else if (!stderrLines.isEmpty()) {
        for (auto const &line : stderrLines)
          reportLine(outcome, callbacks, line, 'e');
      } else {
        reportLine(outcome, callbacks, Q("%1 exited with code %2.").arg(toolName).arg(outcome.exitCode), 'e');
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

bool
publishExtractedFile(QString const &stagedPath,
                     QString const &destination,
                     QString const &backupPath,
                     bool overwrite,
                     QStringList const &protectedPaths,
                     MuxOutcome &outcome,
                     MuxCallbacks const &callbacks) {
  if (!QFileInfo::exists(stagedPath)) {
    reportLine(outcome, callbacks, Q("Extraction produced no output file."), 'e');
    return false;
  }

  QFileInfo info{destination};
  auto exists = info.exists() || info.isSymLink();

  if (Merge::isSourcePath(destination, protectedPaths)) {
    reportLine(outcome, callbacks, Q("The destination would overwrite a source file: %1").arg(destination), 'e');
    return false;
  }

  if (exists && (!overwrite || (!info.isFile() && !info.isSymLink()) || info.isDir())) {
    reportLine(outcome, callbacks, Q("The destination already exists: %1").arg(destination), 'e');
    return false;
  }

  if (exists && !QFile::rename(destination, backupPath)) {
    reportLine(outcome, callbacks, Q("The file could not be moved into place: %1").arg(destination), 'e');
    return false;
  }

  if (!QFile::rename(stagedPath, destination)) {
    reportLine(outcome, callbacks, Q("The file could not be moved into place: %1").arg(destination), 'e');
    if (exists && !QFile::rename(backupPath, destination))
      reportLine(outcome, callbacks, Q("The previous output could not be restored and is still available at: %1").arg(backupPath), 'e');

    return false;
  }

  if (exists)
    QFile::remove(backupPath);

  return true;
}

bool
verifyMatroskaSubtitleTrack(QString const &fileName,
                            int64_t trackId,
                            uint64_t expectedUid,
                            QString const &expectedExtension,
                            QString &error) {
  if (trackId < 0) {
    error = Q("Invalid subtitle track ID %1.").arg(trackId);
    return false;
  }

  try {
    auto analyzer = std::make_shared<kax_analyzer_c>(to_utf8(fileName));
    auto ok = analyzer->set_parse_mode(kax_analyzer_c::parse_mode_fast)
                .set_open_mode(libebml::MODE_READ)
                .set_throw_on_error(true)
                .process();
    if (!ok) {
      error = Q("%1 could not be read").arg(fileName);
      return false;
    }

    auto element = analyzer->read_all(EBML_INFO(libmatroska::KaxTracks));
    auto tracks  = dynamic_cast<libmatroska::KaxTracks *>(element.get());
    if (!tracks) {
      error = Q("Track ID %1 no longer exists in %2; reopen the file to refresh its tracks.").arg(trackId).arg(fileName);
      return false;
    }

    int64_t ordinal = -1;
    libmatroska::KaxTrackEntry *matched{};
    for (auto const &child : *tracks) {
      auto entry = dynamic_cast<libmatroska::KaxTrackEntry *>(child);
      if (!entry)
        continue;
      if (++ordinal == trackId) {
        matched = entry;
        break;
      }
    }

    if (!matched) {
      error = Q("Track ID %1 no longer exists in %2; reopen the file to refresh its tracks.").arg(trackId).arg(fileName);
      return false;
    }

    auto const trackType = find_child_value<libmatroska::KaxTrackType>(*matched, 0u);
    if (trackType != track_subtitle) {
      error = Q("Track ID %1 in %2 is no longer a subtitle track; reopen the file to refresh its tracks.").arg(trackId).arg(fileName);
      return false;
    }

    auto const codecId   = Q(find_child_value<libmatroska::KaxCodecID>(*matched));
    auto const actualExt = subtitleExtensionFor({}, codecId);
    if (!actualExt || (!expectedExtension.isEmpty() && (actualExt->compare(expectedExtension, Qt::CaseInsensitive) != 0))) {
      error = Q("Track ID %1 in %2 no longer matches the expected subtitle codec (%3); reopen the file to refresh its tracks.")
                .arg(trackId).arg(fileName, expectedExtension.isEmpty() ? codecId : expectedExtension);
      return false;
    }

    auto const actualUid = find_child_value<libmatroska::KaxTrackUID>(*matched, uint64_t{0});
    if ((expectedUid != 0) && (actualUid != 0) && (actualUid != expectedUid)) {
      error = Q("Track ID %1 in %2 changed (track UID mismatch); reopen the file to refresh its tracks.").arg(trackId).arg(fileName);
      return false;
    }

    return true;
  } catch (std::exception const &ex) {
    error = QString::fromUtf8(ex.what());
    return false;
  } catch (...) {
    error = Q("%1 could not be inspected").arg(fileName);
    return false;
  }
}

} // namespace

MuxOutcome
runExtraction(ExtractJob const &job,
              MuxCallbacks const &callbacks) {
  MuxOutcome outcome;

  if (job.sourceFiles.isEmpty()) {
    reportLine(outcome, callbacks, Q("No source file was supplied for extraction."), 'e');
    return outcome;
  }

  if (job.destination.trimmed().isEmpty()) {
    reportLine(outcome, callbacks, Q("No output path was specified."), 'e');
    return outcome;
  }

  auto const resolvedDest = Merge::resolvePathParts(job.destination);
  if (!resolvedDest.parentResolved || !QFileInfo{resolvedDest.parentPath}.isDir()) {
    reportLine(outcome, callbacks, Q("Output folder does not exist: %1").arg(resolvedDest.parentPath), 'e');
    return outcome;
  }
  QDir parentDir{resolvedDest.parentPath};

  QFileInfo destInfo{resolvedDest.path};
  if (resolvedDest.fileName.isEmpty() || destInfo.isDir()) {
    reportLine(outcome, callbacks, Q("The destination is a directory: %1").arg(resolvedDest.path), 'e');
    return outcome;
  }

  if (Merge::isSourcePath(resolvedDest.path, job.protectedPaths)) {
    reportLine(outcome, callbacks, Q("The destination would overwrite a source file: %1").arg(resolvedDest.path), 'e');
    return outcome;
  }

  if ((destInfo.exists() || destInfo.isSymLink()) && !job.overwrite) {
    reportLine(outcome, callbacks, Q("The destination already exists: %1").arg(resolvedDest.path), 'e');
    return outcome;
  }

  QTemporaryDir stage{parentDir.filePath(Q(".mkvtoolnix-core-extract-XXXXXX"))};
  if (!stage.isValid()) {
    reportLine(outcome, callbacks, Q("Could not create staging directory in %1: %2").arg(parentDir.absolutePath(), stage.errorString()), 'e');
    return outcome;
  }

  auto stagedPath = stage.filePath(resolvedDest.fileName);
  auto mkvextract = Util::Settings::exeWithPath(Q("mkvextract"));

  // Start optimistically so stage helpers preserve DoneWarnings across stages.
  outcome.status = MuxOutcome::Status::DoneOk;

  QStringList normalizedSources;
  normalizedSources.reserve(job.sourceFiles.size());
  for (auto const &src : job.sourceFiles)
    normalizedSources << Merge::resolvePathPreservingLeaf(src);

  auto const &normalizedDestination = resolvedDest.path;

  auto bridgeWithMkvmerge = [&](QStringList const &bridgeFlags,
                                QString const &scratchMkv,
                                unsigned progressBase,
                                unsigned progressSpan) {
    QStringList args{
      Q("--gui-mode"), Q("--engage"), Q("keep_mp4_global_min_timestamp"),
      Q("-o"), scratchMkv,
    };
    args << bridgeFlags << Q("(") << normalizedSources << Q(")");

    return runToolProcess(Q("mkvmerge"),
                          Util::Settings::get().actualMkvmergeExe(),
                          args,
                          progressBase, progressSpan, outcome, callbacks);
  };

  switch (job.kind) {
    case ExtractAssetKind::Subtitle: {
      if (job.directMatroska) {
        QString verifyError;
        if (!verifyMatroskaSubtitleTrack(normalizedSources.first(), job.trackId, job.expectedTrackUid, job.expectedSubtitleExtension, verifyError)) {
          reportLine(outcome, callbacks, verifyError, 'e');
          return outcome;
        }
        auto status = runToolProcess(Q("mkvextract"),
                                     mkvextract,
                                     {normalizedSources.first(), Q("tracks"), Q("--gui-mode"), Q("%1:%2").arg(job.trackId).arg(stagedPath)},
                                     0, 100, outcome, callbacks);
        if ((status == MuxOutcome::Status::Failed) || (status == MuxOutcome::Status::Aborted))
          return outcome;
      } else {
        auto scratchMkv = stage.filePath(Q("scratch.mkv"));
        auto stage1 = bridgeWithMkvmerge({
          Q("--no-video"), Q("--no-audio"), Q("--no-buttons"),
          Q("--no-chapters"), Q("--no-global-tags"), Q("--no-track-tags"), Q("--no-attachments"),
          Q("--subtitle-tracks"), QString::number(job.trackId),
        }, scratchMkv, 0, 50);
        if ((stage1 == MuxOutcome::Status::Failed) || (stage1 == MuxOutcome::Status::Aborted))
          return outcome;

        if (callbacks.stopping && callbacks.stopping()) {
          outcome.status = MuxOutcome::Status::Aborted;
          return outcome;
        }

        QString verifyError;
        if (!verifyMatroskaSubtitleTrack(scratchMkv, 0, 0, job.expectedSubtitleExtension, verifyError)) {
          reportLine(outcome, callbacks, verifyError, 'e');
          return outcome;
        }

        auto stage2 = runToolProcess(Q("mkvextract"),
                                     mkvextract,
                                     {scratchMkv, Q("tracks"), Q("--gui-mode"), Q("0:%1").arg(stagedPath)},
                                     50, 50, outcome, callbacks);
        if ((stage2 == MuxOutcome::Status::Failed) || (stage2 == MuxOutcome::Status::Aborted))
          return outcome;
      }
      break;
    }

    case ExtractAssetKind::Chapters: {
      if (job.directMatroska) {
        auto status = runToolProcess(Q("mkvextract"),
                                     mkvextract,
                                     {normalizedSources.first(), Q("chapters"), Q("--gui-mode"), stagedPath},
                                     0, 100, outcome, callbacks);
        if ((status == MuxOutcome::Status::Failed) || (status == MuxOutcome::Status::Aborted))
          return outcome;
      } else {
        auto scratchMkv = stage.filePath(Q("scratch.mkv"));
        auto stage1 = bridgeWithMkvmerge({
          Q("--no-video"), Q("--no-audio"), Q("--no-subtitles"), Q("--no-buttons"),
          Q("--no-global-tags"), Q("--no-track-tags"), Q("--no-attachments"),
        }, scratchMkv, 0, 50);
        if ((stage1 == MuxOutcome::Status::Failed) || (stage1 == MuxOutcome::Status::Aborted))
          return outcome;

        if (callbacks.stopping && callbacks.stopping()) {
          outcome.status = MuxOutcome::Status::Aborted;
          return outcome;
        }

        auto stage2 = runToolProcess(Q("mkvextract"),
                                     mkvextract,
                                     {scratchMkv, Q("chapters"), Q("--gui-mode"), stagedPath},
                                     50, 50, outcome, callbacks);
        if ((stage2 == MuxOutcome::Status::Failed) || (stage2 == MuxOutcome::Status::Aborted))
          return outcome;
      }

      if (!QFileInfo{stagedPath}.isFile() || (QFileInfo{stagedPath}.size() == 0)) {
        reportLine(outcome, callbacks, Q("Source file contains no extractable chapters."), 'e');
        return outcome;
      }
      break;
    }

    case ExtractAssetKind::Attachment: {
      QString err;
      bool notFound{};
      bool extractedDirectly = job.directMatroska
                            && extractRawAttachment(normalizedSources.first(),
                                                    job.attachmentUid,
                                                    job.attachmentOrdinal,
                                                    stagedPath,
                                                    err,
                                                    &notFound);
      if (extractedDirectly) {
        if (callbacks.progress)
          callbacks.progress(100);
      } else if (job.directMatroska && (!notFound || !job.allowVorbisBridge)) {
        reportLine(outcome, callbacks, err, 'e');
        return outcome;
      } else {
        auto scratchMkv = stage.filePath(Q("scratch.mkv"));
        auto stage1 = bridgeWithMkvmerge({
          Q("--no-video"), Q("--no-audio"), Q("--no-subtitles"), Q("--no-buttons"),
          Q("--no-chapters"), Q("--no-global-tags"), Q("--no-track-tags"),
          Q("--attachments"), QString::number(job.trackId),
        }, scratchMkv, 0, 80);
        if ((stage1 == MuxOutcome::Status::Failed) || (stage1 == MuxOutcome::Status::Aborted))
          return outcome;

        if (callbacks.stopping && callbacks.stopping()) {
          outcome.status = MuxOutcome::Status::Aborted;
          return outcome;
        }

        err.clear();
        if (!extractRawAttachment(scratchMkv, 0, 1, stagedPath, err)) {
          reportLine(outcome, callbacks, err, 'e');
          return outcome;
        }
        if (callbacks.progress)
          callbacks.progress(100);
      }
      break;
    }
  }

  if (callbacks.stopping && callbacks.stopping()) {
    outcome.status = MuxOutcome::Status::Aborted;
    return outcome;
  }

  auto backupPath = parentDir.filePath(Q(".mkvtoolnix-core-extract-backup-%1").arg(QUuid::createUuid().toString(QUuid::WithoutBraces)));
  if (!publishExtractedFile(stagedPath, normalizedDestination, backupPath, job.overwrite, job.protectedPaths, outcome, callbacks))
    outcome.status = MuxOutcome::Status::Failed;

  return outcome;
}

MuxOutcome
runSubtitleExtraction(SubtitleExtractJob const &job,
                      MuxCallbacks const &callbacks) {
  return runExtraction(ExtractJob{
    ExtractAssetKind::Subtitle,
    job.sourceFiles,
    job.trackId,
    0,
    0,
    false,
    job.destination,
    job.directMatroska,
    job.overwrite,
    job.protectedPaths,
  }, callbacks);
}

}
