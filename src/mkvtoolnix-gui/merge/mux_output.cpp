#include "common/common_pch.h"

#include <QFile>
#include <QFileInfo>
#include <QRegularExpression>
#include <QUuid>

#if defined(SYS_WINDOWS)
# include <windows.h>
#else
# include <sys/stat.h>
#endif

#include "common/path.h"
#include "common/qt.h"
#include "common/strings/editing.h"
#include "mkvtoolnix-gui/merge/attachment.h"
#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/string.h"

namespace mtx::gui::Merge {

namespace {

struct PromotedOutput {
  QString source;
  QString destination;
  QString backup;
  bool hadDestination{};
  bool installed{};
};

QString
approvalPath(QString const &path) {
  auto absolute = QDir::cleanPath(QFileInfo{path}.absoluteFilePath());
#if defined(SYS_WINDOWS)
  return absolute.toCaseFolded();
#elif defined(SYS_APPLE)
  return absolute.normalized(QString::NormalizationForm_D).toCaseFolded();
#else
  return absolute;
#endif
}

QString
fileIdentity(QString const &path) {
#if defined(SYS_WINDOWS)
  auto native = QDir::toNativeSeparators(path).toStdWString();
  auto file   = CreateFileW(native.c_str(), FILE_READ_ATTRIBUTES, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                            nullptr, OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT, nullptr);
  if (file == INVALID_HANDLE_VALUE)
    return {};

  BY_HANDLE_FILE_INFORMATION info{};
  auto ok = GetFileInformationByHandle(file, &info);
  CloseHandle(file);
  if (!ok || (info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)))
    return {};

  auto pack = [](DWORD high, DWORD low) { return (static_cast<qulonglong>(high) << 32) | low; };
  return Q("%1:%2:%3:%4:%5").arg(info.dwVolumeSerialNumber)
    .arg(pack(info.nFileIndexHigh, info.nFileIndexLow)).arg(pack(info.nFileSizeHigh, info.nFileSizeLow))
    .arg(pack(info.ftCreationTime.dwHighDateTime, info.ftCreationTime.dwLowDateTime))
    .arg(pack(info.ftLastWriteTime.dwHighDateTime, info.ftLastWriteTime.dwLowDateTime));
#else
  struct stat info{};
  if ((lstat(mtx::fs::to_path(path).c_str(), &info) != 0) || !S_ISREG(info.st_mode))
    return {};

# if defined(SYS_APPLE)
  auto modified = info.st_mtimespec;
  auto changed  = info.st_ctimespec;
# else
  auto modified = info.st_mtim;
  auto changed  = info.st_ctim;
# endif
  return Q("%1:%2:%3:%4:%5|%6:%7").arg(static_cast<qulonglong>(info.st_dev)).arg(static_cast<qulonglong>(info.st_ino))
    .arg(info.st_size).arg(modified.tv_sec).arg(modified.tv_nsec).arg(changed.tv_sec).arg(changed.tv_nsec);
#endif
}

bool
hasApproval(QVariantMap const &approvedFiles,
            QString const &path) {
  auto identity = approvedFiles.value(approvalPath(path)).toString();
  return !identity.isEmpty() && (identity == fileIdentity(path));
}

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

QRegularExpression
splitOutputFileNameRegex(QString const &fileName) {
#if defined(SYS_WINDOWS) || defined(SYS_APPLE)
  auto options = QRegularExpression::CaseInsensitiveOption;
#else
  auto options = QRegularExpression::NoPatternOption;
#endif

  auto name = fileName;
#if defined(SYS_APPLE)
  name = name.normalized(QString::NormalizationForm_D);
#endif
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
    auto dot   = name.lastIndexOf(QLatin1Char{'.'});
    auto split = dot < 0 ? name.size() : dot;
    pattern    = QRegularExpression::escape(name.left(split)) + Q("-\\d+") + QRegularExpression::escape(name.mid(split));
  }

  return QRegularExpression{Q("^%1$").arg(pattern), options};
}

QString
normalizedDirectoryPath(QFileInfo const &info) {
  auto clean = QDir::cleanPath(info.absolutePath());
#if defined(SYS_APPLE)
  return clean.normalized(QString::NormalizationForm_D).toLower();
#elif defined(SYS_WINDOWS)
  return clean.toLower();
#else
  return clean;
#endif
}

