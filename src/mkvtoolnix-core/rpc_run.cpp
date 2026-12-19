#include "common/common_pch.h"

#include <QFileInfo>
#include <QJsonArray>
#include <QJsonObject>
#include <QUuid>

#include <algorithm>
#include <utility>

#include "common/file_types.h"
#include "common/qt.h"
#include "mkvtoolnix-core/attachments.h"
#include "mkvtoolnix-core/chapters.h"
#include "mkvtoolnix-core/job_queue.h"
#include "mkvtoolnix-core/metadata_files.h"
#include "mkvtoolnix-core/mux_runner.h"
#include "mkvtoolnix-core/rpc.h"
#include "mkvtoolnix-core/rpc_internal.h"
#include "mkvtoolnix-core/subtitle_extractor.h"
#include "mkvtoolnix-core/tab_policy.h"
#include "mkvtoolnix-gui/merge/attachment.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"

namespace mtx::gui::Core {

namespace {

QJsonObject
describeJob(QueuedJob const &job) {
  QJsonObject object;
  object[Q("uuid")]        = job.uuid.toString(QUuid::WithoutBraces);
  object[Q("status")]      = describeStatus(job.status);
  object[Q("description")] = job.description;
  object[Q("progress")]    = static_cast<int>(job.progress);
  object[Q("exitCode")]    = job.exitCode;
  object[Q("warnings")]    = job.warnings.size();
  object[Q("errors")]      = job.errors.size();
  return object;
}

} // anonymous namespace

DispatchResult
Server::handleCommand(Rpc::Run const &command) {
  QJsonObject result;
  if (auto readinessError = checkReadyToMux(*m_session.config); readinessError)
    return DispatchResult::error(RpcError::InvalidParams, *readinessError);
  auto overwrite = command.overwrite;
  auto allowIncomplete = command.allowIncomplete;
  auto inputCheck = inspectMuxInputs(*m_session.config);
  if (!inputCheck.missingMessage.isEmpty())
    return DispatchResult::error(RpcError::IdentifyFailed, inputCheck.missingMessage);
  if (!allowIncomplete && !inputCheck.incompleteMessage.isEmpty())
    return DispatchResult::error(RpcError::IncompleteInput, inputCheck.incompleteMessage);

  auto verifiedMatroskaSources = std::make_shared<QList<TrackedMatroskaSource>>();
  QString bindingError;
  if (!captureAndVerifyMatroskaConfigBindings(*m_session.config, {}, *verifiedMatroskaSources, bindingError))
    return DispatchResult::error(RpcError::InvalidParams, bindingError);

  // Started rather than performed. A mux is minutes; a reply that took
  // minutes would stall every other request behind it, since the dispatch
  // loop reads one message at a time -- and a front-end that could not ask
  // anything meanwhile could not draw progress, or stop it.
  //
  // Same shape as merge.measure, for the same reason.
  // MuxConfig's copy constructor rebuilds the raw track pointers it owns.
  // Taking that deep copy on the dispatch thread means the worker never
  // observes a later request changing or replacing Session::config, even if
  // a new mutating method is added without being included in the guard above.
  auto config = std::make_shared<Merge::MuxConfig>(*m_session.config);

  if (!m_session.beginMuxing())
    return DispatchResult::error(RpcError::InvalidParams,
                                 m_session.extracting()
                                   ? Q("an extraction is already running")
                                   : Q("a mux is already running"));

  RpcDetail::launchWorker(m_session, [this, config, overwrite, allowIncomplete, verifiedMatroskaSources]() {
    MuxCallbacks callbacks;

    // Progress and output stream out as notifications while the mux runs.
    // That is the whole reason the framing carries a length rather than
    // relying on newlines -- mkvmerge output is arbitrary bytes and lands in
    // these messages verbatim -- and writeMessage takes the output lock, so
    // notifying from this thread is safe.
    callbacks.progress = [this](unsigned percent) {
      QJsonObject params;
      params[Q("percent")] = static_cast<int>(percent);
      notify(Q("merge.progress"), params);
    };
    callbacks.line = [this](QString const &text, char kind) {
      QJsonObject params;
      params[Q("text")] = text;
      params[Q("kind")] = kind == 'w' ? Q("warning") : kind == 'e' ? Q("error") : Q("info");
      notify(Q("merge.line"), params);
    };
    callbacks.stopping = [this]() { return m_session.stoppingMux(); };

    QJsonObject params;

    try {
      auto outcome = runMux(*config, callbacks, overwrite, {}, allowIncomplete, {}, verifiedMatroskaSources.get());

      params[Q("status")]   = outcome.describe();
      params[Q("exitCode")] = outcome.exitCode;
      params[Q("warnings")] = static_cast<int>(outcome.warnings);
      params[Q("errors")]   = static_cast<int>(outcome.errors);
      if (outcome.recoveredIncompleteInput)
        params[Q("recoveredIncompleteInput")] = true;

    } catch (std::exception const &error) {
      // An exception here would otherwise cross a thread boundary and take
      // the process with it, which is what a detached thread does with one.
      params[Q("status")] = Q("failed");
      params[Q("error")]  = Q(error.what());
    } catch (...) {
      params[Q("status")] = Q("failed");
      params[Q("error")]  = Q("the mux failed");
    }

    // Publish idle state before the client can see completion. Keep the
    // output lock across both so the next mux's progress cannot overtake it.
    notify(Q("merge.finished"), params, [this]() { m_session.endMuxing(); });
  }, [this]() { m_session.endMuxing(); });

  result[Q("started")] = true;
  return RpcDetail::committedEdit(m_session, result, true);
}
DispatchResult
Server::handleCommand(Rpc::Abort const &/*command*/) {
  QJsonObject result;
  if (!m_session.muxing())
    return DispatchResult::error(RpcError::InvalidParams, Q("nothing is running"));

  m_session.stopMuxing();
  result[Q("stopping")] = true;
  return RpcDetail::committedEdit(m_session, result, true);
}

DispatchResult
Server::handleCommand(Rpc::Extract const &command) {
  QJsonObject result;
  auto const &id      = command.track;
  auto const &rawPath = command.path;
  auto const overwrite = command.overwrite;

  if ((id == Q("chapters")) && hasStandaloneChapters(*m_session.config))
    return DispatchResult::error(RpcError::InvalidParams, Q("external chapters are already on disk"));
  if (id.startsWith(Q("small-cover-")))
    return DispatchResult::error(RpcError::InvalidParams, Q("generated cover thumbnails cannot be extracted"));
  auto isExternalAttachment = std::any_of(m_session.config->m_attachments.cbegin(),
                                          m_session.config->m_attachments.cend(),
                                          [&](auto const &attachment) { return RpcDetail::attachmentId(*attachment) == id; });
  if (isExternalAttachment)
    return DispatchResult::error(RpcError::InvalidParams, Q("external attachments are already on disk"));

  auto track = m_session.track(id);
  if (!track)
    return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));

  std::optional<ExtractTarget> extractTarget;
  if (track->isSubtitles()) {
    QString reason;
    auto expectedSpec = extractableSubtitleSpec(*track, &reason);
    if (!expectedSpec)
      return DispatchResult::error(RpcError::InvalidParams, reason);
    extractTarget = SubtitleExtractTarget{
      track->m_id,
      track->m_properties.value(Q("uid")).toULongLong(),
      *expectedSpec,
    };
  } else if (track->isAttachment()) {
    if (!track->m_file)
      return DispatchResult::error(RpcError::InvalidParams, Q("that attachment belongs to no source file"));
    extractTarget = AttachmentExtractTarget{
      track->m_id,
      track->m_properties.value(Q("uid")).toULongLong(),
      static_cast<uint64_t>(std::max<int64_t>(track->m_id, 0)),
      mayBeVorbisPictureAttachment(*track),
    };
  } else if (track->isChapters()) {
    if (!track->m_file)
      return DispatchResult::error(RpcError::InvalidParams, Q("that chapters row belongs to no source file"));
    extractTarget = ChaptersExtractTarget{};
  } else {
    return DispatchResult::error(RpcError::InvalidParams,
                                 Q("only text subtitles, embedded attachments, and embedded chapters can be extracted"));
  }

  // Check the source file and any additional parts before overwrite prompts or
  // worker launch so an incomplete download cannot replace a complete asset.
  bool const isSubtitleTarget = std::holds_alternative<SubtitleExtractTarget>(*extractTarget);
  auto checkExtent = [isSubtitleTarget](QString const &sourcePath) -> std::optional<QString> {
    auto extent = measureExtent(sourcePath);
    if (extent.isIncomplete())
      return describeIncompleteInput(sourcePath, extent)
           + Q(" ")
           + (isSubtitleTarget
                ? QY("Wait for the download to finish before extracting subtitles.")
                : QY("Wait for the download to finish before extracting."));
    return std::nullopt;
  };
  if (auto incompleteError = checkExtent(track->m_file->m_fileName))
    return DispatchResult::error(RpcError::InvalidParams, *incompleteError);
  for (auto const &part : track->m_file->m_additionalParts)
    if (auto incompleteError = checkExtent(part->m_fileName))
      return DispatchResult::error(RpcError::InvalidParams, *incompleteError);

  if (rawPath.trimmed().isEmpty())
    return DispatchResult::error(RpcError::InvalidParams, Q("path must not be empty"));

  auto const resolved = Merge::resolvePathParts(rawPath);
  if (!resolved.parentResolved || !QFileInfo{resolved.parentPath}.isDir())
    return DispatchResult::error(RpcError::InvalidParams, Q("output folder does not exist: %1").arg(resolved.parentPath));

  QFileInfo destInfo{resolved.path};
  if (resolved.fileName.isEmpty() || destInfo.isDir())
    return DispatchResult::error(RpcError::InvalidParams, Q("the destination is a directory: %1").arg(resolved.path));

  auto options        = m_session.config->buildMkvmergeOptions().effectiveOptions(Util::DontEscape);
  auto protectedPaths = Merge::protectedInputPaths(*m_session.config, options, Merge::OutputProtectionTarget::MediaOrAsset);
  protectedPaths << track->m_file->m_fileName;
  for (auto const &part : track->m_file->m_additionalParts)
    protectedPaths << part->m_fileName;

  auto const &destination = resolved.path;
  if (Merge::isSourcePath(destination, protectedPaths))
    return DispatchResult::error(RpcError::InvalidParams, Q("the destination would overwrite a source file: %1").arg(destination));

  auto const exists = destInfo.exists() || destInfo.isSymLink();
  if (exists && !overwrite)
    return DispatchResult::error(RpcError::InvalidParams, Q("the destination already exists: %1").arg(destination));

  ExtractJob job;
  job.target = std::move(*extractTarget);
  job.sourceFiles << track->m_file->m_fileName;
  for (auto const &part : track->m_file->m_additionalParts)
    job.sourceFiles << part->m_fileName;
  job.destination    = destination;
  job.directMatroska = (track->m_file->m_type == mtx::file_type_e::matroska) && track->m_file->m_additionalParts.isEmpty() && !track->m_file->m_isPlaylist;
  job.overwrite      = overwrite;
  job.protectedPaths = std::move(protectedPaths);

  if (!m_session.beginExtracting())
    return DispatchResult::error(RpcError::InvalidParams,
                                 m_session.muxing()
                                   ? Q("a mux is already running")
                                   : Q("an extraction is already running"));

  RpcDetail::launchWorker(m_session, [this, job = std::move(job)]() {
    MuxCallbacks callbacks;
    callbacks.progress = [this](unsigned percent) {
      QJsonObject params;
      params[Q("percent")] = static_cast<int>(percent);
      notify(Q("merge.extractProgress"), params);
    };
    callbacks.line = [this](QString const &text, char kind) {
      QJsonObject params;
      params[Q("text")] = text;
      params[Q("kind")] = kind == 'w' ? Q("warning") : kind == 'e' ? Q("error") : Q("info");
      notify(Q("merge.extractLine"), params);
    };
    callbacks.stopping = [this]() { return m_session.stoppingExtract(); };

    QJsonObject params;
    params[Q("path")] = job.destination;

    try {
      auto outcome = runExtraction(job, callbacks);
      params[Q("status")]   = outcome.describe();
      params[Q("exitCode")] = outcome.exitCode;
      params[Q("warnings")] = static_cast<int>(outcome.warnings);
      params[Q("errors")]   = static_cast<int>(outcome.errors);
    } catch (std::exception const &error) {
      params[Q("status")] = Q("failed");
      params[Q("error")]  = Q(error.what());
    } catch (...) {
      params[Q("status")] = Q("failed");
      params[Q("error")]  = Q("extraction failed");
    }

    notify(Q("merge.extractFinished"), params, [this]() { m_session.endExtracting(); });
  }, [this]() { m_session.endExtracting(); });

  result[Q("started")] = true;
  return RpcDetail::committedEdit(m_session, result, true);
}
DispatchResult
Server::handleCommand(Rpc::AbortExtract const &/*command*/) {
  QJsonObject result;
  if (!m_session.extracting())
    return DispatchResult::error(RpcError::InvalidParams, Q("no extraction is running"));

  m_session.stopExtracting();
  result[Q("stopping")] = true;
  return RpcDetail::committedEdit(m_session, result, true);
}

