#include "common/common_pch.h"

#include <QFileInfo>
#include <QJsonArray>
#include <QJsonObject>
#include <QProcess>
#include <QSet>
#include <QTemporaryDir>

#include <algorithm>

#include "common/file_types.h"
#include "common/qt.h"
#include "mkvtoolnix-core/attachments.h"
#include "mkvtoolnix-core/chapters.h"
#include "mkvtoolnix-core/chapters_xml.h"
#include "mkvtoolnix-core/cover_art.h"
#include "mkvtoolnix-core/destination.h"
#include "mkvtoolnix-core/metadata_files.h"
#include "mkvtoolnix-core/rpc.h"
#include "mkvtoolnix-core/rpc_internal.h"
#include "mkvtoolnix-core/tab_policy.h"
#include "mkvtoolnix-core/tags.h"
#include "mkvtoolnix-gui/merge/attachment.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/settings.h"

namespace mtx::gui::Core {

DispatchResult
Server::handleCommand(Rpc::ChaptersOf const &command) {
  QJsonObject result;
  // Identification says how many chapters a file has, which is all the merge
  // side ever needed: mkvmerge either copies them or does not. Editing them
  // needs the chapters themselves, and the only way to have them is to open
  // the file -- so this does what mkvextract does, with the same writer.
  auto const &id = command.file;

  auto file = m_session.file(id);
  if (!file)
    return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(id));

  QString error;
  std::optional<Chapters> chapters;
  if (file->m_type == mtx::file_type_e::matroska) {
    chapters = readChapters(file->m_fileName, error);
    if (!chapters)
      return DispatchResult::error(RpcError::IdentifyFailed, error);
  } else {
    if (!QFileInfo{file->m_fileName}.isFile())
      return DispatchResult::error(RpcError::IdentifyFailed, Q("%1 could not be opened").arg(file->m_fileName));

    auto const hasChapters = std::any_of(file->m_tracks.begin(), file->m_tracks.end(), [](auto const &track) {
      return track->isChapters();
    });
    if (!hasChapters) {
      chapters = Chapters{};
    } else {
      QTemporaryDir scratch;
      if (!scratch.isValid())
        return DispatchResult::error(RpcError::InternalError,
                                     Q("Could not create temporary directory to read chapters: %1").arg(scratch.errorString()));

      auto target = scratch.filePath(Q("chapters.mkv"));
      QStringList args{
        Q("--quiet"), Q("--engage"), Q("keep_mp4_global_min_timestamp"),
        Q("-o"), target,
        Q("--no-video"), Q("--no-audio"), Q("--no-subtitles"), Q("--no-buttons"),
        Q("--no-global-tags"), Q("--no-track-tags"), Q("--no-attachments"),
        Q("("), Merge::resolvePathPreservingLeaf(file->m_fileName),
      };
      for (auto const &part : file->m_additionalParts)
        args << Merge::resolvePathPreservingLeaf(part->m_fileName);
      args << Q(")");

      QProcess process;
      process.setProcessChannelMode(QProcess::MergedChannels);
      process.start(Util::Settings::get().actualMkvmergeExe(), args);
      if (!process.waitForFinished(15000) || (process.exitStatus() != QProcess::NormalExit) || (process.exitCode() > 1)) {
        if (process.state() != QProcess::NotRunning) {
          process.kill();
          process.waitForFinished(1000);
        }
        auto const output = QString::fromUtf8(process.readAllStandardOutput()).trimmed();
        auto const detail = output.isEmpty()
                          ? Q("Could not read chapters from %1").arg(file->m_fileName)
                          : Q("Could not read chapters from %1: %2").arg(file->m_fileName, output);
        return DispatchResult::error(RpcError::IdentifyFailed, detail);
      }

      chapters = readChapters(target, error);
      if (!chapters)
        return DispatchResult::error(RpcError::IdentifyFailed, error);
    }
  }