QStringList
collectAdditionalOptionTokens(MuxConfig const &config) {
  QStringList tokens;
  auto globalAdditional = Q(mtx::string::strip_copy(to_utf8(config.m_additionalOptions)));
  if (!globalAdditional.isEmpty())
    tokens << Util::unescapeSplit(globalAdditional, Util::EscapeShellUnix);

  auto walkFiles = [&tokens](auto const &self, QList<SourceFilePtr> const &files) -> void {
    for (auto const &file : files) {
      for (auto const &track : file->m_tracks) {
        auto extra = Q(mtx::string::strip_copy(to_utf8(track->m_additionalOptions)));
        if (!extra.isEmpty())
          tokens << extra.split(QRegularExpression{Q(" +")}, Qt::SkipEmptyParts);
      }
      self(self, file->m_additionalParts);
      self(self, file->m_appendedFiles);
    }
  };
  walkFiles(walkFiles, config.m_files);
  return tokens;
}

void
collectOptionInputs(QStringList const &options,
                    QStringList &paths) {
  static auto const trackFileOptions = QStringList{Q("-t"), Q("--tags"), Q("--timestamps"), Q("--timecodes")};
  static auto const fileOptions = QStringList{Q("--chapters"), Q("--global-tags"), Q("--segmentinfo"), Q("--attach-file"), Q("--attach-file-once")};
  static auto const segmentOptions = QStringList{Q("--segment-uid"), Q("--link-to-previous"), Q("--link-to-next")};
  static auto const ifoTitle = QRegularExpression{Q("(?<=\\.ifo):[0-9]+$"), QRegularExpression::CaseInsensitiveOption};

  auto addValue = [&](QString const &option, QString const &value) {
    if (fileOptions.contains(option)) {
      auto path = value;
      if (option == Q("--chapters"))
        path.remove(ifoTitle);
      paths << path;
    } else if (trackFileOptions.contains(option)) {
      auto colon = value.indexOf(QLatin1Char{':'});
      if (colon >= 0)
        paths << value.mid(colon + 1).trimmed();
    } else if (segmentOptions.contains(option)) {
      auto references = option == Q("--segment-uid") ? value.split(QLatin1Char{','}) : QStringList{value};
      for (auto const &reference : references)
        if (reference.startsWith(QLatin1Char{'='}))
          paths << reference.mid(1);
    }
  };

  for (qsizetype idx = 0; idx < options.size(); ++idx) {
    auto const &option = options[idx];
    if (auto eq = option.indexOf(QLatin1Char{'='}); eq > 0 && option.startsWith(Q("--"))) {
      addValue(option.left(eq), option.mid(eq + 1));
      continue;
    }
    if (idx + 1 >= options.size())
      continue;
    if (fileOptions.contains(option) || trackFileOptions.contains(option) || segmentOptions.contains(option)) {
      addValue(option, options[idx + 1]);
      ++idx;
    }
  }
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

QStringList
collectInputPaths(MuxConfig const &config,
                  QStringList const &options,
                  bool includeProjectFile,
                  QString const &workingDirectory) {
  QStringList inputs = { config.m_chapters, config.m_globalTags, config.m_segmentInfo };
  if (includeProjectFile && !config.m_configFileName.isEmpty())
    inputs << config.m_configFileName;
  auto segmentReferences = config.m_segmentUIDs.split(QLatin1Char{','});
  segmentReferences << config.m_previousSegmentUID << config.m_nextSegmentUID;
  for (auto const &reference : segmentReferences)
    if (reference.startsWith(QLatin1Char{'='}))
      inputs << reference.mid(1);
  for (auto const &attachment : config.m_attachments)
    inputs << attachment->m_fileName;
  collectSourcePaths(config.m_files, inputs);
  collectOptionInputs(options, inputs);
  for (auto const &token : collectAdditionalOptionTokens(config)) {
    if (!token.isEmpty() && !token.startsWith(QLatin1Char{'-'}) && token != Q("(") && token != Q(")") && token != Q("+") && token != Q("=")) {
      inputs << token;
      auto stripped = token;
      while ((stripped.size() > 1) && (stripped.startsWith(QLatin1Char{'+'}) || stripped.startsWith(QLatin1Char{'='}))) {
        stripped = stripped.mid(1);
        inputs << stripped;
      }
    }
  }
  inputs.removeAll(QString{});
  if (!workingDirectory.isEmpty()) {
    QDir baseDir{workingDirectory};
    for (auto &entry : inputs)
      if (QFileInfo{entry}.isRelative())
        entry = QDir::toNativeSeparators(QDir::cleanPath(baseDir.absoluteFilePath(entry)));
  }
  inputs.removeDuplicates();
  return inputs;
}

QVariantList
identifyMuxOutputs(QStringList const &paths) {
  QVariantList files;
  for (auto const &path : paths)
    if (auto identity = fileIdentity(path); !identity.isEmpty())
      files << QVariantMap{{Q("path"), approvalPath(path)}, {Q("identity"), identity}};
  return files;
}

bool
MuxOutput::publish(bool overwrite,
                   QVariantList const &approvedFiles,
                   std::function<void(QString const &, bool)> const &report) const {
  QDir working{m_stage->path()};
  QList<PromotedOutput> outputs;
  auto transaction = QUuid::createUuid().toString(QUuid::WithoutBraces);
  QVariantMap approvals;
  for (auto const &value : approvedFiles) {
    auto approval = value.toMap();
    approvals.insert(approval.value(Q("path")).toString(), approval.value(Q("identity")));
  }

  for (auto const &name : working.entryList(QDir::Files | QDir::Hidden)) {
    auto destination = m_parent.filePath(name);
    QFileInfo info{destination};
    auto exists = info.exists() || info.isSymLink();

    if (exists && isSourcePath(destination, m_inputs)) {
      report(QY("The destination would overwrite a source file: %1").arg(destination), false);
      return false;
    }

    if (exists && ((!overwrite && !hasApproval(approvals, destination)) || (!info.isFile() && !info.isSymLink()) || info.isDir())) {
      report(QY("The destination already exists: %1").arg(destination), false);
      return false;
    }

    outputs << PromotedOutput{
      working.filePath(name),
      destination,
      m_parent.filePath(Q(".mkvtoolnix-core-backup-%1-%2").arg(transaction).arg(outputs.size())),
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

    auto approval = approvals.value(approvalPath(output.destination)).toString();
    if (output.hadDestination && !overwrite && (approval != fileIdentity(output.destination))) {
      report(QY("The destination changed after overwrite was approved: %1").arg(output.destination), false);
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

    // Opening the destination for publication may race another rename. A POSIX
    // rename itself updates ctime, so compare the remaining fields after moving it.
    if (output.hadDestination && !overwrite && (approval.section(u'|', 0, 0) != fileIdentity(output.backup).section(u'|', 0, 0))) {
      if (!QFile::rename(output.backup, output.destination))
        report(QY("The previous output is still available at: %1").arg(output.backup), false);
      report(QY("The destination changed after overwrite was approved: %1").arg(output.destination), false);
      failed = true;
      break;
    }

    if (!QFile::rename(output.source, output.destination)) {
      if (output.hadDestination && !QFile::rename(output.backup, output.destination))
        report(QY("The previous output could not be restored and is still available at: %1").arg(output.backup), false);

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

      if (!QFile::remove(it->destination)) {
        if (it->hadDestination)
          report(QY("The previous output could not be restored and is still available at: %1").arg(it->backup), false);
        continue;
      }
      if (it->hadDestination && !QFile::rename(it->backup, it->destination))
        report(QY("The previous output could not be restored and is still available at: %1").arg(it->backup), false);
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
MuxOutput::checkExistingDestinations(MuxConfig const &config,
                                     QStringList const &options,
                                     bool overwrite,
                                     QVariantList const &approvedFiles,
                                     QString const &workingDirectory) {
  if (overwrite || config.isSplittingEnabled())
    return {};

  QVariantMap approvals;
  for (auto const &value : approvedFiles) {
    auto approval = value.toMap();
    approvals.insert(approval.value(Q("path")).toString(), approval.value(Q("identity")));
  }

  auto inputs = collectInputPaths(config, options, true, workingDirectory);
  for (auto const &existing : existingMuxOutputs(config)) {
    QFileInfo info{existing};
    auto present = info.exists() || info.isSymLink();
    if (!present)
      continue;

    if (isSourcePath(existing, inputs))
      return QY("The destination would overwrite a source file: %1").arg(existing);

    if (!hasApproval(approvals, existing) || (!info.isFile() && !info.isSymLink()) || info.isDir())
      return QY("The destination already exists: %1").arg(existing);
  }

  return {};
}

QString
MuxOutput::prepare(MuxConfig const &config,
                   QStringList &options,
                   QString const &workingDirectory) {
  QFileInfo wanted{config.m_destination};
  m_parent = wanted.absoluteDir();

  if (config.m_destination.isEmpty()
      || wanted.fileName().isEmpty()
      || (wanted.fileName() == Q("."))
      || (wanted.fileName() == Q(".."))
      || wanted.isDir()
      || !m_parent.exists())
    return QY("The destination must name a file in an existing directory: %1").arg(config.m_destination);

  m_inputs = collectInputPaths(config, options, true, workingDirectory);

  if (isSourcePath(wanted.absoluteFilePath(), m_inputs))
    return QY("The destination would overwrite a source file: %1").arg(config.m_destination);

  auto at = options.indexOf(Q("--output"));
  if ((at < 0) || ((at + 1) >= options.size()))
    return QY("The multiplexing command has no destination file.");

  // Both front ends consume diagnostics from stdout. mkvmerge's handle_common_args
  // intercepts exact `-r` / `--redirect-output` anywhere in argv before option
  // values are parsed, whereas destination / option-file overrides can only come
  // from user-supplied additional options (not legitimate `--title` or
  // `--attachment-name` values starting with `@`, `-o`, or `-r`).
  for (auto const &opt : options) {
    if (opt == Q("--redirect-output") || opt == Q("-r"))
      return QY("The front end captures multiplexing diagnostics. Remove --redirect-output or -r from the additional options.");
  }

  for (auto const &opt : collectAdditionalOptionTokens(config)) {
    if (opt == Q("--redirect-output") || opt.startsWith(Q("--redirect-output=")) ||
        (opt.startsWith(Q("-r")) && !opt.startsWith(Q("--"))))
      return QY("The front end captures multiplexing diagnostics. Remove --redirect-output or -r from the additional options.");

    if (opt == Q("-o") || (opt.startsWith(Q("-o")) && !opt.startsWith(Q("--"))) ||
        opt == Q("--output") || opt.startsWith(Q("--output=")) ||
        opt.startsWith(QLatin1Char{'@'}))
      return QY("The multiplexing destination cannot be overridden in additional options.");
  }

  m_stage = std::make_unique<QTemporaryDir>(m_parent.filePath(Q(".mkvtoolnix-core-XXXXXX")));
  if (!m_stage->isValid())
    return QY("The multiplexing working directory could not be created: %1").arg(m_stage->errorString());

  options[at + 1] = m_stage->filePath(wanted.fileName());
  return {};
}

bool
splitOutputMatches(QString const &splitDestination,
                   QString const &candidatePath) {
  if (splitDestination.isEmpty() || candidatePath.isEmpty())
    return false;

  QFileInfo splitInfo{QDir::toNativeSeparators(splitDestination)};
  QFileInfo candidateInfo{QDir::toNativeSeparators(candidatePath)};
  if (normalizedDirectoryPath(splitInfo) != normalizedDirectoryPath(candidateInfo))
    return false;

  auto candidateName = candidateInfo.fileName();
#if defined(SYS_APPLE)
  candidateName = candidateName.normalized(QString::NormalizationForm_D);
#endif
  return splitOutputFileNameRegex(splitInfo.fileName()).match(candidateName).hasMatch();
}

QStringList
activeAdditionalOptionTokens(MuxConfig const &config) {
  QStringList tokens;
  auto globalAdditional = Q(mtx::string::strip_copy(to_utf8(config.m_additionalOptions)));
  if (!globalAdditional.isEmpty())
    tokens << Util::unescapeSplit(globalAdditional, Util::EscapeShellUnix);

  // Match SourceFile::buildMkvmergeOptions + Track::buildMkvmergeOptions: only
  // enabled regular tracks under top-level or appended files reach mkvmerge.
  auto walkFiles = [&tokens](auto const &self, QList<SourceFilePtr> const &files) -> void {
    for (auto const &file : files) {
      for (auto const &track : file->m_tracks) {
        if (!track->isRegular() || !track->m_muxThis || (track->m_appendedTo && !track->m_appendedTo->m_muxThis))
          continue;

        auto extra = Q(mtx::string::strip_copy(to_utf8(track->m_additionalOptions)));
        if (!extra.isEmpty())
          tokens << extra.split(QRegularExpression{Q(" +")}, Qt::SkipEmptyParts);
      }
      self(self, file->m_appendedFiles);
    }
  };
  walkFiles(walkFiles, config.m_files);
  return tokens;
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
  auto re  = splitOutputFileNameRegex(destinationInfo.fileName());
  auto dir = destinationInfo.dir();

  for (auto const &existing : dir.entryList(QDir::AllEntries | QDir::Hidden | QDir::System | QDir::NoDotAndDotDot, QDir::Name | QDir::IgnoreCase)) {
#if defined(SYS_APPLE)
    auto candidate = existing.normalized(QString::NormalizationForm_D);
#else
    auto const &candidate = existing;
#endif
    if (re.match(candidate).hasMatch())
      paths << dir.absoluteFilePath(existing);
  }

  paths.removeDuplicates();
  return paths;
}

}
