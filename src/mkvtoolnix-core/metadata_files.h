#pragma once

#include <functional>

#include <QSet>
#include <QStringList>

#include "mkvtoolnix-gui/merge/mux_config.h"

namespace mtx::gui::Core {

QString metadataReplacementPath(Merge::Track const &row);

// Copies row-owned edits alongside the destination and passes the snapshot to
// the serializer. A failed save removes its copies and leaves the live paths.
void saveWithMetadata(Merge::MuxConfigPtr const &config, QString const &target,
                      std::function<void(Merge::MuxConfigPtr const &)> const &save);

QSet<QString> referencedMetadataDirs(QStringList const &paths, QString const &parentDir);
QSet<QString> referencedMetadataDirs(Merge::MuxConfig const &config, QString const &parentDir);
QSet<QString> referencedBySiblingConfigs(QSet<QString> const &candidates, QString const &parentDir,
                                         QString const &excludingConfigPath);
void removeUnreferencedMetadataDirs(QSet<QString> const &candidates, QSet<QString> const &stillReferenced);

}
