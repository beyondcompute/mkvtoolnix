#include "common/common_pch.h"

#include <algorithm>
#include <cmath>

#include <QFileInfo>
#include <QJsonArray>
#include <QJsonObject>
#include <QJsonValue>
#include <QSet>
#include <QHash>

#include "common/file_types.h"
#include "common/math_fwd.h"
#include "common/path.h"
#include "common/qt.h"
#include "common/strings/parsing.h"
#include "mkvtoolnix-core/cover_art.h"
#include "mkvtoolnix-core/destination.h"
#include "mkvtoolnix-core/drop_rules.h"
#include "mkvtoolnix-core/file_adder.h"
#include "mkvtoolnix-core/file_mover.h"
#include "mkvtoolnix-core/file_remover.h"
#include "mkvtoolnix-core/global_props.h"
#include "mkvtoolnix-core/metadata_files.h"
#include "mkvtoolnix-core/rpc.h"
#include "mkvtoolnix-core/rpc_internal.h"
#include "mkvtoolnix-core/tab_policy.h"
#include "mkvtoolnix-core/tags.h"
#include "mkvtoolnix-core/track_mover.h"
#include "mkvtoolnix-core/track_props.h"
#include "mkvtoolnix-gui/merge/attachment.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/command_line_options.h"
#include "mkvtoolnix-gui/util/settings.h"

