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

namespace mtx::gui::Core {

/// File extension (`srt`, `ass`, `ssa`, `vtt`, `usf`) for an extractable text
/// subtitle codec, or empty when the track cannot be extracted as text.
std::optional<QString> subtitleExtensionFor(QString const &codec, QString const &codecId = {});

struct SubtitleExtractJob {
  QStringList sourceFiles;
  int64_t     trackId{};
  QString     destination;
  bool        directMatroska{true};
  bool        overwrite{};
  QStringList protectedPaths;
};

MuxOutcome runSubtitleExtraction(SubtitleExtractJob const &job, MuxCallbacks const &callbacks = {});

}
