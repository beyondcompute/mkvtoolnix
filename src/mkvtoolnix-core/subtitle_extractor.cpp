#include "common/common_pch.h"

#include <QDir>
#include <QFile>
#include <QFileInfo>
#include <QTemporaryDir>
#include <QUuid>

#include <algorithm>

#include <matroska/KaxSemantic.h>
#include <matroska/KaxTrackEntryData.h>
#include <matroska/KaxTracks.h>

#include "common/ebml.h"
#include "common/kax_analyzer.h"
#include "common/qt.h"
#include "mkvtoolnix-core/attachments.h"
#include "mkvtoolnix-core/subtitle_extractor.h"
#include "mkvtoolnix-core/tool_process.h"
#include "mkvtoolnix-core/track_binding.h"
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

std::optional<SubtitleExtractSpec>
extractableSubtitleSpec(Merge::Track const &track,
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
  auto const ext = (fileType == mtx::file_type_e::matroska && !codecId.isEmpty())
                     ? subtitleExtensionFor({}, codecId)
                     : subtitleExtensionFor(track.m_codec, codecId);
  if (ext) {
    if ((fileType != mtx::file_type_e::matroska) && (track.m_codec == Q("SubStationAlpha")))
      return SubtitleExtractSpec{*ext, {Q("ass"), Q("ssa")}};
    return SubtitleExtractSpec{*ext, {*ext}};
  }

  if (reason)
    *reason = Q("subtitle codec '%1' is not extractable as text").arg(track.m_codec);
  return {};
}

