/*
   mkvtoolnix-core — headless front-end support

   Extracting text subtitle tracks with mkvextract (and mkvmerge as a
   container bridge for non-Matroska, multi-part, and playlist inputs).
*/

#pragma once

#include "common/common_pch.h"

#include <optional>
#include <QStringList>

#include "mkvtoolnix-core/mux_runner.h"

namespace mtx::gui::Merge {
class Track;
}

namespace mtx::gui::Core {

/// File extension (`srt`, `ass`, `ssa`, `vtt`, `usf`) for an extractable text
/// subtitle codec, or empty when the track cannot be extracted as text.
std::optional<QString> subtitleExtensionFor(QString const &codec, QString const &codecId = {});

/// Authoritative check for whether a track can be extracted as text subtitles.
/// Shared by `merge.state` (`extractableExtension`) and `merge.extractSubtitle`.
/// When `reason` is non-null and extraction is disallowed, writes the user-facing error.
std::optional<QString> extractableSubtitleExtension(Merge::Track const &track, QString *reason = nullptr);

enum class ExtractAssetKind {
  Subtitle,
  Attachment,
  Chapters,
};

struct ExtractJob {
  ExtractAssetKind kind{ExtractAssetKind::Subtitle};
  QStringList      sourceFiles;
  int64_t          trackId{};
  uint64_t         attachmentUid{};
  uint64_t         attachmentOrdinal{};
  bool             allowVorbisBridge{};
  QString          destination;
  bool             directMatroska{true};
  bool             overwrite{};
  QStringList      protectedPaths;
  uint64_t         expectedTrackUid{};
  QString          expectedSubtitleExtension;
};

struct SubtitleExtractJob {
  QStringList sourceFiles;
  int64_t     trackId{};
  QString     destination;
  bool        directMatroska{true};
  bool        overwrite{};
  QStringList protectedPaths;
};

MuxOutcome runExtraction(ExtractJob const &job, MuxCallbacks const &callbacks = {});
MuxOutcome runSubtitleExtraction(SubtitleExtractJob const &job, MuxCallbacks const &callbacks = {});

}
