#pragma once

#include <QDateTime>
#include <QFileInfo>

namespace mtx::gui::Jobs {

inline bool
preferQueueFile(QString const &canonicalName,
                QString const &candidate, bool candidateAutoStarts,
                QString const &current, bool currentAutoStarts) {
  auto candidateInfo = QFileInfo{candidate};
  auto currentInfo   = QFileInfo{current};
  auto candidateCanonical = candidateInfo.fileName() == canonicalName;
  auto currentCanonical   = currentInfo.fileName() == canonicalName;
  if (candidateCanonical != currentCanonical)
    return candidateCanonical;

  // Orphaned aliases have no authoritative filename. Prefer a copy that won't
  // start automatically, then keep the most recently written state.
  if (candidateAutoStarts != currentAutoStarts)
    return !candidateAutoStarts;

  return candidateInfo.lastModified() > currentInfo.lastModified();
}

}
