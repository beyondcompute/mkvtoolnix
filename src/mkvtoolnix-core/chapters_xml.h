#pragma once

#include "common/common_pch.h"

#include <QString>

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

bool hasXmlExtension(QString const &path);
ChaptersValidation validateChaptersFile(QString const &path);
QString webmChapterWarning(QString const &path);
XmlClassification classifyOpenXml(QString const &path);

} // namespace mtx::gui::Core
