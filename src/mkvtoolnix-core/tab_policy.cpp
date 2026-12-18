#include "common/common_pch.h"

#include "common/list_utils.h"
#include "common/qt.h"
#include "mkvtoolnix-core/destination.h"
#include "mkvtoolnix-core/metadata_files.h"
#include "mkvtoolnix-core/tab_policy.h"
#include "mkvtoolnix-gui/util/file.h"
#include "common/strings/formatting.h"
#include "mkvtoolnix-gui/merge/attachment.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/settings.h"
#include "mkvtoolnix-gui/util/string.h"

#include <array>

#include <QDir>
#include <QFileInfo>
#include <QRegularExpression>
#include <QSet>

namespace mtx::gui::Core {

namespace {

// The single-argument Tab::setTitleMaybe(): first non-empty wins, and only if
// the preference is on and nothing has been set yet.
void
setTitleMaybe(Merge::MuxConfig &config,
              QString const &title) {
  if (   !Util::Settings::get().m_autoSetFileTitle
      || title.isEmpty()
      || !config.m_title.isEmpty())
    return;

  config.m_title = title;
}

bool
hasCopiedAttachments(Merge::MuxConfig const &config) {
  for (auto const &attachment : config.m_attachments)
    if (attachment->m_copy)
      return true;

  for (auto const &file : config.m_files) {
    for (auto const &attached : file->m_attachedFiles)
      if (attached->m_muxThis)
        return true;

    for (auto const &appended : file->m_appendedFiles)
      for (auto const &attached : appended->m_attachedFiles)
        if (attached->m_muxThis)
          return true;
  }

  return false;
}

std::optional<QString>
checkRepeatedAppendSource(Merge::MuxConfig const &config) {
  for (auto const &parentTrack : config.m_tracks) {
    if (parentTrack->m_appendedTo || !parentTrack->isRegular())
      continue;

    QSet<Merge::SourceFile const *> seenFiles;
    if (parentTrack->m_file)
      seenFiles.insert(parentTrack->m_file);

    for (auto const &appended : parentTrack->m_appendedTracks) {
      if (!appended->m_muxThis || !appended->isRegular() || !appended->m_file)
        continue;

      if (seenFiles.contains(appended->m_file)) {
        auto name = QFileInfo{appended->m_file->m_fileName}.fileName();
        return Q("File \"%1\" has multiple tracks appended to the same output track. Select only one track from that file for this output track before multiplexing.")
          .arg(name.isEmpty() ? appended->m_file->m_fileName : name);
      }

      seenFiles.insert(appended->m_file);
    }
  }

  return {};
}

}

void
applyTitleFromFiles(Merge::MuxConfig &config,
                    QVector<Merge::SourceFilePtr> const &files) {
  for (auto const &file : files) {
    setTitleMaybe(config, file->m_properties.value(Q("title")).toString());

    if (mtx::file_type_e::ogm != file->m_type)
      continue;

    // OGM carries no container title, so the first named video track stands in.
    for (auto const &track : file->m_tracks)
      if (track->isVideo() && !track->m_name.isEmpty()) {
        setTitleMaybe(config, track->m_name);
        break;
      }
  }
}

bool
ensureAtLeastOneTrackEnabled(Merge::MuxConfig &config) {
  if (!Util::Settings::get().m_mergeEnsureAtLeastOneTrackEnabled)
    return false;

  // Note the braces. The GUI's copy of this declared the array without them,
  // leaving it indeterminate; with a dirtied stack it reads as all-true and the
  // feature silently does nothing. Fixed there too.
  std::array<bool, 3>              hasEnabledTrack{};
  std::array<Merge::Track *, 3>    firstTrack{};

  for (auto const &sourceFile : config.m_files) {
    if (sourceFile->m_appended)
      continue;

    for (auto const &track : sourceFile->m_tracks) {
      if (!mtx::included_in(track->m_type, Merge::TrackType::Video, Merge::TrackType::Audio, Merge::TrackType::Subtitles))
        continue;

      auto idx = track->m_type == Merge::TrackType::Video ? 0
               : track->m_type == Merge::TrackType::Audio ? 1
               :                                            2;

      if (track->m_trackEnabledFlag == 1)
        hasEnabledTrack[idx] = true;

      if (!firstTrack[idx])
        firstTrack[idx] = track.get();
    }
  }

  auto modified = false;

  for (auto idx = 0u; idx < hasEnabledTrack.size(); ++idx)
    if (!hasEnabledTrack[idx] && firstTrack[idx]) {
      firstTrack[idx]->m_trackEnabledFlag = 1;
      modified                            = true;
    }

  return modified;
}

std::optional<QString>
checkMissingAudioTrack(Merge::MuxConfig const &config) {
  auto policy = Util::Settings::get().m_mergeWarnMissingAudioTrack;

  if (policy == Util::Settings::MergeMissingAudioTrackPolicy::Never)
    return {};

  auto haveAudioTrack = false;

  for (auto const &file : config.m_files)
    for (auto const &track : file->m_tracks) {
      if (!track->isAudio())
        continue;

      if (track->m_muxThis)
        return {};

      haveAudioTrack = true;
    }

  if (!haveAudioTrack && (policy == Util::Settings::MergeMissingAudioTrackPolicy::IfAudioTrackPresent))
    return {};

  return Q("%1 %2")
    .arg(QY("With the current multiplex settings the destination file will not contain an audio track."))
    .arg(QY("Do you want to continue?"));
}

std::optional<QString>
checkReadyToMux(Merge::MuxConfig const &config) {
  // The GUI reads the destination out of its own widget; here it comes from
  // the configuration, which is the same value by the time a mux is asked for.
  auto destination = QDir::toNativeSeparators(config.m_destination);

  if (destination.isEmpty())
    return QY("You have to set the destination file name before you can start multiplexing or add a job to the job queue.");

  if (destination != Util::removeInvalidPathCharacters(destination))
    return QY("The destination file name is invalid and must be fixed before you can start multiplexing or add a job to the job queue.");

  if (effectiveWebmMode(config) && hasCopiedAttachments(config))
    return QY("WebM does not support attachments. Uncheck or remove all attachments before multiplexing.");

  if (auto appendError = checkRepeatedAppendSource(config); appendError)
    return appendError;

  return {};
}

bool
discardsFootage(Merge::MuxConfig const &config) {
  if (config.m_stopAfterVideoEnds
      || (config.m_splitMode == Merge::MuxConfig::SplitByParts)
      || (config.m_splitMode == Merge::MuxConfig::SplitByPartsFrames)
      || ((config.m_splitMode == Merge::MuxConfig::DoNotSplit) && config.isSplittingEnabled()))
    return true;

  for (auto const &token : Merge::activeAdditionalOptionTokens(config))
    if ((token == Q("--stop-after-video-ends"))
        || (token == Q("--split"))
        || token.startsWith(Q("--split=")))
      return true;

  return false;
}

std::optional<QString>
findExistingDestination(Merge::MuxConfig const &config) {
  auto paths = Merge::existingMuxOutputs(config);
  return paths.isEmpty() ? std::optional<QString>{} : QDir::toNativeSeparators(paths.first());
}

namespace {

// Mirrors Tab::findExistingAttachmentFileName(): both the files already carried
// by the source files and the attachments added by hand are candidates, matched
// on file name alone, case-insensitively.
std::optional<QString>
findExistingAttachmentName(Merge::MuxConfig const &config,
                           QString const &fileName) {
  auto wanted = fileName.toLower();

  for (auto const &file : config.m_files)
    for (auto const &attached : file->m_attachedFiles) {
      if (!attached->m_muxThis)
        continue;

      auto existing = QFileInfo{attached->m_name}.fileName();

      if (wanted == existing.toLower())
        return existing;
    }

  for (auto const &attachment : config.m_attachments) {
    auto existing = QFileInfo{attachment->m_fileName}.fileName();

    if (wanted == existing.toLower())
      return existing;
  }

  return {};
}

}

AttachmentAdmission
prepareAttachment(Merge::MuxConfig const &config,
                  QString const &fileName,
                  bool alwaysAdd) {
  QFileInfo info{fileName};

  // Matroska stores an attachment's size in a 32-bit field.
  if (info.size() > 0x7fffffff)
    return { AttachmentAdmission::Outcome::TooLarge, {}, Q(mtx::string::format_file_size(info.size())) };

  if (!alwaysAdd) {
    auto existing = findExistingAttachmentName(config, info.fileName());

    if (existing)
      return { AttachmentAdmission::Outcome::DuplicateName, {}, *existing };
  }

  auto attachment = std::make_shared<Merge::Attachment>(fileName);
  attachment->guessMIMEType();

  return { AttachmentAdmission::Outcome::Ok, attachment, {} };
}

bool
setMuxThis(Merge::Track &track,
           bool muxThis) {
  // An appended track can only be included if its parent is included and shares
  // the same track type; unmatched-type fallback attachments (file_adder.cpp)
  // must stay excluded so mkvmerge is never asked to append across track types.
  auto effective = muxThis
                && (!track.m_appendedTo
                    || (track.m_appendedTo->m_muxThis && (track.m_appendedTo->m_type == track.m_type)));

  if (effective == track.m_muxThis)
    return effective;

  track.m_muxThis = effective;

  // Same-type tracks appended to this track follow it; mismatched fallback
  // children stay excluded.
  for (auto const &appended : track.m_appendedTracks)
    appended->m_muxThis = effective && (appended->m_type == track.m_type);

  return effective;
}

std::optional<QString>
validateTrackCopy(Merge::MuxConfig const &config,
                  Merge::Track const &track,
                  bool copy) {
  if (copy && effectiveWebmMode(config) && track.isAttachment())
    return Q("WebM does not support attachments");

  if (copy && hasStandaloneChapters(config) && track.isChapters() && !track.m_tags.isEmpty())
    return Q("Remove external chapters first before reactivating edited embedded chapters.");

  return std::nullopt;
}

void
applyTrackCopy(Merge::MuxConfig &config,
               Merge::Track &track,
               bool copy) {
  auto slot = metadataReplacementSlot(config, track);
  if (slot && !track.m_tags.isEmpty()) {
    // Selecting an edited metadata row activates the replacement and keeps
    // the embedded row excluded. Deselecting parks the edit for later use.
    if (copy)
      *slot = track.m_tags;
    else if (sameMetadataPath(*slot, track.m_tags))
      slot->clear();
    setMuxThis(track, false);
    return;
  }
  setMuxThis(track, copy);
}

bool
effectiveTrackCopy(Merge::MuxConfig const &config,
                   Merge::Track const &track) {
  return metadataReplacementPath(track).isEmpty() ? track.m_muxThis : metadataReplacementActive(config, track);
}

}
