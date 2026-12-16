#include "common/common_pch.h"

#include <QDir>
#include <QFileInfo>

#include "common/qt.h"
#include "common/webm.h"
#include "mkvtoolnix-core/destination.h"
#include "mkvtoolnix-core/job_queue.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/file.h"
#include "mkvtoolnix-gui/util/settings.h"
#include "mkvtoolnix-gui/util/string.h"

namespace mtx::gui::Core {

namespace {

QString
destinationKey(QString const &path) {
  auto clean = QDir::toNativeSeparators(QDir::cleanPath(QFileInfo{path}.absoluteFilePath()));
#if defined(SYS_APPLE)
  return clean.normalized(QString::NormalizationForm_D).toLower();
#elif defined(SYS_WINDOWS)
  return clean.toLower();
#else
  return clean;
#endif
}

bool
hasWebmAdditionalOption(Merge::MuxConfig const &config) {
  for (auto const &token : Merge::activeAdditionalOptionTokens(config))
    if ((token == Q("-w")) || (token == Q("--webm")))
      return true;
  return false;
}

}

DestinationEnv
DestinationEnv::defaults() {
  return {
    [](QString const &fileName) {
      QFileInfo info{fileName};
      return info.exists() || info.isSymLink();
    },
    []() {
      QVector<PendingJobOutput> outputs;
      JobQueue queue;
      if (!QDir{queue.directory()}.exists())
        return outputs;

      queue.load();
      for (auto const &job : queue.jobs()) {
        if (!job->config || job->config->m_destination.isEmpty())
          continue;
        if (   (job->status != QueuedJob::Status::PendingManual)
            && (job->status != QueuedJob::Status::PendingAuto)
            && (job->status != QueuedJob::Status::Running))
          continue;

        outputs.push_back({job->config->m_destination, job->config->isSplittingEnabled()});
      }
      return outputs;
    },
  };
}

bool
effectiveWebmMode(Merge::MuxConfig const &config) {
  return config.m_webmMode
      || hasWebmAdditionalOption(config)
      || is_webm_file_name(to_utf8(config.m_destination));
}

QString
suggestOutputFileNameExtension(Merge::MuxConfig const &config) {
  auto hasTracks = false, hasVideo = false, hasAudio = false, hasStereoscopy = false;

  for (auto const &track : config.m_tracks) {
    if (!track->m_muxThis)
      continue;

    hasTracks = true;

    if (track->isVideo()) {
      hasVideo = true;

      if (track->m_stereoscopy >= 2)
        hasStereoscopy = true;

    } else if (track->isAudio())
      hasAudio = true;
  }

  return (config.m_webmMode || hasWebmAdditionalOption(config)) ? Q("webm")
       : hasStereoscopy                                       ? Q("mk3d")
       : hasVideo          ? Q("mkv")
       : hasAudio          ? Q("mka")
       : hasTracks         ? Q("mks")
       :                     Q("mkv");
}

namespace {

constexpr qsizetype kMaxFileNameBytes = 240;

qsizetype
encodedFileNameBytes(QString const &name) {
#if defined(SYS_APPLE)
  return name.normalized(QString::NormalizationForm_D).toUtf8().size();
#else
  return name.toUtf8().size();
#endif
}

QString
fitBaseNameToFileNameLimit(QString baseName,
                           QString const &tail) {
  baseName = Util::removeInvalidPathCharacters(std::move(baseName));
  auto cleanTail = Util::removeInvalidPathCharacters(tail);

  if (encodedFileNameBytes(baseName + cleanTail) <= kMaxFileNameBytes)
    return baseName + cleanTail;

  while (!baseName.isEmpty() && (encodedFileNameBytes(baseName + cleanTail) > kMaxFileNameBytes)) {
    while (!baseName.isEmpty() && (baseName.back().isMark() || baseName.back().isLowSurrogate()))
      baseName.chop(1);
    if (!baseName.isEmpty())
      baseName.chop(1);
  }

  return (baseName.isEmpty() ? Q("output") : baseName) + cleanTail;
}

// Mirrors Tab::generateUniqueOutputFileName().
QString
generateUniqueName(Merge::MuxConfig const &config,
                   QString const &baseName,
                   QDir const &outputDir,
                   DestinationEnv const &env,
                   QString &uniquenessSuffix) {
  auto &settings     = Util::Settings::get();
  auto suffix        = suggestOutputFileNameExtension(config);
  auto pending       = settings.m_uniqueOutputFileNames ? env.pendingJobOutputs() : QVector<PendingJobOutput>{};
  auto configSplits  = config.isSplittingEnabled();

  auto conflictsWithPending = [&](QString const &candidate) {
    auto key = destinationKey(candidate);
    for (auto const &item : pending) {
      if ((key == destinationKey(item.destination)) || (candidate == item.destination))
        return true;
      if (item.splitting && Merge::splitOutputMatches(item.destination, candidate))
        return true;
      if (configSplits && Merge::splitOutputMatches(candidate, item.destination))
        return true;
    }
    return false;
  };

  for (auto idx = 0; ; ++idx) {
    auto candidateSuffix = idx ? Q(" (%1)").arg(idx) : QString{};
    auto candidateName   = fitBaseNameToFileNameLimit(baseName, Q("%1.%2").arg(candidateSuffix).arg(suffix));
    auto candidate       = QDir::toNativeSeparators(QFileInfo{outputDir, candidateName}.absoluteFilePath());

    if (!settings.m_uniqueOutputFileNames || (!env.fileExists(candidate) && !conflictsWithPending(candidate))) {
      uniquenessSuffix = candidateSuffix;
      return candidate;
    }
  }
}

}

DestinationResult
computeDestination(Merge::MuxConfig const &config,
                   QString const &currentDestination,
                   bool force,
                   DestinationEnv const &env) {
  auto &settings = Util::Settings::get();
  auto policy    = settings.m_outputFileNamePolicy;

  QString anchorFileName;
  if (!config.m_files.isEmpty()) {
    if (settings.m_autoDestinationOnlyForVideoFiles) {
      auto itr = std::find_if(config.m_files.begin(), config.m_files.end(),
                              [](auto const &file) { return file->hasVideoTrack(); });
      if (itr != config.m_files.end())
        anchorFileName = (*itr)->m_fileName;
    } else
      anchorFileName = config.m_files.first()->m_fileName;
  } else
    anchorFileName = config.m_firstInputFileName;

  if (   !force
      && (   (Util::Settings::DontSetOutputFileName == policy)
          || anchorFileName.isEmpty()))
    return {};

  // Don't override a destination the user typed themselves: it differs from
  // whatever was last generated automatically (including when none was derived yet).
  if (   !force
      && !currentDestination.isEmpty()
      && (QDir::toNativeSeparators(currentDestination) != QDir::toNativeSeparators(config.m_destinationAuto)))
    return {};

  QFileInfo anchorFileInfo{anchorFileName};
  QDir outputDir;

  if (Util::Settings::ToPreviousDirectory == policy)
    outputDir = settings.m_lastOutputDir;

  else if (Util::Settings::ToFixedDirectory == policy)
    outputDir = settings.m_fixedOutputDir;

  else if (Util::Settings::ToRelativeOfFirstInputFile == policy)
    outputDir = QDir{ anchorFileInfo.absoluteDir().path() + Q("/") + settings.m_relativeOutputDir.path() };

  else if ((Util::Settings::ToSameAsFirstInputFile == policy) || force)
    outputDir = anchorFileInfo.absoluteDir();

  else
    return {};

  // Unset or relative configured directories (such as QDir{""} -> ".") must not
  // resolve against the core process's working directory (which may be a
  // disposable scratch directory). Fall back to the anchor input's directory.
  if (   ((Util::Settings::ToPreviousDirectory == policy) || (Util::Settings::ToFixedDirectory == policy))
      && (outputDir.path().isEmpty() || (outputDir.path() == Q(".")) || !outputDir.isAbsolute()))
    outputDir = anchorFileInfo.absoluteDir();

  auto cleanedTitle  = Util::replaceInvalidFileNameCharacters(config.m_title);
  auto directoryName = anchorFileInfo.dir().dirName();
  auto baseName      = settings.m_mergeSetDestinationFromTitle     && !cleanedTitle.isEmpty()  ? cleanedTitle
                     : settings.m_mergeSetDestinationFromDirectory && !directoryName.isEmpty() ? directoryName
                     :                                                                          anchorFileInfo.completeBaseName();

  DestinationResult result;
  result.destination = generateUniqueName(config, baseName, outputDir, env, result.uniquenessSuffix);
  result.changed     = true;

  return result;
}

void
applyDestination(Merge::MuxConfig &config,
                 DestinationResult const &result) {
  if (!result.changed)
    return;

  config.m_destinationAuto             = result.destination;
  config.m_destination                 = result.destination;
  config.m_destinationUniquenessSuffix = result.uniquenessSuffix;
}

}
