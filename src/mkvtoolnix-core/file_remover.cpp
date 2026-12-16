#include "common/common_pch.h"

#include <QDir>

#include "mkvtoolnix-core/file_adder.h"
#include "mkvtoolnix-core/file_remover.h"
#include "mkvtoolnix-gui/merge/track.h"

namespace mtx::gui::Core {

namespace {

bool
sameMetadataPath(QString const &a,
                 QString const &b) {
  return !a.isEmpty()
      && !b.isEmpty()
      && (QDir::fromNativeSeparators(QDir::cleanPath(a)) == QDir::fromNativeSeparators(QDir::cleanPath(b)));
}

bool
hasSharedMetadataOwner(Merge::MuxConfig const &config,
                       Merge::TrackType type,
                       QString const &path) {
  if (path.isEmpty())
    return false;

  auto ownsReplacement = [&](Merge::Track const *track) {
    return track->isType(type) && !track->m_muxThis && sameMetadataPath(track->m_tags, path);
  };
  return std::any_of(config.m_tracks.begin(), config.m_tracks.end(), [&](auto const *track) {
    return ownsReplacement(track) || std::any_of(track->m_appendedTracks.begin(), track->m_appendedTracks.end(), ownsReplacement);
  });
}

void
removeTrack(Merge::MuxConfig &config,
            Merge::Track *track) {
  if (track->m_appendedTo) {
    track->m_appendedTo->m_appendedTracks.removeOne(track);
    return;
  }

  // A top-level track takes its appended tracks with it; they have nothing left
  // to attach to.
  for (auto const &appended : track->m_appendedTracks)
    appended->m_appendedTo = nullptr;

  track->m_appendedTracks.clear();
  config.m_tracks.removeOne(track);
}

// Appended tracks are detached before top-level ones, so that removing a parent
// does not invalidate the list being walked.
void
removeTracks(Merge::MuxConfig &config,
             QSet<Merge::Track *> const &tracks) {
  QList<Merge::Track *> topLevel;

  for (auto const &track : tracks)
    if (track->m_appendedTo)
      removeTrack(config, track);
    else
      topLevel << track;

  for (auto const &track : topLevel)
    removeTrack(config, track);
}

// An appended track whose own file survives but whose parent's file is being
// removed would be orphaned. The GUI moves those onto the first remaining file
// instead of dropping them; see
// TrackModel::reDistributeAppendedTracksForFileRemoval().
//
// Reachable only when track-level and file-level append relationships disagree,
// which today means a configuration produced by drag and drop.
QList<Merge::TrackPtr>
collectAppendedTracksToRedistribute(Merge::MuxConfig const &config,
                                    QSet<Merge::SourceFile *> const &filesToRemove) {
  QList<Merge::TrackPtr> owned;

  for (auto const &track : config.m_tracks)
    for (auto const &appended : track->m_appendedTracks) {
      if (filesToRemove.contains(appended->m_file))
        continue;

      if (appended->m_appendedTo && filesToRemove.contains(appended->m_appendedTo->m_file))
        for (auto const &candidate : appended->m_file->m_tracks)
          if (candidate.get() == appended)
            owned << candidate;
    }

  return owned;
}

void
reDistributeAppendedTracks(Merge::MuxConfig &config,
                           QList<Merge::TrackPtr> const &toRedistribute) {
  if (toRedistribute.isEmpty())
    return;

  Merge::SourceFile *targetFile{};
  for (auto const &track : config.m_tracks)
    if (track->isRegular()) {
      targetFile = track->m_file;
      break;
    }

  if (targetFile) {
    appendTracksTo(config, targetFile, toRedistribute);
    return;
  }

  // No surviving regular tracks remain to append onto: promote each surviving
  // appended file owning orphaned tracks to a top-level file so neither its
  // append flag nor its tracks are left dangling.
  QList<Merge::SourceFile *> orphanedFiles;
  for (auto const &track : toRedistribute)
    if (track->m_file && !orphanedFiles.contains(track->m_file))
      orphanedFiles << track->m_file;

  for (auto *file : orphanedFiles) {
    if (file->isAppended() && file->m_appendedTo) {
      auto &siblings = file->m_appendedTo->m_appendedFiles;
      Merge::SourceFilePtr owned;
      for (int idx = 0, count = siblings.size(); idx < count; ++idx)
        if (siblings.at(idx).get() == file) {
          owned = siblings.takeAt(idx);
          break;
        }
      if (owned) {
        owned->m_appended   = false;
        owned->m_appendedTo = nullptr;
        config.m_files << owned;
      }
    }

    for (auto const &track : file->m_tracks) {
      track->m_appendedTo = nullptr;
      if (!config.m_tracks.contains(track.get()))
        config.m_tracks << track.get();
    }
  }
}

void
removeOneFile(Merge::MuxConfig &config,
              Merge::SourceFile *file) {
  if (file->isAdditionalPart()) {
    for (auto const &parent : config.m_files)
      for (int idx = 0, count = parent->m_additionalParts.size(); idx < count; ++idx)
        if (parent->m_additionalParts.at(idx).get() == file) {
          parent->m_additionalParts.removeAt(idx);
          return;
        }
    return;
  }

  if (file->isAppended() && file->m_appendedTo) {
    auto &siblings = file->m_appendedTo->m_appendedFiles;

    for (int idx = 0, count = siblings.size(); idx < count; ++idx)
      if (siblings.at(idx).get() == file) {
        siblings.removeAt(idx);
        return;
      }

    return;
  }

  for (int idx = 0, count = config.m_files.size(); idx < count; ++idx)
    if (config.m_files.at(idx).get() == file) {
      config.m_files.removeAt(idx);
      return;
    }
}

}

void
removeFiles(Merge::MuxConfig &config,
            QList<Merge::SourceFile *> const &files,
            FileRemoval removal) {
  QSet<Merge::SourceFile *> filesToRemove{ files.begin(), files.end() };
  QSet<Merge::Track *>      tracksToRemove;

  // Removing a file removes everything appended to it.
  for (auto const &file : files) {
    for (auto const &track : file->m_tracks)
      tracksToRemove << track.get();

    for (auto const &appended : file->m_appendedFiles) {
      filesToRemove << appended.get();

      for (auto const &track : appended->m_tracks)
        tracksToRemove << track.get();
    }
  }

  auto closing = removal == FileRemoval::Close;
  auto hasEditedChapters = closing && hasSharedMetadataOwner(config, Merge::TrackType::Chapters, config.m_chapters);
  auto hasEditedGlobalTags = closing && hasSharedMetadataOwner(config, Merge::TrackType::GlobalTags, config.m_globalTags);
  auto toRedistribute = collectAppendedTracksToRedistribute(config, filesToRemove);
  removeTracks(config, tracksToRemove);
  reDistributeAppendedTracks(config, toRedistribute);

  // Only row-owned edits leave with an owner. Paths set on the configuration
  // directly remain usable after closing a source.
  if (hasEditedChapters && !hasSharedMetadataOwner(config, Merge::TrackType::Chapters, config.m_chapters))
    config.m_chapters.clear();
  if (hasEditedGlobalTags && !hasSharedMetadataOwner(config, Merge::TrackType::GlobalTags, config.m_globalTags))
    config.m_globalTags.clear();

  // Non-regular files first: a regular file may still be referenced as the
  // parent of an appended one while that one is being detached.
  QList<Merge::SourceFile *> regular;

  for (auto const &file : filesToRemove)
    if (!file->isRegular())
      removeOneFile(config, file);
    else
      regular << file;

  for (auto const &file : regular)
    removeOneFile(config, file);

  if (closing && config.m_files.isEmpty()) {
    config.m_firstInputFileName.clear();
    config.m_attachments.clear();
    config.m_chapters.clear();
  }
}

}
