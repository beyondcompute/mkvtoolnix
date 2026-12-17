#pragma once

#include "common/common_pch.h"
#include "common/unique_numbers.h"

#include <QString>
#include <QStringList>

namespace mtx::gui::Core {

enum class XmlRole {
  Media,
  Chapters,
  Unsupported,
  Invalid,
};

struct XmlClassification {
  XmlRole role{XmlRole::Media};
  QString error;
};

struct ChaptersValidation {
  bool ok{};
  int atomCount{};
  QString webmWarning;
  QString error;
};

/// Keeps upstream's process-global chapter/edition UID lists local to one parse
/// so repeated validation in a long-lived session neither leaks UIDs nor slows
/// down linearly across state reads.
struct ScopedChapterUidReset {
  ScopedChapterUidReset() { clear(); }
  ~ScopedChapterUidReset() { clear(); }

  ScopedChapterUidReset(ScopedChapterUidReset const &)            = delete;
  ScopedChapterUidReset &operator=(ScopedChapterUidReset const &) = delete;

private:
  static void clear() {
    clear_list_of_unique_numbers(UNIQUE_CHAPTER_IDS);
    clear_list_of_unique_numbers(UNIQUE_EDITION_IDS);
  }
};

bool hasXmlExtension(QString const &path);
ChaptersValidation validateChaptersFile(QString const &path);
QString webmChapterWarning(QString const &path);
QString chaptersUidCollisionWarning(QString const &standalonePath, QStringList const &embeddedMatroskaPaths);
XmlClassification classifyOpenXml(QString const &path);

} // namespace mtx::gui::Core
