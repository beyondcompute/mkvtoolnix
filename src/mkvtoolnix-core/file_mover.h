/*
   mkvtoolnix-core — headless front-end support

   Moving files up and down, without the Qt item models.

   Mirrors SourceFileModel::moveSourceFilesUpOrDown(). This is the fiddliest of
   the tree operations: a selection can mix top-level and appended files, an
   appended file that runs off the end of its parent's list migrates to the
   adjacent parent, and a file whose neighbour already failed to move must not
   move either, or the selection would pass through itself.

   The corresponding rows in the model are, under each parent,
   [additional parts..., appended files...] — two separate bands that entries
   do not cross.

   See doc/frontend-decoupling/README.md findings 6 and 15, and
   tests/corpus/differential.rb, which checks this against the model it mirrors.
*/

#pragma once

#include "common/common_pch.h"

#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/source_file.h"

namespace mtx::gui::Core {

// Moves each of the given files one position up (or down) in the order the GUI
// would. Files that cannot move — already at a boundary, or blocked by a
// neighbour that could not move — stay put.
void moveFilesUpOrDown(Merge::MuxConfig &config, QList<Merge::SourceFile *> files, bool up);

}