namespace mtx::gui::Core {

namespace {
std::optional<EditableRow>
findEditableRow(Session const &session, QString const &id) {
  if (auto track = session.track(id))
    return EditableRow{track};

  auto const &attachments = session.config->m_attachments;
  for (qsizetype index = 0; index < attachments.size(); ++index)
    if (RpcDetail::attachmentId(*attachments.at(index)) == id)
      return EditableRow{index};

  return {};
}

std::optional<int64_t>
effectiveMatroskaStartNs(Merge::Track const &track) {
  if (!track.m_file || (track.m_file->m_type != mtx::file_type_e::matroska))
    return {};

  auto readMinTs = [](Merge::Track const &candidate) -> std::optional<int64_t> {
    if (!candidate.m_properties.contains(Q("minimum_timestamp")))
      return {};
    bool ok = false;
    auto val = candidate.m_properties.value(Q("minimum_timestamp")).toLongLong(&ok);
    return ok ? std::optional<int64_t>{val} : std::nullopt;
  };

  auto trackMin = readMinTs(track);
  if (!trackMin)
    return {};

  std::optional<int64_t> globalMin;
  for (auto const &candidate : track.m_file->m_tracks) {
    if (auto ts = readMinTs(*candidate))
      globalMin = globalMin ? std::min(*globalMin, *ts) : *ts;
  }

  // Matches kax_reader_c::determine_global_timestamp_offset_to_apply() for
  // non-appended files: negative minimum timestamps shift the whole file to 0.
  auto globalOffset = (globalMin && (*globalMin < 0)) ? *globalMin : int64_t{0};
  return *trackMin - globalOffset;
}

std::optional<QString>
composeDelayWithResidualOffset(QString const &originalDelay,
                               QString const &stretchBy,
                               int64_t deltaNs,
                               QString &error) {
  if (std::abs(deltaNs) <= 1'000'000)
    return originalDelay;

  auto parsedDelay = parseDelayValue(originalDelay, error);
  if (!parsedDelay)
    return {};

  auto parsedStretch = parseStretchByValue(stretchBy, error);
  if (!parsedStretch)
    return {};

  if (parsedDelay->reset) {
    if (!parsedStretch->empty) {
      error = Q("delay \"reset\" cannot be combined with stretchBy");
      return {};
    }
    return Q("reset");
  }

  auto shiftMs = mtx::to_int_rounded(parsedStretch->factor * mtx::rational(deltaNs, int64_t{1'000'000}));
  auto combined = parsedDelay->ms + shiftMs;
  if ((combined == 0) && parsedDelay->empty)
    return QString{};

  return QString::number(combined);
}

bool
hasCompetingChaptersOption(Merge::MuxConfig const &config) {
  for (auto const &token : Merge::activeAdditionalOptionTokens(config))
    if ((token == Q("--chapters")) || token.startsWith(Q("--chapters=")))
      return true;
  return false;
}

bool
isAttachmentRow(EditableRow const &row) {
  if (std::holds_alternative<qsizetype>(row))
    return true;
  auto const *track = std::get<Merge::Track *>(row);
  return track && track->isAttachment();
}

void
applyCopy(Merge::MuxConfig &config,
          EditableRow const &row,
          bool copy) {
  if (auto index = std::get_if<qsizetype>(&row)) {
    auto const &attachment = config.m_attachments.at(*index);
    if (attachment->m_copy != copy) {
      auto updated = std::make_shared<Merge::Attachment>(*attachment);
      updated->m_copy = copy;
      config.m_attachments[*index] = updated;
    }
    return;
  }

  applyTrackCopy(config, *std::get<Merge::Track *>(row), copy);
}

bool
effectiveCopy(Merge::MuxConfig const &config,
              EditableRow const &row) {
  if (auto index = std::get_if<qsizetype>(&row))
    return config.m_attachments.at(*index)->m_copy;

  return effectiveTrackCopy(config, *std::get<Merge::Track *>(row));
}

void
noteAddedEmbeddedChapters(Merge::MuxConfig const &config,
                          QVector<Merge::SourceFilePtr> const &added,
                          QJsonArray &notices) {
  if (!hasStandaloneChapters(config) || added.isEmpty())
    return;

  QStringList sourcesWithChapters;
  auto inspect = [&sourcesWithChapters](Merge::SourceFile const &file) {
    if (std::any_of(file.m_tracks.begin(), file.m_tracks.end(),
                    [](auto const &track) { return track->isChapters() && track->m_muxThis; })) {
      auto name = QFileInfo{file.m_fileName}.fileName();
      if (!sourcesWithChapters.contains(name))
        sourcesWithChapters << name;
    }
  };
  for (auto const &file : added) {
    inspect(*file);
    for (auto const &appended : file->m_appendedFiles)
      inspect(*appended);
  }

  if (!sourcesWithChapters.isEmpty())
    notices << Q("%1 also has embedded chapters alongside %2 — Space on a chapters row to exclude")
                 .arg(sourcesWithChapters.join(Q(", ")), QFileInfo{config.m_chapters}.fileName());
}

void
deselectAllTracks(QVector<Merge::SourceFilePtr> const &files) {
  std::function<void(Merge::SourceFile const &)> clearFile = [&](Merge::SourceFile const &file) {
    for (auto const &track : file.m_tracks)
      setMuxThis(*track, false);
    for (auto const &attached : file.m_attachedFiles)
      setMuxThis(*attached, false);
    for (auto const &appended : file.m_appendedFiles)
      clearFile(*appended);
  };
  for (auto const &file : files)
    clearFile(*file);
}

bool
containsSource(QList<Merge::SourceFilePtr> const &files,
               boost::filesystem::path const &path) {
  return std::any_of(files.begin(), files.end(), [&path](auto const &file) {
    boost::system::error_code error;
    return boost::filesystem::equivalent(path, mtx::fs::to_path(file->m_fileName), error)
        || containsSource(file->m_appendedFiles, path)
        || containsSource(file->m_additionalParts, path);
  });
}

bool
continuesMove(UndoStack const &history,
              QString const &afterMove) {
  return !afterMove.isEmpty() && (afterMove == history.checkpoint());
}

DispatchResult
moveReply(Session const &session,
          bool moved) {
  auto state = RpcDetail::stateObject(session);
  state[Q("moved")] = moved;
  if (moved)
    state[Q("moveCheckpoint")] = session.undo.checkpoint();
  return DispatchResult::ok(state);
}

DispatchResult
trackEditsReply(Session const &session,
                QList<TrackOutcome> const &outcomes) {
  auto outcomeId = [&](TrackOutcome const &outcome) {
    auto index = std::get_if<qsizetype>(&outcome.row);
    return index ? RpcDetail::attachmentId(*session.config->m_attachments.at(*index))
                 : session.idFor(std::get<Merge::Track *>(outcome.row));
  };
  auto priority = [](SkipReason reason) {
    return reason == SkipReason::Appended     ? 2
         : reason == SkipReason::TypeMismatch ? 1
         :                                      0;
  };

  QSet<QString> appliedIds;
  for (auto const &outcome : outcomes)
    if (!outcome.skippedReason)
      appliedIds.insert(outcomeId(outcome));

  QJsonArray applied, skipped;
  QHash<QString, qsizetype> wholeSkipIndex;
  QHash<QString, SkipReason> wholeSkipReason;
  for (auto const &outcome : outcomes) {
    auto id = outcomeId(outcome);
    if (!outcome.skippedReason) {
      auto fields = outcome.applied;
      fields[Q("id")] = id;
      applied << fields;
      for (auto const &[key, reason] : outcome.skippedProperties)
        skipped << QJsonObject{{Q("id"), id}, {Q("key"), key}, {Q("reason"), skipReasonName(reason)}};
    } else if (appliedIds.contains(id) && !outcome.skippedProperties.isEmpty()) {
      for (auto const &[key, reason] : outcome.skippedProperties)
        skipped << QJsonObject{{Q("id"), id}, {Q("key"), key}, {Q("reason"), skipReasonName(reason)}};
    } else {
      auto existing = wholeSkipReason.constFind(id);
      if (existing == wholeSkipReason.cend()) {
        wholeSkipReason.insert(id, *outcome.skippedReason);
        wholeSkipIndex.insert(id, skipped.size());
        skipped << QJsonObject{{Q("id"), id}, {Q("reason"), skipReasonName(*outcome.skippedReason)}};
      } else if (priority(*outcome.skippedReason) > priority(*existing)) {
        wholeSkipReason[id] = *outcome.skippedReason;
        skipped[wholeSkipIndex.value(id)] = QJsonObject{{Q("id"), id}, {Q("reason"), skipReasonName(*outcome.skippedReason)}};
      }
    }
  }
  return RpcDetail::committedEdit(session, {{Q("applied"), applied}, {Q("skipped"), skipped}});
}

} // anonymous namespace

DispatchResult
Server::applyUndoRedo(bool undo) {
  auto moved = undo ? m_session.undo.undo(*m_session.config)
                                         : m_session.undo.redo(*m_session.config);

  // Rebuilt, which it never used to need: undo changed fields and order, and
  // the objects were the same objects throughout. It can put a closed file back
  // now, and a file that is open again has to be reachable by the id it kept --
  // the lookups are built from what is live, deliberately, so this is where a
  // restored file rejoins them.
  m_session.refreshIds();

  // Not an error when there is nothing to take back. "Nothing happened" is a
  // legitimate answer to a key held down, and a front-end that has to tell an
  // error from an empty stack learns nothing either way.
  auto state = RpcDetail::stateObject(m_session);
  state[Q("moved")] = moved;

  return DispatchResult::ok(state);
}

DispatchResult
Server::handleCommand(Rpc::Identify const &command) {
  QJsonObject result;
  // Identify without adding. A front-end offering a file picker wants to
  // show what a file contains before committing to it, and merge.addFiles
  // is a one-way door -- it applies the defaults engine, sorts by type and
  // recomputes the destination.
  //
  // Deliberately not identify.fromJson, which the plan sketched as a
  // hermetic door for the corpus. Reaching that would mean moving
  // FileIdentifierPrivate into a _p.h so a subclass could inject canned
  // output, and that is an upstream-owned file. The corpus already gets
  // hermetic identification by putting a fake mkvmerge on PATH, with no
  // patch at all, so the door would buy a second route to a property we
  // already have at a price we have been avoiding paying.
  auto const path = Merge::resolvePathPreservingLeaf(command.path);

  QString error;
  auto file = identifyFile(path, error);
  if (!file)
    return DispatchResult::error(RpcError::IdentifyFailed, Q("%1: %2").arg(path).arg(error));

  // Described from the file itself rather than through the session, since
  // nothing here is added to it and so nothing has an id.
  result[Q("fileName")]    = file->m_fileName;
  result[Q("container")]   = file->container();
  result[Q("containerId")] = Q(mtx::file_type_t::get_name(file->m_type).get_untranslated());

  QJsonArray tracks;
  for (auto const &track : file->m_tracks) {
    QJsonObject object;
    object[Q("type")]     = RpcDetail::nameForType(track->m_type);
    object[Q("codec")]    = track->m_codec;
    object[Q("language")] = Q(track->m_language.format());
    object[Q("name")]     = track->m_name;
    object[Q("copy")]     = track->m_muxThis;
    tracks << object;
  }
  result[Q("tracks")] = tracks;
  return DispatchResult::ok(result);
}
DispatchResult
Server::handleCommand(Rpc::AddFiles const &command) {
  // Recorded rather than clearing the stack. A record owns the files it names,
  // so the ones this adds stay alive when an undo takes them out again -- which
  // is what lets a redo put back the same objects, with the ids and the ticks
  // they had, instead of reading them off the disk a second time.
  auto before = Snapshot::of(*m_session.config);
  QString error;
  auto prepared = RpcDetail::classifyOpenInputs(command.paths, command.select, error);
  if (!prepared)
    return DispatchResult::error(RpcError::InvalidParams, error);

  if (!prepared->chapterPath.isEmpty()) {
    if (m_session.config->m_files.isEmpty() && prepared->mediaPaths.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams,
                                   Q("Mark a media file too — chapters need an open project."));
    if (hasCompetingChaptersOption(*m_session.config))
      return DispatchResult::error(RpcError::InvalidParams,
                                   Q("Active additional options already pass --chapters; clear it before importing a chapters file."));
  }

  QList<Merge::AttachmentPtr> additions;
  if (!command.attachments.isEmpty()) {
    if (effectiveWebmMode(*m_session.config))
      return DispatchResult::error(RpcError::InvalidParams, Q("WebM does not support attachments"));

    for (auto const &rawAttachmentPath : command.attachments) {
      auto const resolvedPath = Merge::resolvePathPreservingLeaf(rawAttachmentPath);
      QFileInfo info{resolvedPath};
      if (!info.isFile() || !info.isReadable() || (info.size() <= 0))
        return DispatchResult::error(RpcError::InvalidParams, Q("Cannot attach %1").arg(rawAttachmentPath));
      auto prep = prepareAttachment(*m_session.config, resolvedPath, true);
      if (!prep.attachment)
        return DispatchResult::error(RpcError::InvalidParams, Q("Attachment %1 exceeds the Matroska size limit").arg(rawAttachmentPath));
      additions << prep.attachment;
    }
  }

  auto identified = RpcDetail::identifyAll(prepared->mediaPaths, error);

  if (!identified)
    return DispatchResult::error(RpcError::IdentifyFailed, error);

  if (identified->isEmpty() && additions.isEmpty() && !prepared->chapterPath.isEmpty()
      && !m_session.config->m_chapters.trimmed().isEmpty()
      && sameMetadataPath(m_session.config->m_chapters, prepared->chapterPath)) {
    auto state = RpcDetail::stateObject(m_session, true);
    state[Q("notices")] = QJsonArray{Q("%1 is already active").arg(QFileInfo{prepared->chapterPath}.fileName())};
    return DispatchResult::ok(state);
  }

  if (!identified->isEmpty()) {
    RpcDetail::openFiles(*m_session.config, *identified);
    if (!command.select) {
      deselectAllTracks(*identified);
      RpcDetail::refreshDestination(*m_session.config);
    }
  }

  if (!additions.isEmpty())
    m_session.config->m_attachments << additions;
  clearCollidingSmallCoverData(*m_session.config);

  QJsonArray notices;
  if (!prepared->chapterPath.isEmpty())
    RpcDetail::applyImportedChapters(*m_session.config, prepared->chapterPath, RpcDetail::ChapterImport::Undoable, notices);
  else
    noteAddedEmbeddedChapters(*m_session.config, *identified, notices);

  auto label = !prepared->chapterPath.isEmpty() && identified->isEmpty() && additions.isEmpty() ? Q("opening chapters")
             : !prepared->chapterPath.isEmpty()                                                   ? Q("opening files and chapters")
             : !additions.isEmpty()                                                               ? Q("opening files and attachments")
             : identified->size() > 1                                                             ? Q("opening files")
             :                                                                                      Q("opening a file");
  m_session.recordUndo(label, before, *m_session.config);
  m_session.refreshIds();
  return DispatchResult::ok(RpcDetail::stateObject(m_session, true, notices));
}
DispatchResult
Server::handleCommand(Rpc::InstallEncodedTrack const &command) {
  QJsonObject result;
  auto &config = *m_session.config;
  auto original = m_session.track(command.track);
  if (!original)
    return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(command.track));

