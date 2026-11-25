#include "common/common_pch.h"

#include <algorithm>

#include "mkvtoolnix-core/file_mover.h"
#include "mkvtoolnix-gui/merge/track.h"

namespace mtx::gui::Core {

namespace {

Merge::SourceFile *
parentOf(Merge::MuxConfig const &config,
         Merge::SourceFile const *file) {
  if (!file || file->isRegular())
    return nullptr;

  if (file->isAdditionalPart()) {
    for (auto const &candidate : config.m_files)
      for (auto const &part : candidate->m_additionalParts)
        if (part.get() == file)
          return candidate.get();
  }

  if (file->m_appendedTo)
    return file->m_appendedTo;

  for (auto const &candidate : config.m_files)
    for (auto const &appended : candidate->m_appendedFiles)
      if (appended.get() == file)
        return candidate.get();

  return nullptr;
}

// The model addresses everything by row, so the mirror needs the same notion of
// position: top-level files by their index in the configuration, appended files
// and additional parts by their index within the parent's band.
int
rowOf(Merge::MuxConfig const &config,
      Merge::SourceFile *file) {
  if (!file)
    return -1;

  if (file->isRegular()) {
    for (int idx = 0, count = config.m_files.size(); idx < count; ++idx)
      if (config.m_files.at(idx).get() == file)
        return idx;

    return -1;
  }

  auto parent = parentOf(config, file);

  if (!parent)
    return -1;

  if (file->isAdditionalPart()) {
    for (int idx = 0, count = parent->m_additionalParts.size(); idx < count; ++idx)
      if (parent->m_additionalParts.at(idx).get() == file)
        return idx;

    return -1;
  }

  // Appended files sit after the additional parts in the same list of rows.
  for (int idx = 0, count = parent->m_appendedFiles.size(); idx < count; ++idx)
    if (parent->m_appendedFiles.at(idx).get() == file)
      return parent->m_additionalParts.size() + idx;

  return -1;
}

// Mirrors SourceFileModel::sortSourceFiles(): regular files first, then
// appended ones ordered by parent and row. Reversed for downward moves, with
// the regular files partitioned back to the front.
void
sortForMove(Merge::MuxConfig const &config,
            QList<Merge::SourceFile *> &files,
            bool reverse) {
  QHash<Merge::SourceFile *, int> rows;

  for (auto const &file : files)
    rows[file] = rowOf(config, file);

  std::sort(files.begin(), files.end(), [&rows, &config](Merge::SourceFile *a, Merge::SourceFile *b) {
    auto rowA = rows[a];
    auto rowB = rows[b];

    if ( a->isRegular() &&  b->isRegular()) return rowA < rowB;
    if ( a->isRegular() && !b->isRegular()) return true;
    if (!a->isRegular() &&  b->isRegular()) return false;

    auto parentA = rowOf(config, parentOf(config, a));
    auto parentB = rowOf(config, parentOf(config, b));

    return (parentA < parentB) || ((parentA == parentB) && (rowA < rowB));
  });

  if (!reverse)
    return;

  std::reverse(files.begin(), files.end());
  std::stable_partition(files.begin(), files.end(), [](Merge::SourceFile *file) { return file->isRegular(); });
}

Merge::SourceFile *
fileAtRow(Merge::MuxConfig const &config,
          Merge::SourceFile *parent,
          int row) {
  if (!parent)
    return ((row >= 0) && (row < config.m_files.size())) ? config.m_files.at(row).get() : nullptr;

  auto additional = parent->m_additionalParts.size();

  if ((row >= 0) && (row < additional))
    return parent->m_additionalParts.at(row).get();

  auto appendedIdx = row - additional;

  return ((appendedIdx >= 0) && (appendedIdx < parent->m_appendedFiles.size()))
       ? parent->m_appendedFiles.at(appendedIdx).get()
       : nullptr;
}

}

void
moveFilesUpOrDown(Merge::MuxConfig &config,
                  QList<Merge::SourceFile *> files,
                  bool up) {
  sortForMove(config, files, !up);

  QHash<Merge::SourceFile *, bool> couldNotBeMoved;
  QHash<Merge::SourceFile *, bool> isSelected;

  auto direction = up ? -1 : +1;

  for (auto const &file : files) {
    isSelected[file] = true;

    auto parent = parentOf(config, file);

    // An appended file whose parent is also moving travels with it.
    if (!file->isRegular() && isSelected[parent])
      continue;

    auto row       = rowOf(config, file);
    auto targetRow = row + direction;

    if (row < 0)
      continue;

    auto neighbour = fileAtRow(config, file->isRegular() ? nullptr : parent, targetRow);

    // Blocked behind something that already failed to move.
    if (neighbour && couldNotBeMoved[neighbour]) {
      couldNotBeMoved[file] = true;
      continue;
    }

    if (file->isRegular()) {
      if ((targetRow < 0) || (targetRow >= config.m_files.size())) {
        couldNotBeMoved[file] = true;
        continue;
      }

      config.m_files.move(row, targetRow);
      continue;
    }

    if (!parent)
      continue;

    auto additional  = parent->m_additionalParts.size();
    auto appended    = parent->m_appendedFiles.size();
    auto lowerLimit  = file->isAdditionalPart() ? 0 : additional;
    auto upperLimit  = (file->isAdditionalPart() ? 0 : appended) + additional;

    // Still inside its own band: a plain reorder under the same parent.
    if ((lowerLimit <= targetRow) && (targetRow < upperLimit)) {
      if (file->isAdditionalPart())
        parent->m_additionalParts.move(row, targetRow);
      else
        parent->m_appendedFiles.move(row - additional, targetRow - additional);

      continue;
    }

    // Off the end of the band: migrate to the adjacent parent, if there is one.
    auto parentRow    = rowOf(config, parent);
    auto newParentRow = parentRow + direction;

    if ((newParentRow < 0) || (newParentRow >= config.m_files.size())) {
      couldNotBeMoved[file] = true;
      continue;
    }

    auto newParent = config.m_files.at(newParentRow).get();

    Merge::SourceFilePtr owned;
    auto &fromList = file->isAdditionalPart() ? parent->m_additionalParts : parent->m_appendedFiles;
    auto fromIdx   = file->isAdditionalPart() ? row : row - additional;

    owned = fromList.at(fromIdx);
    fromList.removeAt(fromIdx);

    auto newAdditional = newParent->m_additionalParts.size();
    auto newAppended   = newParent->m_appendedFiles.size();
    auto targetIdx     = up  && file->isAdditionalPart() ? newAdditional
                       : up                              ? newAdditional + newAppended
                       : !up && file->isAdditionalPart() ? 0
                       :                                   newAdditional;

    if (file->isAdditionalPart())
      newParent->m_additionalParts.insert(std::min<int>(targetIdx, newParent->m_additionalParts.size()), owned);
    else
      newParent->m_appendedFiles.insert(std::min<int>(std::max<int>(0, targetIdx - newAdditional), newParent->m_appendedFiles.size()), owned);

    file->m_appendedTo = newParent;
  }
}

}