  // Every chapter, flattened but not filtered, with what each one is beside
  // it. A flat list cannot hold nesting, a second edition, a hidden chapter or
  // a second name -- so these say which of those a chapter has, and a
  // front-end can present all of them as editable and record what saving would
  // cost. mkvextract's own writer drops them instead: measured on a nested
  // file, one chapter out of three.
  //
  // Facts, not sentences. What to *say* about a nested chapter belongs to
  // whoever is saying it.
  QJsonArray listed;
  for (auto const &chapter : chapters->chapters) {
    QJsonObject object;
    object[Q("at")]      = chapter.at;
    object[Q("name")]    = chapter.name;
    object[Q("edition")] = static_cast<int>(chapter.edition);

    // Left out when they say nothing, which keeps the common chapter -- one
    // name, top level, visible -- a three-field object rather than a form with
    // most of it empty.
    if (!chapter.nestedUnder.isEmpty())
      object[Q("nestedUnder")] = chapter.nestedUnder;
    if (chapter.hidden)
      object[Q("hidden")] = true;
    if (chapter.disabled)
      object[Q("disabled")] = true;

    if (!chapter.alsoCalled.isEmpty()) {
      QJsonArray names;
      for (auto const &named : chapter.alsoCalled)
        names << QJsonObject{ { Q("language"), named.language }, { Q("name"), named.name } };
      object[Q("alsoCalled")] = names;
    }

    listed << object;
  }

  result[Q("chapters")] = listed;
  result[Q("editions")] = static_cast<int>(chapters->editions);
  return DispatchResult::ok(result);
}