  if (!original->isAudio() || original->isAppended() || !original->m_appendedTracks.isEmpty())
    return DispatchResult::error(RpcError::InvalidParams, Q("the source must be a standalone audio track"));

  if (!original->m_file || !original->m_file->m_additionalParts.isEmpty() || original->m_file->m_isPlaylist)
    return DispatchResult::error(RpcError::InvalidParams, Q("multi-part and playlist sources cannot be re-encoded in place"));

  if (!original->m_timestamps.trimmed().isEmpty())
    return DispatchResult::error(RpcError::InvalidParams, Q("tracks with a custom timestamps file cannot be re-encoded in place"));

  // Replacing a truncated or sparse file turns an unfinished source into a
  // shorter valid audio file that passes mux-time completeness checks.
  // Wait for the download; missing sources are still handled when reading tags/identifying.
  auto const extent = measureExtent(original->m_file->m_fileName);
  if (extent.isIncomplete())
    return DispatchResult::error(RpcError::InvalidParams,
                                 describeIncompleteInput(original->m_file->m_fileName, extent)
                                   + Q(" ")
                                   + QY("Wait for the download to finish before re-encoding in place."));

  if (extent.exists && (original->m_file->m_type == mtx::file_type_e::matroska)) {
    QString bindingError;
    if (!verifyMatroskaTrackBinding(original->m_file->m_fileName,
                                    original->m_id,
                                    original->m_type,
                                    original->m_properties.value(Q("codec_id")).toString(),
                                    original->m_properties.value(Q("uid")).toULongLong(),
                                    bindingError))
      return DispatchResult::error(RpcError::InvalidParams, bindingError);
  }

