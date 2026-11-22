#include "common/common_pch.h"

#include <QFile>
#include <QFileInfo>
#include <QRegularExpression>
#include <QUuid>

#include "common/path.h"
#include "common/qt.h"
#include "mkvtoolnix-gui/merge/attachment.h"
#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"

namespace mtx::gui::Merge {

namespace {

struct PromotedOutput {
  QString source;
  QString destination;
  QString backup;
  bool hadDestination{};
  bool installed{};
};

void
collectSourcePaths(QList<Merge::SourceFilePtr> const &files,
                   QStringList &paths) {
  for (auto const &file : files) {
    paths << file->m_fileName;
    for (auto const &part : file->m_playlistFiles)
      paths << part.filePath();
    for (auto const &track : file->m_tracks)
      paths << track->m_tags << track->m_timestamps;

    collectSourcePaths(file->m_additionalParts, paths);
    collectSourcePaths(file->m_appendedFiles, paths);
  }
}

bool
isSourcePath(QString const &destination,
             QStringList const &sources) {
  auto target = mtx::fs::to_path(destination);
  return std::any_of(sources.begin(), sources.end(), [&target](auto const &source) {
    boost::system::error_code error;
    return boost::filesystem::equivalent(target, mtx::fs::to_path(source), error);
  });
}

}

bool
MuxOutput::publish(bool overwrite,
                   QStringList const &approvedPaths,
                   std::function<void(QString const &, bool)> const &report) const {
  QDir working{m_stage->path()};
  QList<PromotedOutput> outputs;
  auto transaction = QUuid::createUuid().toString(QUuid::WithoutBraces);

  for (auto const &name : working.entryList(QDir::Files | QDir::Hidden)) {
    auto destination = m_parent.filePath(name);
    QFileInfo info{destination};
    auto exists = info.exists() || info.isSymLink();

    if (exists && isSourcePath(destination, m_inputs)) {
      report(QY("The destination would overwrite a source file: %1").arg(destination), false);
      return false;
    }

#if defined(SYS_WINDOWS)
    auto approved = approvedPaths.contains(destination, Qt::CaseInsensitive);
#else
    auto approved = approvedPaths.contains(destination);
#endif
    if (exists && ((!overwrite && !approved) || !info.isFile())) {
      report(QY("The destination already exists: %1").arg(destination), false);
      return false;
    }

    outputs << PromotedOutput{
      working.filePath(name),
      destination,
      m_parent.filePath(Q(".mkvtoolnix-core-backup-%1-%2").arg(transaction, name)),
      exists,
      false,
    };
  }

  if (outputs.isEmpty()) {
    report(QY("Multiplexing produced no output files."), false);
    return false;
  }

  auto failed = false;
  for (auto &output : outputs) {
    if (isSourcePath(output.destination, m_inputs)) {
      report(QY("The destination would overwrite a source file: %1").arg(output.destination), false);
      failed = true;
      break;
    }

    // Keep the previous output recoverable until the replacement is in place.
    // This is especially important for split jobs: if output three fails, the
    // first two must not leave the destination as a mixture of old and new.
    if (output.hadDestination && !QFile::rename(output.destination, output.backup)) {
      report(QY("The file could not be moved into place: %1").arg(output.destination), false);
      failed = true;
      break;
    }

    if (!QFile::rename(output.source, output.destination)) {
      if (output.hadDestination)
        QFile::rename(output.backup, output.destination);

      report(QY("The file could not be moved into place: %1").arg(output.destination), false);
      failed = true;
      break;
    }

    output.installed = true;
  }

  if (failed) {
    for (auto it = outputs.rbegin(); it != outputs.rend(); ++it) {
      if (!it->installed)
        continue;

      QFile::remove(it->destination);
      if (it->hadDestination)
        QFile::rename(it->backup, it->destination);
    }

    return false;
  }

  // Only after every new output is secure can the old set be discarded.
  for (auto const &output : outputs) {
    if (!output.hadDestination || QFile::remove(output.backup))
      continue;

    report(QY("The previous output could not be removed: %1").arg(output.backup), true);
  }

  return true;
}

QString
MuxOutput::prepare(MuxConfig const &config,
                   QStringList &options) {
  QFileInfo wanted{config.m_destination};
  m_parent = wanted.absoluteDir();

  if (config.m_destination.isEmpty() || wanted.fileName().isEmpty() || !m_parent.exists())
    return QY("The destination must name a file in an existing directory: %1").arg(config.m_destination);

  m_inputs = { config.m_chapters, config.m_globalTags, config.m_segmentInfo };
  auto segmentReferences = config.m_segmentUIDs.split(QLatin1Char{','});
  segmentReferences << config.m_previousSegmentUID << config.m_nextSegmentUID;
  for (auto const &reference : segmentReferences)
    if (reference.startsWith(QLatin1Char{'='}))
      m_inputs << reference.mid(1);
  for (auto const &attachment : config.m_attachments)
    m_inputs << attachment->m_fileName;
  collectSourcePaths(config.m_files, m_inputs);
  m_inputs.removeAll(QString{});
  m_inputs.removeDuplicates();

  if (isSourcePath(wanted.absoluteFilePath(), m_inputs))
    return QY("The destination would overwrite a source file: %1").arg(config.m_destination);

  // Both front ends consume diagnostics from stdout. mkvmerge handles log
  // redirection before opening its mux output, outside these checks.
  if (options.contains(Q("--redirect-output")) || options.contains(Q("-r")))
    return QY("The front end captures multiplexing diagnostics. Remove --redirect-output or -r from the additional options.");

  auto at = options.indexOf(Q("--output"));
  if ((at < 0) || ((at + 1) >= options.size()))
    return QY("The multiplexing command has no destination file.");

  m_stage = std::make_unique<QTemporaryDir>(m_parent.filePath(Q(".mkvtoolnix-core-XXXXXX")));
  if (!m_stage->isValid())
    return QY("The multiplexing working directory could not be created: %1").arg(m_stage->errorString());

  options[at + 1] = m_stage->filePath(wanted.fileName());
  return {};
}

QStringList
existingMuxOutputs(MuxConfig const &config) {
  if (config.m_destination.isEmpty())
    return {};

  auto nativeDestination = QDir::toNativeSeparators(config.m_destination);
  QFileInfo destinationInfo{nativeDestination};

  QStringList paths;
  if (destinationInfo.exists() || destinationInfo.isSymLink())
    paths << destinationInfo.absoluteFilePath();

  if (!config.isSplittingEnabled())
    return paths;

  // When splitting, mkvmerge writes <base>-001.<suffix> rather than <base>.<suffix>,
  // so the files at risk are not the configured destination.
#if defined(SYS_WINDOWS)
  auto options = QRegularExpression::CaseInsensitiveOption;
#else
  auto options = QRegularExpression::NoPatternOption;
#endif

  auto name = destinationInfo.fileName();
  auto placeholders = QRegularExpression{Q("%([0-9]*d|c)")}.globalMatch(name);
  QString pattern;
  qsizetype offset{};
  while (placeholders.hasNext()) {
    auto match = placeholders.next();
    pattern += QRegularExpression::escape(name.mid(offset, match.capturedStart() - offset));
    pattern += match.captured(1) == Q("c") ? Q(".*") : Q("\\d+");
    offset = match.capturedEnd();
  }

  if (offset)
    pattern += QRegularExpression::escape(name.mid(offset));
  else {
    auto dot = name.lastIndexOf(QLatin1Char{'.'});
    auto split = dot < 0 ? name.size() : dot;
    pattern = QRegularExpression::escape(name.left(split)) + Q("-\\d+") + QRegularExpression::escape(name.mid(split));
  }

  auto re  = QRegularExpression{Q("^%1$").arg(pattern), options};
  auto dir = destinationInfo.dir();

  for (auto const &existing : dir.entryList(QDir::AllEntries | QDir::Hidden | QDir::System | QDir::NoDotAndDotDot, QDir::Name | QDir::IgnoreCase))
    if (re.match(existing).hasMatch())
      paths << dir.absoluteFilePath(existing);

  paths.removeDuplicates();
  return paths;
}

}