DispatchResult
Server::handleCommand(Rpc::EditTags const &command) {
  QJsonObject result;
  // Read the selected tags from the source and write a document the frontend can edit.
  auto const &id = command.track;

  auto const &into = command.into;

  auto row = m_session.track(id);
  if (!row)
    return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));

  auto global = row->isType(Merge::TrackType::GlobalTags);
  if (!global && !row->isType(Merge::TrackType::Tags))
    return DispatchResult::error(RpcError::InvalidParams, Q("%1 is not a tags row").arg(id));

  auto file = row->m_file;
  if (!file)
    return DispatchResult::error(RpcError::UnknownObject, Q("%1 belongs to no file").arg(id));

  auto leaf = global ? Q("tags-global-%1").arg(id) : Q("tags-%1").arg(id);

  QString error;
  std::optional<Tagged> written;

  if (file->m_type != mtx::file_type_e::matroska) {
    written = writeSimpleTagsXml(row->m_simpleTags, into, leaf, error);
  } else {
    // A tags row is identified by the *track id* it belongs to, and a tag targets
    // that track's KaxTrackUID. Both come from identification, so the mapping is a
    // lookup among the file's own tracks rather than a second read of the file.
    //
    // Nothing for the global row: those tags are the ones no track claims.
    std::optional<uint64_t> uid;
    std::optional<uint64_t> trackNumber;
    auto foundTrack = false;

    if (!global) {
      for (auto const &track : file->m_tracks)
        if (track->isRegular() && (track->m_id == row->m_id)) {
          foundTrack  = true;
          uid         = RpcDetail::optionalUIntProperty(*track, Q("uid"));
          trackNumber = RpcDetail::optionalUIntProperty(*track, Q("number"));
          break;
        }

      if (!foundTrack || (!uid && !trackNumber))
        return DispatchResult::error(RpcError::UnknownObject,
                                     Q("%1 names tags for a track that is not in the file").arg(id));
    }

    written = writeTagsXml(file->m_fileName, uid, into, leaf, error, nullptr, trackNumber);
  }

  if (!written)
    return DispatchResult::error(RpcError::IdentifyFailed, error);

  result[Q("path")] = written->path;
  return DispatchResult::ok(result);
}
DispatchResult
Server::handleCommand(Rpc::ReplaceMetadata const &command) {
  auto const &id = command.track;
  auto const path = command.path.isEmpty() ? QString{} : Merge::resolvePathPreservingLeaf(command.path);

  if (id == Q("chapters")) {
    if (!hasStandaloneChapters(*m_session.config))
      return DispatchResult::error(RpcError::UnknownObject, Q("no standalone chapters row"));

    if (path.isEmpty()) {
      auto before = Snapshot::of(*m_session.config);
      m_session.config->m_chapters.clear();
      m_session.recordUndo(Q("removing chapters"), before, *m_session.config);
      return DispatchResult::ok(RpcDetail::stateObject(m_session));
    }

    if (auto checked = validateChaptersFile(path); !checked.ok)
      return DispatchResult::error(RpcError::InvalidParams, checked.error);

    auto before = Snapshot::of(*m_session.config);
    m_session.config->m_chapters = path;
    m_session.markStandaloneChaptersEdit(path);
    m_session.recordUndo(Q("editing chapters"), before, *m_session.config);
    return DispatchResult::ok(RpcDetail::stateObject(m_session));
  }

  auto row = m_session.track(id);
  if (!row)
    return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));

  auto slot = metadataReplacementSlot(*m_session.config, *row);
  if (!slot)
    return DispatchResult::error(RpcError::InvalidParams, Q("%1 is not a chapters or tags row").arg(id));

  if (!path.isEmpty() && row->isChapters() && hasStandaloneChapters(*m_session.config))
    return DispatchResult::error(RpcError::InvalidParams,
                                 Q("External chapters '%1' are active; edit the external chapters row or remove it first.")
                                   .arg(QFileInfo{m_session.config->m_chapters}.fileName()));

  if (!path.isEmpty()) {
    QString error;
    if (!RpcDetail::metadataEntries(*row, path, error))
      return DispatchResult::error(RpcError::InvalidParams, error);
  }

  auto before = Snapshot::of(*m_session.config);

  if (path.isEmpty()) {
    // Only the row that owns a shared global path may clear it. Restoring a
    // second, ordinarily excluded chapters/global-tags row must not discard
    // the edit associated with the first one.
    if (sameMetadataPath(row->m_tags, *slot))
      slot->clear();
    row->m_tags.clear();
    setMuxThis(*row, true);

  } else {
    *slot       = path;
    row->m_tags = path;
    setMuxThis(*row, false);
  }

  // One operation and therefore one undo step. This used to be two client
  // calls whose order and `continues` flag had to agree: install the path,
  // then stop copying the embedded row. The invalid state between them was
  // observable, and every client had to know which global or track property
  // held which kind of metadata.
  m_session.recordUndo(path.isEmpty() ? Q("restoring metadata") : Q("editing metadata"), before,
                        *m_session.config);

  return DispatchResult::ok(RpcDetail::stateObject(m_session));
}
DispatchResult
Server::handleCommand(Rpc::CoverArtContext const &/*command*/) {
  if (effectiveWebmMode(*m_session.config))
    return DispatchResult::error(RpcError::InvalidParams, Q("Cover art requires a Matroska project"));
  return DispatchResult::ok(coverArtContext(m_session));
}

DispatchResult
Server::handleCommand(Rpc::AddAttachments const &command) {
  if (effectiveWebmMode(*m_session.config))
    return DispatchResult::error(RpcError::InvalidParams, Q("WebM does not support attachments"));
  QList<Merge::AttachmentPtr> additions;
  for (auto const &rawAttachmentPath : command.paths) {
    auto const resolvedPath = Merge::resolvePathPreservingLeaf(rawAttachmentPath);
    QFileInfo info{resolvedPath};
    if (!info.isFile() || !info.isReadable() || (info.size() <= 0))
      return DispatchResult::error(RpcError::InvalidParams, Q("Cannot attach %1").arg(rawAttachmentPath));
    auto result = prepareAttachment(*m_session.config, resolvedPath, true);
    if (!result.attachment)
      return DispatchResult::error(RpcError::InvalidParams, Q("Attachment %1 exceeds the Matroska size limit").arg(rawAttachmentPath));
    additions << result.attachment;
  }
  auto before = Snapshot::of(*m_session.config);
  m_session.config->m_attachments << additions;
  clearCollidingSmallCoverData(*m_session.config);
  m_session.recordUndo(Q("adding attachments"), before, *m_session.config);
  return DispatchResult::ok(RpcDetail::stateObject(m_session));
}
DispatchResult
Server::handleCommand(Rpc::RemoveAttachments const &command) {
  QSet<QString> wanted;
  for (auto const &id : command.attachments) {
    auto found = std::any_of(m_session.config->m_attachments.cbegin(), m_session.config->m_attachments.cend(),
                             [&](auto const &attachment) { return RpcDetail::attachmentId(*attachment) == id; });
    if (!found)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such attachment: %1").arg(id));
    wanted.insert(id);
  }

  auto before = Snapshot::of(*m_session.config);
  auto &attachments = m_session.config->m_attachments;
  attachments.erase(std::remove_if(attachments.begin(), attachments.end(),
                                   [&](auto const &attachment) { return wanted.contains(RpcDetail::attachmentId(*attachment)); }),
                    attachments.end());

  m_session.recordUndo(wanted.size() > 1 ? Q("removing attachments") : Q("removing an attachment"),
                        before, *m_session.config);
  return DispatchResult::ok(RpcDetail::stateObject(m_session));
}
DispatchResult
Server::handleCommand(Rpc::PreviewCoverArt const &command) {
  QString error;
  auto preview = coverArtPlan(m_session, command.choices, nullptr, error);
  return preview ? DispatchResult::ok(*preview) : DispatchResult::error(RpcError::InvalidParams, error);
}