DispatchResult
Server::handleCommand(Rpc::ListJobs const &/*command*/) {
  QJsonObject result;
  JobQueue queue;
  queue.load();

  QJsonArray jobs;
  for (auto const &job : queue.jobs())
    jobs << describeJob(*job);
  result[Q("jobs")] = jobs;
  return DispatchResult::ok(result);
}

DispatchResult
Server::handleCommand(Rpc::AddJob const &command) {
  JobQueue queue;
  if (!queue.lockForWriting())
    return DispatchResult::error(RpcError::QueueUnavailable, QY("The job queue could not be locked for writing."));
  queue.load();

  QString error;
  auto job = queue.add(m_session.config,
                       command.description,
                       command.startNow,
                       m_session.standaloneChaptersEdits(),
                       &error);
  if (!job)
    return DispatchResult::error(RpcError::InvalidParams,
                                 error.isEmpty() ? Q("invalid path in queued job") : error);
  return DispatchResult::ok(describeJob(*job));
}

DispatchResult
Server::handleCommand(Rpc::RemoveJob const &command) {
  QJsonObject result;
  JobQueue queue;
  if (!queue.lockForWriting())
    return DispatchResult::error(RpcError::QueueUnavailable, QY("The job queue could not be locked for writing."));
  queue.load();

  if (!queue.remove(command.uuid))
    return DispatchResult::error(RpcError::UnknownObject, Q("no such job: %1").arg(command.uuidText));

  result[Q("removed")] = command.uuidText;
  return DispatchResult::ok(result);
}

DispatchResult
Server::handleCommand(Rpc::RunPending const &/*command*/) {
  QJsonObject result;
  if (m_session.muxing() || m_session.extracting())
    return DispatchResult::error(RpcError::InvalidParams,
                                 m_session.extracting()
                                   ? Q("queued jobs cannot run while an extraction is running")
                                   : Q("queued jobs cannot run while a foreground mux is running"));

  JobQueue queue;
  if (!queue.lockForWriting())
    return DispatchResult::error(RpcError::QueueUnavailable, QY("The job queue could not be locked for writing."));
  queue.load();

  MuxCallbacks callbacks;
  callbacks.progress = [this](unsigned percent) {
    QJsonObject p;
    p[Q("percent")] = static_cast<int>(percent);
    notify(Q("jobs.progress"), p);
  };
  callbacks.line = [this](QString const &text, char kind) {
    QJsonObject p;
    p[Q("text")] = text;
    p[Q("kind")] = kind == 'w' ? Q("warning") : kind == 'e' ? Q("error") : Q("info");
    notify(Q("jobs.line"), p);
  };

  result[Q("ran")] = static_cast<int>(queue.runPending(callbacks));
  return DispatchResult::ok(result);
}
}
