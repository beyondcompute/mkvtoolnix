#include "common/common_pch.h"

#include <memory>

#include <QDir>
#include <QFile>
#include <QFileInfo>
#include <QHash>
#include <QSet>
#include <QTemporaryDir>

#include "common/qt.h"
#include "mkvtoolnix-core/metadata_files.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/process_x.h"

namespace mtx::gui::Core {

QString
metadataReplacementPath(Merge::Track const &row) {
  if (!row.isChapters() && !row.isGlobalTags() && !row.isTags())
    return {};

  // Make sure a track-tags row still names an owner. Chapters/global tags need
  // no lookup, but this also keeps a detached or malformed tags row from being
  // presented as a working edit merely because its marker survived.
  if (row.isTags()) {
    if (!row.m_file)
      return {};

    auto hasOwner = std::any_of(row.m_file->m_tracks.begin(), row.m_file->m_tracks.end(), [&row](auto const &track) {
      return track->isRegular() && (track->m_id == row.m_id);
    });
    if (!hasOwner)
      return {};
  }

  // Chapters and global tags have one configuration-wide path even when
  // several source rows exist. The row's otherwise-unused `m_tags` remembers
  // which one owns an edit, whether that edit is currently included or not. It
  // is part of the ordinary track snapshot and serialization, so deselecting,
  // undoing and saving do not erase the edited file.
  return row.m_tags;
}

QString *
metadataReplacementSlot(Merge::MuxConfig &config,
                        Merge::Track &row) {
  if (row.isChapters())
    return &config.m_chapters;

  if (row.isGlobalTags())
    return &config.m_globalTags;

  if (!row.isTags() || !row.m_file)
    return nullptr;

  for (auto const &track : row.m_file->m_tracks)
    if (track->isRegular() && (track->m_id == row.m_id))
      return &track->m_tags;

  return nullptr;
}

QString
metadataReplacementTarget(Merge::MuxConfig const &config,
                          Merge::Track const &row) {
  if (row.isChapters())
    return config.m_chapters;

  if (row.isGlobalTags())
    return config.m_globalTags;

  if (!row.isTags() || !row.m_file)
    return {};

  for (auto const &track : row.m_file->m_tracks)
    if (track->isRegular() && (track->m_id == row.m_id))
      return track->m_tags;

  return {};
}

QString
metadataPathKey(QString const &path) {
  if (path.isEmpty())
    return {};

  return QDir::fromNativeSeparators(Merge::resolvePathPreservingLeaf(path));
}

bool
sameMetadataPath(QString const &a,
                 QString const &b) {
  auto keyA = metadataPathKey(a);
  auto keyB = metadataPathKey(b);
  return !keyA.isEmpty() && !keyB.isEmpty() && (keyA == keyB);
}

bool
metadataReplacementActive(Merge::MuxConfig const &config,
                          Merge::Track const &row) {
  auto replacement = metadataReplacementPath(row);
  return !replacement.isEmpty()
      && !row.m_muxThis
      && sameMetadataPath(metadataReplacementTarget(config, row), replacement);
}

bool
hasActiveChaptersOwner(Merge::MuxConfig const &config) {
  auto ownsFile = [&config](Merge::SourceFile const &file) {
    return std::any_of(file.m_tracks.begin(), file.m_tracks.end(), [&config](auto const &track) {
      return track->isChapters() && metadataReplacementActive(config, *track);
    });
  };
  for (auto const &file : config.m_files) {
    if (ownsFile(*file))
      return true;
    for (auto const &appended : file->m_appendedFiles)
      if (ownsFile(*appended))
        return true;
    for (auto const &part : file->m_additionalParts)
      if (ownsFile(*part))
        return true;
  }
  return false;
}

bool
hasStandaloneChapters(Merge::MuxConfig const &config) {
  return !config.m_chapters.trimmed().isEmpty() && !hasActiveChaptersOwner(config);
}

namespace {

QString
canonicalOrCleanDir(QString const &dirPath) {
  auto dir       = QDir{dirPath};
  auto canonical = dir.canonicalPath();
  return QDir::fromNativeSeparators(canonical.isEmpty() ? QDir::cleanPath(dir.absolutePath()) : canonical);
}

bool
isManagedMetadataPath(QString const &path) {
  if (path.isEmpty())
    return false;

  return QFileInfo{path}.absoluteDir().dirName().startsWith(Q("mkvtoolnix-metadata-"));
}

bool
isPathInsideDir(QString const &filePath,
                QString const &rootDir) {
  if (filePath.isEmpty() || rootDir.isEmpty())
    return false;

  auto root = canonicalOrCleanDir(rootDir);
  if (!root.endsWith(QLatin1Char{'/'}))
    root += QLatin1Char{'/'};

  QFileInfo info{filePath};
  auto parent = canonicalOrCleanDir(info.absolutePath()) + QLatin1Char{'/'};
#if defined(SYS_APPLE) || defined(SYS_WINDOWS)
  return parent.startsWith(root, Qt::CaseInsensitive);
#else
  return parent.startsWith(root);
#endif
}

bool
filesHaveSameContent(QString const &a,
                     QString const &b) {
  QFileInfo infoA{a};
  QFileInfo infoB{b};
  if (!infoA.isFile() || !infoB.isFile() || (infoA.size() != infoB.size()))
    return false;

  QFile fileA{a};
  QFile fileB{b};
  if (!fileA.open(QIODevice::ReadOnly) || !fileB.open(QIODevice::ReadOnly))
    return false;

  constexpr qint64 chunkSize = 64 * 1024;
  while (true) {
    auto bytesA = fileA.read(chunkSize);
    auto bytesB = fileB.read(chunkSize);
    if ((fileA.error() != QFile::NoError) || (fileB.error() != QFile::NoError) || (bytesA != bytesB))
      return false;
    if (bytesA.isEmpty())
      return fileA.atEnd() && fileB.atEnd();
  }
}

} // namespace

void
saveWithMetadata(Merge::MuxConfigPtr const &config,
                 QString const &target,
                 std::function<void(Merge::MuxConfigPtr const &)> const &save,
                 QString const &onlyUnderDir,
                 QSet<QString> const &extraManagedPaths,
                 QHash<QString, QString> *publishedCache) {
  auto eachTrack = [](Merge::MuxConfig const &mux, auto const &visit) {
    auto walk = [&visit](auto const &self, Merge::SourceFile const &file) -> void {
      for (auto const &track : file.m_tracks)
        visit(*track);
      for (auto const &child : file.m_appendedFiles)
        self(self, *child);
      for (auto const &part : file.m_additionalParts)
        self(self, *part);
    };
    for (auto const &file : mux.m_files)
      walk(walk, *file);
  };

  QSet<QString> editedPaths;
  auto collectPath = [&editedPaths, &onlyUnderDir](QString const &path) {
    if (path.isEmpty())
      return;
    if (!onlyUnderDir.isEmpty() && !isPathInsideDir(path, onlyUnderDir))
      return;
    editedPaths.insert(path);
  };
  eachTrack(*config, [&collectPath](Merge::Track const &track) {
    collectPath(metadataReplacementPath(track));
    // Re-encoded audio tracks can inherit `original->m_tags` independently of the original file's Tags row.
    if (track.isRegular())
      collectPath(track.m_tags);
  });
  if (!config->m_chapters.isEmpty()) {
    auto key = metadataPathKey(config->m_chapters);
    if ((!key.isEmpty() && extraManagedPaths.contains(key))
        || isManagedMetadataPath(config->m_chapters)
        || (!onlyUnderDir.isEmpty() && isPathInsideDir(config->m_chapters, onlyUnderDir)))
      collectPath(config->m_chapters);
  }

  if (editedPaths.isEmpty()) {
    save(config);
    return;
  }

  auto parent = QFileInfo{target}.absoluteDir();
  auto parentDir = parent.absolutePath();

  QSet<QString> pathsToCopy;
  for (auto const &path : editedPaths) {
    // Reuse edited metadata that already lives inside a persistent metadata
    // directory next to this project file instead of cloning and orphaning it.
    if (referencedMetadataDirs(QStringList{path}, parentDir).isEmpty()) {
      pathsToCopy.insert(path);
      continue;
    }

    // Reused managed assets can be deleted externally (or across sessions);
    // verify the file is readable before overwriting the target project.
    QFileInfo info{path};
    QFile reused{path};
    if (!info.isFile() || !reused.open(QIODevice::ReadOnly))
      throw Util::ProcessX{to_utf8(QY("The metadata file '%1' is missing or unreadable.").arg(path))};
  }

  if (pathsToCopy.isEmpty()) {
    save(config);
    return;
  }

  auto const canonicalParent = canonicalOrCleanDir(parentDir);
  QHash<QString, QString> copies;
  QStringList uncachedPathsToCopy;
  for (auto const &path : pathsToCopy) {
    auto key = metadataPathKey(path);
    if (key.isEmpty() || copies.contains(key))
      continue;
    if (publishedCache) {
      auto const cacheKey = canonicalParent + QChar{'\0'} + key;
      if (publishedCache->contains(cacheKey)) {
        auto const cachedDest = publishedCache->value(cacheKey);
        if (!referencedMetadataDirs(QStringList{cachedDest}, parentDir).isEmpty()
            && filesHaveSameContent(path, cachedDest)) {
          copies.insert(key, cachedDest);
          continue;
        }
      }
    }
    uncachedPathsToCopy.append(path);
  }

  if (uncachedPathsToCopy.isEmpty() && copies.isEmpty()) {
    save(config);
    return;
  }

  std::unique_ptr<QTemporaryDir> assets;
  QHash<QString, QString> newlyCopied;
  if (!uncachedPathsToCopy.isEmpty()) {
    parent.mkpath(Q("."));
    assets = std::make_unique<QTemporaryDir>(parent.filePath(Q("mkvtoolnix-metadata-XXXXXX")));
    if (!assets->isValid())
      throw Util::ProcessX{to_utf8(QY("Creating a directory for the project's metadata in '%1' failed: %2").arg(parent.path(), assets->errorString()))};

    for (auto const &path : uncachedPathsToCopy) {
      auto key = metadataPathKey(path);
      if (key.isEmpty() || copies.contains(key))
        continue;
      auto source = QFile{path};
      auto suffix = QFileInfo{path}.suffix();
      auto name   = QString::number(newlyCopied.size() + 1);
      if (!suffix.isEmpty())
        name += Q(".") + suffix;
      auto destination = QDir::toNativeSeparators(assets->filePath(name));
      if (!source.copy(destination))
        throw Util::ProcessX{to_utf8(QY("Copying the metadata file '%1' failed: %2").arg(path, source.errorString()))};
      copies.insert(key, destination);
      newlyCopied.insert(canonicalParent + QChar{'\0'} + key, destination);
    }
  }

  // Rewrite both the row markers and the mux options on the saved snapshot.
  // The live session and its undo history keep their original paths.
  auto relocate = [&copies](QString &path) {
    auto key = metadataPathKey(path);
    if (!key.isEmpty() && copies.contains(key))
      path = copies.value(key);
  };
  auto saved = std::make_shared<Merge::MuxConfig>(*config);
  relocate(saved->m_chapters);
  relocate(saved->m_globalTags);
  eachTrack(*saved, [&relocate](Merge::Track &track) {
    relocate(track.m_tags);
  });

  save(saved);
  if (assets)
    assets->setAutoRemove(false);
  if (publishedCache) {
    for (auto it = newlyCopied.constBegin(); it != newlyCopied.constEnd(); ++it)
      publishedCache->insert(it.key(), it.value());
  }
}

QSet<QString>
referencedMetadataDirs(QStringList const &paths,
                       QString const &parentDir) {
  auto expectedParent = canonicalOrCleanDir(parentDir);
  QSet<QString> dirs;

  for (auto const &path : paths) {
    if (path.isEmpty())
      continue;

    auto dir = QFileInfo{path}.absoluteDir();
    if (!dir.dirName().startsWith(Q("mkvtoolnix-metadata-")))
      continue;

    auto parent = dir;
    if (!parent.cdUp())
      continue;

    if (canonicalOrCleanDir(parent.absolutePath()) != expectedParent)
      continue;

    dirs.insert(canonicalOrCleanDir(dir.absolutePath()));
  }

  return dirs;
}

QSet<QString>
referencedMetadataDirs(Merge::MuxConfig const &config,
                       QString const &parentDir) {
  QStringList paths{config.m_chapters, config.m_globalTags};

  auto walk = [&paths](auto const &self, Merge::SourceFile const &file) -> void {
    for (auto const &track : file.m_tracks)
      paths << track->m_tags;
    for (auto const &child : file.m_appendedFiles)
      self(self, *child);
    for (auto const &part : file.m_additionalParts)
      self(self, *part);
  };
  for (auto const &file : config.m_files)
    walk(walk, *file);

  return referencedMetadataDirs(paths, parentDir);
}

void
removeUnreferencedMetadataDirs(QSet<QString> const &candidates,
                               QSet<QString> const &stillReferenced) {
  for (auto const &dirPath : candidates) {
    if (stillReferenced.contains(dirPath))
      continue;

    auto info = QFileInfo{dirPath};
    if (!info.isDir() || !info.fileName().startsWith(Q("mkvtoolnix-metadata-")))
      continue;

    QDir{dirPath}.removeRecursively();
  }
}

}
