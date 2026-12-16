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
  int atomCount{};
  bool webmLosesAttributes{};
};

struct ChaptersValidation {
  bool ok{};
  int atomCount{};
  bool webmLosesAttributes{};
  QString error;
};

bool hasXmlExtension(QString const &path);
ChaptersValidation validateChaptersFile(QString const &path);
XmlClassification classifyOpenXml(QString const &path);

} // namespace mtx::gui::Core
