/*
   mkvtoolnix-core — headless front-end support

   Extracting text subtitle tracks with mkvextract (and mkvmerge as a
   container bridge for non-Matroska, multi-part, and playlist inputs).
*/

#pragma once

#include "common/common_pch.h"

#include <optional>
#include <variant>
#include <QStringList>

#include "mkvtoolnix-core/mux_runner.h"

namespace mtx::gui::Merge {
class Track;
}

namespace mtx::gui::Core {

/// File extension (`srt`, `ass`, `ssa`, `vtt`, `usf`) for an extractable text
/// subtitle codec, or empty when the track cannot be extracted as text.
std::optional<QString> subtitleExtensionFor(QString const &codec, QString const &codecId = {});

/// Default suggested file extension and accepted codec-equivalent extensions
/// for verifying an extractable text subtitle track.
struct SubtitleExtractSpec {
  QString     defaultExtension;
  QStringList acceptedExtensions;
};

/// Authoritative check for whether a track can be extracted as text subtitles.
/// Shared by `merge.state` (`extractableExtension`) and `merge.extract`.
/// When `reason` is non-null and extraction is disallowed, writes the user-facing error.
std::optional<SubtitleExtractSpec> extractableSubtitleSpec(Merge::Track const &track, QString *reason = nullptr);

struct SubtitleExtractTarget {
  int64_t             trackId{};
  uint64_t            expectedTrackUid{};
  SubtitleExtractSpec expectedSpec;
};

struct AttachmentExtractTarget {
  int64_t  trackId{};
  uint64_t attachmentUid{};
  uint64_t attachmentOrdinal{};
  bool     allowVorbisBridge{};
};

struct ChaptersExtractTarget {};

using ExtractTarget = std::variant<SubtitleExtractTarget, AttachmentExtractTarget, ChaptersExtractTarget>;

struct ExtractJob {
  ExtractTarget target;
  QStringList   sourceFiles;
  QString       destination;
  bool          directMatroska{true};
  bool          overwrite{};
  QStringList   protectedPaths;
};

MuxOutcome runExtraction(ExtractJob const &job, MuxCallbacks const &callbacks = {});

}