  auto const path = Merge::resolvePathPreservingLeaf(command.path);
  if (containsSource(config.m_files, mtx::fs::to_path(path)))
    return DispatchResult::error(RpcError::InvalidParams, Q("the encoded file is already open in the project"));

  QString error;
  auto identified = RpcDetail::identifyAll({path}, error);
  if (!identified)
    return DispatchResult::error(RpcError::IdentifyFailed, error);

  Merge::Track *replacement{};
  for (auto const &track : identified->front()->m_tracks) {
    if (!track->isRegular())
      continue;
    if (!track->isAudio() || replacement)
      return DispatchResult::error(RpcError::InvalidParams, Q("the encoded file must contain one audio stream"));
    replacement = track.get();
  }
  if (!replacement)
    return DispatchResult::error(RpcError::InvalidParams, Q("the encoded file must contain one audio stream"));

  std::optional<QString> composedDelay;
  if (auto origStart = effectiveMatroskaStartNs(*original), replStart = effectiveMatroskaStartNs(*replacement);
      origStart && replStart) {
    QString timingError;
    composedDelay = composeDelayWithResidualOffset(original->m_delay, original->m_stretchBy, *origStart - *replStart, timingError);
    if (!composedDelay)
      return DispatchResult::error(RpcError::InvalidParams,
                                   Q("cannot adjust track timing for encoded replacement: %1").arg(timingError));
  }

  auto findTrackTagsRow = [](Merge::Track const &owner) -> Merge::Track * {
    if (!owner.m_file)
      return nullptr;
    for (auto const &candidate : owner.m_file->m_tracks)
      if (candidate->isTags() && (candidate->m_id == owner.m_id))
        return candidate.get();
    return nullptr;
  };
  auto *origTags = findTrackTagsRow(*original);