DispatchResult
Server::handleCommand(Rpc::ApplyCoverArt const &command) {
  QString error;
  if (coverArtPlan(m_session, command.choices, &command.preview, error))
    return DispatchResult::ok(RpcDetail::stateObject(m_session));
  return DispatchResult::error(RpcError::InvalidParams, error);
}
DispatchResult
Server::handleCommand(Rpc::ViewAttachment const &command) {
  auto const &id = command.track;
  auto respond = [](std::optional<Viewable> const &viewable, QString const &error) {
    if (!viewable)
      return DispatchResult::error(RpcError::IdentifyFailed, error);
    return DispatchResult::ok(QJsonObject{{Q("path"), viewable->path}, {Q("kind"), viewable->kind},
                                         {Q("bytes"), static_cast<double>(viewable->bytes)}});
  };
  auto viewSmall = [&](QString const &data) {
    QString error;
    auto viewable = viewAttachmentData(QByteArray::fromBase64(data.toLatin1()), command.into, error);
    return respond(viewable, error);
  };
  if (id.startsWith(Q("small-cover-"))) {
    auto parent = m_session.track(id.mid(QStringLiteral("small-cover-").size()));
    if (parent && parent->isAttachment() && !parent->m_smallCoverData.isEmpty())
      return viewSmall(parent->m_smallCoverData);
  }
  for (auto const &attachment : m_session.config->m_attachments) {
    auto parent = RpcDetail::attachmentId(*attachment);
    if ((id == RpcDetail::smallAttachmentId(parent)) && !attachment->m_smallCoverData.isEmpty())
      return viewSmall(attachment->m_smallCoverData);
    if (id == parent) {
      QString error;
      auto viewable = viewAttachmentFile(attachment->m_fileName, command.into, error);
      return respond(viewable, error);
    }
  }

  // An attachment's bytes are only in the file, so looking at one means
  // reading it out -- the same shape as merge.chaptersOf. What comes back is a
  // path a front-end can hand to the desktop.
  //
  // The name and the extension are ours, not the file's, and the type is
  // sniffed rather than believed. See mkvtoolnix-core/attachments.h: on every
  // desktop the handler is chosen by the extension, so writing the extension
  // ourselves is the only thing that makes the allowlist mean anything.
  auto const &into = command.into;

  auto track = m_session.track(id);
  if (!track)
    return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));

  if (!track->isAttachment())
    return DispatchResult::error(RpcError::InvalidParams, Q("%1 is not an attachment").arg(id));

  auto file = track->m_file;
  if (!file)
    return DispatchResult::error(RpcError::UnknownObject, Q("%1 belongs to no file").arg(id));

  QString error;
  auto viewable = extractEmbeddedAttachment(*track, into, Q("attachment-row-%1").arg(id), error);

  return respond(viewable, error);
}}