namespace {

bool
publishExtractedFile(QString const &stagedPath,
                     QString const &destination,
                     QString const &backupPath,
                     bool overwrite,
                     QStringList const &protectedPaths,
                     MuxOutcome &outcome,
                     MuxCallbacks const &callbacks) {
  if (!QFileInfo::exists(stagedPath)) {
    reportToolLine(outcome, callbacks, Q("Extraction produced no output file."), 'e');
    return false;
  }

  QFileInfo info{destination};
  auto exists = info.exists() || info.isSymLink();

  if (Merge::isSourcePath(destination, protectedPaths)) {
    reportToolLine(outcome, callbacks, Q("The destination would overwrite a source file: %1").arg(destination), 'e');
    return false;
  }

  if (exists && (!overwrite || (!info.isFile() && !info.isSymLink()) || info.isDir())) {
    reportToolLine(outcome, callbacks, Q("The destination already exists: %1").arg(destination), 'e');
    return false;
  }

  if (exists && !QFile::rename(destination, backupPath)) {
    reportToolLine(outcome, callbacks, Q("The file could not be moved into place: %1").arg(destination), 'e');
    return false;
  }

  if (!QFile::rename(stagedPath, destination)) {
    reportToolLine(outcome, callbacks, Q("The file could not be moved into place: %1").arg(destination), 'e');
    if (exists && !QFile::rename(backupPath, destination))
      reportToolLine(outcome, callbacks, Q("The previous output could not be restored and is still available at: %1").arg(backupPath), 'e');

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
                            SubtitleExtractSpec const &expectedSpec,
                            QString &error) {
  QString actualCodecId;
  if (!verifyMatroskaTrackBinding(fileName,
                                  trackId,
                                  Merge::TrackType::Subtitles,
                                  {},
                                  expectedUid,
                                  error,
                                  &actualCodecId))
    return false;

  if (!expectedSpec.acceptedExtensions.isEmpty()) {
    auto const actualExt = subtitleExtensionFor({}, actualCodecId);
    auto const matched = actualExt && std::any_of(expectedSpec.acceptedExtensions.cbegin(),
                                                  expectedSpec.acceptedExtensions.cend(),
                                                  [&](auto const &ext) {
                                                    return actualExt->compare(ext, Qt::CaseInsensitive) == 0;
                                                  });
    if (!matched) {
      error = Q("Track ID %1 in %2 no longer matches the expected subtitle codec (%3); reopen the file to refresh its tracks.")
                .arg(trackId).arg(fileName, expectedSpec.defaultExtension);
      return false;
    }
  }

  return true;
}

} // namespace

MuxOutcome
runExtraction(ExtractJob const &job,
              MuxCallbacks const &callbacks) {
  MuxOutcome outcome;

  if (job.sourceFiles.isEmpty()) {
    reportToolLine(outcome, callbacks, Q("No source file was supplied for extraction."), 'e');
    return outcome;
  }

  if (job.destination.trimmed().isEmpty()) {
    reportToolLine(outcome, callbacks, Q("No output path was specified."), 'e');
    return outcome;
  }

  auto const resolvedDest = Merge::resolvePathParts(job.destination);
  if (!resolvedDest.parentResolved || !QFileInfo{resolvedDest.parentPath}.isDir()) {
    reportToolLine(outcome, callbacks, Q("Output folder does not exist: %1").arg(resolvedDest.parentPath), 'e');
    return outcome;
  }
  QDir parentDir{resolvedDest.parentPath};

  QFileInfo destInfo{resolvedDest.path};
  if (resolvedDest.fileName.isEmpty() || destInfo.isDir()) {
    reportToolLine(outcome, callbacks, Q("The destination is a directory: %1").arg(resolvedDest.path), 'e');
    return outcome;
  }

  if (Merge::isSourcePath(resolvedDest.path, job.protectedPaths)) {
    reportToolLine(outcome, callbacks, Q("The destination would overwrite a source file: %1").arg(resolvedDest.path), 'e');
    return outcome;
  }

  if ((destInfo.exists() || destInfo.isSymLink()) && !job.overwrite) {
    reportToolLine(outcome, callbacks, Q("The destination already exists: %1").arg(resolvedDest.path), 'e');
    return outcome;
  }

  QTemporaryDir stage{parentDir.filePath(Q(".mkvtoolnix-core-extract-XXXXXX"))};
  if (!stage.isValid()) {
    reportToolLine(outcome, callbacks, Q("Could not create staging directory in %1: %2").arg(parentDir.absolutePath(), stage.errorString()), 'e');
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

    return runToolProcess({Q("mkvmerge"),
                           Util::Settings::get().actualMkvmergeExe(),
                           args,
                           {},
                           progressBase,
                           progressSpan,
                           true,
                           true},
                          outcome, callbacks);
  };

  auto extractSucceeded = std::visit([&](auto const &target) -> bool {
    using Target = std::decay_t<decltype(target)>;

    if constexpr (std::is_same_v<Target, SubtitleExtractTarget>) {
      if (job.directMatroska) {
        QString verifyError;
        if (!verifyMatroskaSubtitleTrack(normalizedSources.first(), target.trackId, target.expectedTrackUid, target.expectedSpec, verifyError)) {
          reportToolLine(outcome, callbacks, verifyError, 'e');
          return false;
        }
        auto status = runToolProcess({Q("mkvextract"),
                                      mkvextract,
                                      {normalizedSources.first(), Q("tracks"), Q("--gui-mode"), Q("%1:%2").arg(target.trackId).arg(stagedPath)},
                                      {},
                                      0, 100, true, true},
                                     outcome, callbacks);
        if ((status == MuxOutcome::Status::Failed) || (status == MuxOutcome::Status::Aborted))
          return false;
      } else {
        auto scratchMkv = stage.filePath(Q("scratch.mkv"));
        auto stage1 = bridgeWithMkvmerge({
          Q("--no-video"), Q("--no-audio"), Q("--no-buttons"),
          Q("--no-chapters"), Q("--no-global-tags"), Q("--no-track-tags"), Q("--no-attachments"),
          Q("--subtitle-tracks"), QString::number(target.trackId),
        }, scratchMkv, 0, 50);
        if ((stage1 == MuxOutcome::Status::Failed) || (stage1 == MuxOutcome::Status::Aborted))
          return false;

        if (callbacks.stopping && callbacks.stopping()) {
          outcome.status = MuxOutcome::Status::Aborted;
          return false;
        }

        QString verifyError;
        if (!verifyMatroskaSubtitleTrack(scratchMkv, 0, 0, target.expectedSpec, verifyError)) {
          reportToolLine(outcome, callbacks, verifyError, 'e');
          return false;
        }

        auto stage2 = runToolProcess({Q("mkvextract"),
                                      mkvextract,
                                      {scratchMkv, Q("tracks"), Q("--gui-mode"), Q("0:%1").arg(stagedPath)},
                                      {},
                                      50, 50, true, true},
                                     outcome, callbacks);
        if ((stage2 == MuxOutcome::Status::Failed) || (stage2 == MuxOutcome::Status::Aborted))
          return false;
      }
      return true;
    } else if constexpr (std::is_same_v<Target, AttachmentExtractTarget>) {
      QString err;
      bool notFound{};
      bool extractedDirectly = job.directMatroska
                            && extractRawAttachment(normalizedSources.first(),
                                                    target.attachmentUid,
                                                    target.attachmentOrdinal,
                                                    stagedPath,
                                                    err,
                                                    &notFound);
      if (extractedDirectly) {
        if (callbacks.progress)
          callbacks.progress(100);
      } else if (job.directMatroska && (!notFound || !target.allowVorbisBridge)) {
        reportToolLine(outcome, callbacks, err, 'e');
        return false;
      } else {
        auto scratchMkv = stage.filePath(Q("scratch.mkv"));
        auto stage1 = bridgeWithMkvmerge({
          Q("--no-video"), Q("--no-audio"), Q("--no-subtitles"), Q("--no-buttons"),
          Q("--no-chapters"), Q("--no-global-tags"), Q("--no-track-tags"),
          Q("--attachments"), QString::number(target.trackId),
        }, scratchMkv, 0, 80);
        if ((stage1 == MuxOutcome::Status::Failed) || (stage1 == MuxOutcome::Status::Aborted))
          return false;

        if (callbacks.stopping && callbacks.stopping()) {
          outcome.status = MuxOutcome::Status::Aborted;
          return false;
        }

        err.clear();
        if (!extractRawAttachment(scratchMkv, 0, 1, stagedPath, err)) {
          reportToolLine(outcome, callbacks, err, 'e');
          return false;
        }
        if (callbacks.progress)
          callbacks.progress(100);
      }
      return true;
    } else {
      static_assert(std::is_same_v<Target, ChaptersExtractTarget>);
      if (job.directMatroska) {
        auto status = runToolProcess({Q("mkvextract"),
                                      mkvextract,
                                      {normalizedSources.first(), Q("chapters"), Q("--gui-mode"), stagedPath},
                                      {},
                                      0, 100, true, true},
                                     outcome, callbacks);
        if ((status == MuxOutcome::Status::Failed) || (status == MuxOutcome::Status::Aborted))
          return false;
      } else {
        auto scratchMkv = stage.filePath(Q("scratch.mkv"));
        auto stage1 = bridgeWithMkvmerge({
          Q("--no-video"), Q("--no-audio"), Q("--no-subtitles"), Q("--no-buttons"),
          Q("--no-global-tags"), Q("--no-track-tags"), Q("--no-attachments"),
        }, scratchMkv, 0, 50);
        if ((stage1 == MuxOutcome::Status::Failed) || (stage1 == MuxOutcome::Status::Aborted))
          return false;

        if (callbacks.stopping && callbacks.stopping()) {
          outcome.status = MuxOutcome::Status::Aborted;
          return false;
        }

        auto stage2 = runToolProcess({Q("mkvextract"),
                                      mkvextract,
                                      {scratchMkv, Q("chapters"), Q("--gui-mode"), stagedPath},
                                      {},
                                      50, 50, true, true},
                                     outcome, callbacks);
        if ((stage2 == MuxOutcome::Status::Failed) || (stage2 == MuxOutcome::Status::Aborted))
          return false;
      }

      if (!QFileInfo{stagedPath}.isFile() || (QFileInfo{stagedPath}.size() == 0)) {
        reportToolLine(outcome, callbacks, Q("Source file contains no extractable chapters."), 'e');
        return false;
      }
      return true;
    }
  }, job.target);

  if (!extractSucceeded)
    return outcome;

  if (callbacks.stopping && callbacks.stopping()) {
    outcome.status = MuxOutcome::Status::Aborted;
    return outcome;
  }

  auto backupPath = parentDir.filePath(Q(".mkvtoolnix-core-extract-backup-%1").arg(QUuid::createUuid().toString(QUuid::WithoutBraces)));
  if (!publishExtractedFile(stagedPath, normalizedDestination, backupPath, job.overwrite, job.protectedPaths, outcome, callbacks))
    outcome.status = MuxOutcome::Status::Failed;

  return outcome;
}

}