  // Export checked authored Matroska or non-Matroska (`m_simpleTags`) track tags
  // before mutating `config`, so a failed read leaves the original selection intact
  // and the completed encode usable.
  QString exportedTagsPath;
  if (origTags
      && metadataReplacementPath(*origTags).isEmpty()
      && origTags->m_muxThis
      && original->m_tags.isEmpty()
      && original->m_file) {
    if (original->m_file->m_type == mtx::file_type_e::matroska) {
      auto uid         = RpcDetail::optionalUIntProperty(*original, Q("uid"));
      auto trackNumber = RpcDetail::optionalUIntProperty(*original, Q("number"));
      if (!uid && !trackNumber)
        return DispatchResult::error(RpcError::IdentifyFailed,
                                     Q("could not resolve source track UID to preserve selected track tags"));

      QString scratchError;
      auto scratchDir = m_session.ensureScratchTagsDir(scratchError);
      if (scratchDir.isEmpty())
        return DispatchResult::error(RpcError::InternalError, scratchError);

      QString tagError;
      TagExportStatus tagStatus = TagExportStatus::Error;
      auto leaf = Q("encoded-tags-%1-%2").arg(original->m_id).arg(m_session.nextTagExportId());
      auto written = writeTagsXml(original->m_file->m_fileName, uid, scratchDir, leaf, tagError, &tagStatus, trackNumber);
      if (tagStatus == TagExportStatus::Error)
        return DispatchResult::error(RpcError::IdentifyFailed,
                                     Q("could not preserve selected track tags from %1: %2").arg(original->m_file->m_fileName, tagError));
      if (written)
        exportedTagsPath = written->path;
    } else if (!origTags->m_simpleTags.isEmpty()) {
      QString scratchError;
      auto scratchDir = m_session.ensureScratchTagsDir(scratchError);
      if (scratchDir.isEmpty())
        return DispatchResult::error(RpcError::InternalError, scratchError);

      QString tagError;
      auto leaf = Q("encoded-tags-%1-%2").arg(original->m_id).arg(m_session.nextTagExportId());
      auto written = writeSimpleTagsXml(origTags->m_simpleTags, scratchDir, leaf, tagError);
      if (!written)
        return DispatchResult::error(RpcError::IdentifyFailed,
                                     Q("could not preserve selected track tags from %1: %2").arg(original->m_file->m_fileName, tagError));
      exportedTagsPath = written->path;
    }
  }

  auto before = Snapshot::of(config);
  RpcDetail::openFiles(config, *identified);
  clearCollidingSmallCoverData(config);
  auto const sourceIndex = config.m_tracks.indexOf(replacement);
  auto const originalIndex = config.m_tracks.indexOf(original);
  config.m_tracks.move(sourceIndex, originalIndex + (sourceIndex > originalIndex ? 1 : 0));

  // Carry the user's track metadata and timing edits over to the newly
  // encoded track while keeping its own *WasSet / m_nameWasPresent container
  // baselines so mkvmerge emits any overrides that differ from the encoded file.
  replacement->m_name                 = original->m_name;
  replacement->m_language             = original->m_language;
  replacement->m_defaultTrackFlag     = original->m_defaultTrackFlag;
  replacement->m_forcedTrackFlag      = original->m_forcedTrackFlag;
  replacement->m_trackEnabledFlag     = original->m_trackEnabledFlag;
  replacement->m_hearingImpairedFlag  = original->m_hearingImpairedFlag;
  replacement->m_visualImpairedFlag   = original->m_visualImpairedFlag;
  replacement->m_textDescriptionsFlag = original->m_textDescriptionsFlag;
  replacement->m_originalFlag         = original->m_originalFlag;
  replacement->m_commentaryFlag       = original->m_commentaryFlag;
  replacement->m_compression          = original->m_compression;
  replacement->m_cues                 = original->m_cues;
  replacement->m_audioEmphasis        = original->m_audioEmphasis;
  replacement->m_delay                = composedDelay ? *composedDelay : original->m_delay;
  replacement->m_stretchBy            = original->m_stretchBy;
  // Custom timestamps are refused upfront above.
  replacement->m_timestamps.clear();
  replacement->m_tags                 = original->m_tags;
  replacement->m_additionalOptions    = original->m_additionalOptions;

  auto *replTags = findTrackTagsRow(*replacement);
  if (origTags) {
    if (!metadataReplacementPath(*origTags).isEmpty()) {
      if (replTags) {
        replTags->m_tags = origTags->m_tags;
        setMuxThis(*replTags, false);
      }
      if (sameMetadataPath(original->m_tags, origTags->m_tags))
        original->m_tags.clear();
      origTags->m_tags.clear();
      setMuxThis(*origTags, false);
    } else {
      if (!exportedTagsPath.isEmpty()) {
        replacement->m_tags = exportedTagsPath;
        if (replTags) {
          replTags->m_tags = exportedTagsPath;
          setMuxThis(*replTags, false);
        }
      } else if (replTags)
        setMuxThis(*replTags, origTags->m_muxThis);
      setMuxThis(*origTags, false);
    }
  } else if (!original->m_tags.isEmpty()) {
    if (replTags) {
      replTags->m_tags = original->m_tags;
      setMuxThis(*replTags, false);
    }
    original->m_tags.clear();
  }

  setMuxThis(*original, false);
  setMuxThis(*replacement, true);
  RpcDetail::refreshDestination(config);
  m_session.recordUndo(Q("adding an encoded track"), before, config);

