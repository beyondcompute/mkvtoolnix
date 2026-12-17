#pragma once

#include <functional>
#include <memory>

#include <QDir>
#include <QList>
#include <QTemporaryDir>
#include <QVariant>

#include "mkvtoolnix-core/track_binding.h"

namespace mtx::gui::Merge {

class MuxConfig;

// An individual mux writes beside its final destination. Both front ends use
// the same checks when publishing the actual output names chosen by mkvmerge.
class MuxOutput {
public:
  QString prepare(MuxConfig const &config, QStringList &options, QString const &workingDirectory = {},
                  QList<Core::TrackedMatroskaSource> const *preVerifiedSources = nullptr);
  static QString checkExistingDestinations(MuxConfig const &config, QStringList const &options,
                                           bool overwrite, QVariantList const &approvedFiles,
                                           QString const &workingDirectory = {});
  bool publish(bool overwrite, QVariantList const &approvedFiles,
               std::function<void(QString const &, bool warning)> const &report) const;

private:
  QDir m_parent;
  std::unique_ptr<QTemporaryDir> m_stage;
  QStringList m_inputs;
  QList<Core::TrackedMatroskaSource> m_matroskaSources;
};

struct ResolvedPath {
  QString path;
  QString parentPath;
  QString fileName;
  bool    parentResolved{true};
};

ResolvedPath resolvePathParts(QString const &rawPath, QString const &baseDir = {});
QString resolvePathPreservingLeaf(QString const &rawPath, QString const &baseDir = {});

enum class OutputProtectionTarget {
  ProjectSave,
  MediaOrAsset,
};

QStringList activeAdditionalOptionTokens(MuxConfig const &config);
bool splitOutputMatches(QString const &splitDestination, QString const &candidatePath);
QStringList existingMuxOutputs(MuxConfig const &config);
QVariantList identifyMuxOutputs(QStringList const &paths);
QStringList collectInputPaths(MuxConfig const &config, QStringList const &options,
                              bool includeProjectFile = false, QString const &workingDirectory = {});
QStringList protectedInputPaths(MuxConfig const &config, QStringList const &options,
                                OutputProtectionTarget target, QString const &workingDirectory = {});
bool isSourcePath(QString const &destination, QStringList const &sources);

}
