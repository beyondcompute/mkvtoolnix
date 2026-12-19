#pragma once

#include <functional>

#include <QHash>
#include <QSet>
#include <QStringList>

#include "mkvtoolnix-gui/merge/mux_config.h"

namespace mtx::gui::Core {

QString metadataReplacementPath(Merge::Track const &row);
QString *metadataReplacementSlot(Merge::MuxConfig &config, Merge::Track &row);
QString metadataReplacementTarget(Merge::MuxConfig const &config, Merge::Track const &row);
QString metadataPathKey(QString const &path);
bool sameMetadataPath(QString const &a, QString const &b);
bool metadataReplacementActive(Merge::MuxConfig const &config, Merge::Track const &row);
bool hasActiveChaptersOwner(Merge::MuxConfig const &config);
bool hasStandaloneChapters(Merge::MuxConfig const &config);

// Copies row-owned edits (or only files under `onlyUnderDir` when non-empty), plus
// any explicitly tracked standalone chapter edits in `extraManagedPaths`, alongside
// the destination and passes the snapshot to the serializer. A failed save removes its
// copies and leaves the live paths.
void saveWithMetadata(Merge::MuxConfigPtr const &config, QString const &target,
                      std::function<void(Merge::MuxConfigPtr const &)> const &save,
                      QString const &onlyUnderDir = {},
                      QSet<QString> const &extraManagedPaths = {},
                      QHash<QString, QString> *publishedCache = nullptr);

QSet<QString> referencedMetadataDirs(QStringList const &paths, QString const &parentDir);
QSet<QString> referencedMetadataDirs(Merge::MuxConfig const &config, QString const &parentDir);
void removeUnreferencedMetadataDirs(QSet<QString> const &candidates, QSet<QString> const &stillReferenced);

}