  m_session.refreshIds();
  result[Q("track")] = m_session.idFor(replacement);
  return RpcDetail::committedEdit(m_session, result, true);
}
DispatchResult
Server::handleCommand(Rpc::AppendFiles const &command) {
  auto before = Snapshot::of(*m_session.config);
  // The other half of adding. mkvmerge concatenates an appended file onto the
  // one it is appended to instead of muxing them side by side, which is what
  // people reach for when a recording is split across several files.
  auto const &targetId = command.target;
  auto target = m_session.file(targetId);
  if (!target)
    return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(targetId));

  if (target->isAdditionalPart())
    return DispatchResult::error(RpcError::InvalidParams,
                                 Q("%1 is an additional part and cannot be appended to").arg(targetId));

  if (auto const *open = std::get_if<Rpc::AppendFiles::OpenFiles>(&command.sources)) {
    QList<Merge::SourceFile *> files;

    for (auto const &id : open->files) {
      auto file = m_session.file(id);
      if (!file)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(id));

      if (file->isAdditionalPart())
        return DispatchResult::error(RpcError::InvalidParams,
                                     Q("%1 is an additional part and cannot be appended").arg(id));

      // Only one level of appending exists, so a file with files appended to it
      // has nowhere to put them if it becomes appended itself. Refused here
      // rather than silently dropping them -- which is what closing it and
      // opening it again used to do, since removing a file removes everything
      // appended to it.
      if (!file->m_appendedFiles.isEmpty())
        return DispatchResult::error(RpcError::InvalidParams,
                                     Q("%1 has files appended to it and cannot itself be appended").arg(id));

      if (file == target)
        return DispatchResult::error(RpcError::InvalidParams, Q("%1 cannot be appended to itself").arg(id));

      // The target would go with it, and the append would have nothing left to
      // attach to.
      if (target->m_appendedTo == file)
        return DispatchResult::error(RpcError::InvalidParams,
                                     Q("%1 cannot be appended to a file appended to it").arg(id));

      files << file;
    }


    QSet<Merge::SourceFile const *> moving{ files.begin(), files.end() };
    auto hasRemainingRegularTrack = std::any_of(m_session.config->m_tracks.begin(), m_session.config->m_tracks.end(),
                                                [&moving](auto const *track) {
                                                  return track->isRegular() && !moving.contains(track->m_file);
                                                });
    if (!hasRemainingRegularTrack)
      return DispatchResult::error(RpcError::InvalidParams, Q("there are no regular tracks to append to"));

    appendOpenFiles(*m_session.config, target, files);

    // The suffix follows what is going in, as it does after every other change
    // to what is selected -- and this is one: an appended track takes the
    // selection of the track it joins, so appending the only video onto a file
    // whose video is excluded leaves an audio file, which mkvtoolnix calls
    // `.mka`.
    applyDestination(*m_session.config,
                     computeDestination(*m_session.config, m_session.config->m_destination, false,
                                        DestinationEnv::defaults()));

    // One call, so one step, and no `continues` for a front-end to remember.
    // This used to be a close and an open, which was two steps unless the
    // caller folded them, and cost the files their ids on the way through.
    m_session.recordUndo(Q("appending"), before, *m_session.config);
    m_session.refreshIds();
    return DispatchResult::ok(RpcDetail::stateObject(m_session, true));
  }

  auto hasRegularTrack = std::any_of(m_session.config->m_tracks.begin(), m_session.config->m_tracks.end(),
                                     [](auto const *track) { return track->isRegular(); });
  if (!hasRegularTrack)
    return DispatchResult::error(RpcError::InvalidParams, Q("there are no regular tracks to append to"));

  QStringList resolvedPaths;
  for (auto const &rawPath : std::get<Rpc::AppendFiles::Paths>(command.sources).paths)
    resolvedPaths << Merge::resolvePathPreservingLeaf(rawPath);
  QString error;
  auto identified = RpcDetail::identifyAll(resolvedPaths, error);

  if (!identified)
    return DispatchResult::error(RpcError::IdentifyFailed, error);

  appendFilesTo(*m_session.config, target, *identified);
  clearCollidingSmallCoverData(*m_session.config);
  applyTitleFromFiles(*m_session.config, *identified);
  applyDestination(*m_session.config,
                   computeDestination(*m_session.config, m_session.config->m_destination, false,
                                      DestinationEnv::defaults()));

  m_session.recordUndo(Q("appending"), before, *m_session.config);
  m_session.refreshIds();
  return DispatchResult::ok(RpcDetail::stateObject(m_session, true));
}
DispatchResult
Server::handleCommand(Rpc::UnappendFiles const &command) {
  auto before = Snapshot::of(*m_session.config);

  // The one operation the Qt GUI has no counterpart for, and the reason it is
  // here: without it a front-end has to close the file and open it again, which
  // reads it off the disk a second time and gives back a different object --
  // new ids, the selections a newly added file gets, nothing left of what a
  // scan measured. This moves it, so none of that is lost.
  auto const &ids = command.files;

  QList<Merge::SourceFile *> files;

  for (auto const &id : ids) {
    auto file = m_session.file(id);
    if (!file)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(id));

    // Nothing to un-append from. A no-op that answered ok would let a
    // front-end's bookkeeping be wrong for a whole session without a word.
    if (!file->isAppended())
      return DispatchResult::error(RpcError::InvalidParams, Q("%1 is not appended to anything").arg(id));

    files << file;
  }

  unappendFiles(*m_session.config, files);

  // Nothing this does changes a selection, so this normally decides nothing.
  // Asked anyway, because the alternative is a reader working out whether it
  // could have -- and the answer would change the day appending stops copying
  // the parent's selection.
  applyDestination(*m_session.config,
                   computeDestination(*m_session.config, m_session.config->m_destination, false,
                                      DestinationEnv::defaults()));

  m_session.recordUndo(files.size() > 1 ? Q("un-appending files") : Q("un-appending"), before, *m_session.config);
  m_session.refreshIds();
  return DispatchResult::ok(RpcDetail::stateObject(m_session, true));
}
DispatchResult
Server::handleCommand(Rpc::RemoveFiles const &command) {
  auto before = Snapshot::of(*m_session.config);
  auto const &ids = command.files;

  QVector<Merge::SourceFile *> files;

  for (auto const &id : ids) {
    auto file = m_session.file(id);
    if (!file)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(id));
    files << file;
  }

  removeFiles(*m_session.config, files);

  if (m_session.config->m_files.isEmpty()) {
    auto const &settings = Util::Settings::get();
    if (settings.m_autoClearFileTitle)
      m_session.config->m_title.clear();
    if (settings.m_autoClearOutputFileName) {
      m_session.config->m_destination.clear();
      m_session.config->m_destinationAuto.clear();
      m_session.config->m_destinationUniquenessSuffix.clear();
    }
  } else
    RpcDetail::refreshDestination(*m_session.config);

  // The record owns what left, so the objects are still there -- closed, not
  // destroyed -- and an undo puts back the file that was closed rather than a
  // fresh reading of the same path. Its id, its ticks and what a scan learned
  // about it all come back with it.
  m_session.recordUndo(files.size() > 1 ? Q("closing files") : Q("closing a file"), before, *m_session.config);
  m_session.refreshIds();
  return DispatchResult::ok(RpcDetail::stateObject(m_session, true));
}
DispatchResult
Server::handleCommand(Rpc::MoveFiles const &command) {
  auto before = Snapshot::of(*m_session.config);
  // `files`, and refused when empty -- see merge.removeFiles for what the
  // other spelling cost.
  auto const &ids = command.files;

  QList<Merge::SourceFile *> files;
  for (auto const &id : ids) {
    auto file = m_session.file(id);
    if (!file)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(id));
    if (!files.contains(file))
      files << file;
  }

  auto const *topBefore = m_session.config->m_files.isEmpty() ? nullptr : m_session.config->m_files.first().get();
  moveFilesUpOrDown(*m_session.config, files, command.direction == Rpc::Direction::Up);
  auto const *topAfter = m_session.config->m_files.isEmpty() ? nullptr : m_session.config->m_files.first().get();
  if (topAfter != topBefore)
    RpcDetail::refreshDestination(*m_session.config);

  // A move destroys nothing, but it reorders the list a record holds, so it is
  // recorded like any other edit -- and `afterMove` folds a drag into one step,
  // as it does for tracks.
  auto continues = continuesMove(m_session.undo, command.afterMove);
  auto moved = m_session.recordUndo(Q("moving a file"), before, *m_session.config, continues);
  m_session.refreshIds();
  return moveReply(m_session, moved);
}
DispatchResult
Server::handleCommand(Rpc::MoveTracks const &command) {
  QList<Merge::Track *> tracks;

  for (auto const &id : command.tracks) {
    auto track = m_session.track(id);
    if (!track)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));
    if (!tracks.contains(track))
      tracks << track;
  }


  auto before = Snapshot::of(*m_session.config);
  moveTracksUpOrDown(*m_session.config, tracks, command.direction == Rpc::Direction::Up);
  auto continues = continuesMove(m_session.undo, command.afterMove);
  auto moved = m_session.recordUndo(Q("reorder"), before, *m_session.config, continues);

  m_session.refreshIds();
  return moveReply(m_session, moved);
}
DispatchResult
Server::handleCommand(Rpc::CanDrop const &command) {
  QJsonObject result;
  // A query, not an attempt. A front-end asks before offering the move, so
  // it can grey the option out rather than let a user try and be refused --
  // which is the whole reason drop_rules returns a reason instead of a bool.
  QList<Merge::Track *> selected;
  for (auto const &id : command.tracks) {
    auto track = m_session.track(id);
    if (!track)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));
    selected << track;
  }

  // An absent or empty target means the root: "make these top-level".
  Merge::Track *target = nullptr;
  auto targetId        = command.target;
  if (!targetId.isEmpty() && (targetId != Q("root"))) {
    target = m_session.track(targetId);
    if (!target)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(targetId));
  }

  auto verdict         = canDropTracks(selected, target);
  result[Q("allowed")] = verdict.allowed();
  result[Q("reason")]  = verdict.slug();
  result[Q("message")] = verdict.describe();
  return DispatchResult::ok(result);
}

