/*
   mkvtoolnix-core — headless front-end support

   Removing files from a MuxConfig, without the Qt item models.

   Counterpart to file_adder.h. The GUI does this through
   SourceFileModel::removeFiles() (merge/source_file_model.cpp) and
   TrackModel::removeTracks(); as with adding, those are operations on the tree
   rather than a view of it, so a headless front-end has to reimplement them.

   See doc/frontend-decoupling/README.md findings 6 and 15.
*/

#pragma once

#include "common/common_pch.h"

#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/source_file.h"

namespace mtx::gui::Core {

enum class FileRemoval { Close, Move };

// Removes the given files and everything that depends on them: appended files
// cascade, and every track belonging to a removed file goes with it.
//
// Tracks that were appended across a file boundary — an appended track whose
// own file survives but whose parent's file does not — are moved onto the
// first remaining file rather than being dropped, mirroring
// TrackModel::reDistributeAppendedTracksForFileRemoval().
void removeFiles(Merge::MuxConfig &config, QList<Merge::SourceFile *> const &files, FileRemoval removal = FileRemoval::Close);

}