DispatchResult
Server::handleCommand(Rpc::SetCopy const &command) {
  QJsonObject result;
  auto const webm = effectiveWebmMode(*m_session.config);
  auto const standaloneChapters = hasStandaloneChapters(*m_session.config);
  QList<EditableRow> tracks;
  for (auto const &id : command.tracks) {
    if (id == Q("chapters") && standaloneChapters)
      return DispatchResult::error(RpcError::InvalidParams,
                                   Q("External chapters cannot be toggled off; remove them instead."));
    auto row = findEditableRow(m_session, id);
    if (!row)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));
    if (auto const *track = std::get_if<Merge::Track *>(&*row)) {
      if (auto err = validateTrackCopy(*m_session.config, **track, command.copy))
        return DispatchResult::error(RpcError::InvalidParams, *err);
    } else if (command.copy && webm && isAttachmentRow(*row))
      return DispatchResult::error(RpcError::InvalidParams, Q("WebM does not support attachments"));
    tracks << *row;
  }

  auto before = Snapshot::of(*m_session.config);
  for (auto const &row : tracks)
    applyCopy(*m_session.config, row, command.copy);
  clearCollidingSmallCoverData(*m_session.config);

  // The suffix follows what is going in. Dropping the video from a film leaves
  // an audio file, and mkvtoolnix calls that `.mka` -- Tab::onMuxThisChanged
  // re-derives the destination for exactly this reason, and until now this
  // side did it only when files arrived, so a configuration muxed to `.mkv`
  // whatever was left in it.
  //
  // The same call `merge.addFiles` makes, so the same rule decides: nothing is
  // touched if the destination is one the user typed, or if the settings say
  // not to derive one at all.
  RpcDetail::refreshDestination(*m_session.config);

  // Keep the derived destination in the same undo step as the selection.
  m_session.recordUndo(tracks.size() > 1 ? Q("copying") : Q("copy"), before, *m_session.config);

  // A later track can change an earlier one through a shared slot or an
  // append relationship. Report the final effective values in request order.
  QJsonArray applied;
  for (auto const &row : tracks)
    applied.append(effectiveCopy(*m_session.config, row));

  result[Q("applied")] = applied;
  return RpcDetail::committedEdit(m_session, result);
}
DispatchResult
Server::handleCommand(Rpc::SetTrack const &command) {
  QList<TrackPropertyEdit> edits;

  for (auto const &id : command.tracks) {
    auto row = findEditableRow(m_session, id);
    if (!row)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));
    edits << TrackPropertyEdit{*row, command.props};
  }

  auto before  = Snapshot::of(*m_session.config);
  auto outcome = setTrackProperties(*m_session.config, edits);

  if (!outcome.error.isEmpty())
    return DispatchResult::error(RpcError::InvalidParams, outcome.error);

  m_session.recordUndo(Q("edit"), before, *m_session.config);
  return trackEditsReply(m_session, outcome.outcomes);
}
DispatchResult
Server::handleCommand(Rpc::EditTracks const &command) {
  auto &config    = *m_session.config;
  auto const webm = effectiveWebmMode(config);
  auto const standaloneChapters = hasStandaloneChapters(config);
  QList<TrackPropertyEdit> properties;
  QList<EditableRow> rows;
  for (auto const &edit : command.edits) {
    if (edit.track == Q("chapters") && standaloneChapters)
      return DispatchResult::error(RpcError::InvalidParams,
                                   Q("External chapters cannot be edited in column mode."));
    auto row = findEditableRow(m_session, edit.track);
    if (!row)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(edit.track));

    if (auto copy = std::get_if<Rpc::TrackEdit::Copy>(&edit.change)) {
      if (auto const *track = std::get_if<Merge::Track *>(&*row)) {
        if (auto err = validateTrackCopy(config, **track, copy->copy))
          return DispatchResult::error(RpcError::InvalidParams, *err);
      } else if (copy->copy && webm && isAttachmentRow(*row))
        return DispatchResult::error(RpcError::InvalidParams, Q("WebM does not support attachments"));
    }

    rows << *row;
    if (auto property = std::get_if<Rpc::TrackEdit::Property>(&edit.change))
      properties << TrackPropertyEdit{*row, {{property->key, property->value}}};
  }

  auto before = Snapshot::of(config);
  auto propertyResults = setTrackProperties(config, properties, /*clearCoverCollisions=*/false);
  if (!propertyResults.error.isEmpty())
    return DispatchResult::error(RpcError::InvalidParams, propertyResults.error);

  // Property edits validate across the whole batch before writing. Copy edits
  // can then apply in request order, including dependent parent/child tracks.
  auto hasCopyEdit = false;
  for (qsizetype idx = 0; idx < rows.size(); ++idx)
    if (auto copy = std::get_if<Rpc::TrackEdit::Copy>(&command.edits[idx].change)) {
      applyCopy(config, rows[idx], copy->copy);
      hasCopyEdit = true;
    }
  if (hasCopyEdit)
    RpcDetail::refreshDestination(config);
  clearCollidingSmallCoverData(config);

  QList<TrackOutcome> outcomes;
  auto property = propertyResults.outcomes.cbegin();
  for (qsizetype idx = 0; idx < rows.size(); ++idx) {
    auto const &row = rows[idx];
    if (std::holds_alternative<Rpc::TrackEdit::Copy>(command.edits[idx].change))
      outcomes << TrackOutcome{row, {{Q("copy"), effectiveCopy(config, row)}}, {}};
    else
      outcomes << *property++;
  }

  m_session.recordUndo(Q("editing tracks"), before, config);
  return trackEditsReply(m_session, outcomes);
}
DispatchResult
Server::handleCommand(Rpc::SetGlobal const &command) {
  QJsonObject result;
  auto key    = command.key;
  auto before = Snapshot::of(*m_session.config);

  QString error;
  auto applied = setGlobalProperty(*m_session.config, key, command.value, error);

  if (!applied)
    return DispatchResult::error(RpcError::InvalidParams, error);

  if ((key == Q("webm")) || (key == Q("title")) || (key == Q("additional-options")))
    RpcDetail::refreshDestination(*m_session.config);

  // Recorded, which globals were not originally. `continues` for the same
  // reason every other property method has it: a saved document can contain
  // globals and track properties, and the front-end is the only thing that
  // knows those calls were one gesture.
  m_session.recordUndo(Q("edit"), before, *m_session.config);

  result[Q("key")]   = key;
  // The stored value, which is not always the one sent: a language is
  // normalised, and an enum comes back as its canonical name.
  result[Q("value")] = *applied;
  return RpcDetail::committedEdit(m_session, result);
}
DispatchResult
Server::handleCommand(Rpc::Undo const &/*command*/) {
  return applyUndoRedo(true);
}

DispatchResult
Server::handleCommand(Rpc::Redo const &/*command*/) {
  return applyUndoRedo(false);
}
}
