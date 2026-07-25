/*
   mkvtoolnix-core — headless front-end support

   Adding identified files to a MuxConfig, without the Qt item models.

   The GUI performs this through SourceFileModel::addFilesAndTracks()
   (merge/source_file_model.cpp:342) and TrackModel::addTrackAtAppropriatePlace().
   Those classes do not merely display the file/track tree — they own operations
   on it, and those operations are part of the product's behaviour. Anything
   that is not a QAbstractItemModel therefore has to reimplement them.

   See doc/frontend-decoupling/README.md findings 6 and 15.
*/

#pragma once

#include "common/common_pch.h"

#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/source_file.h"

namespace mtx::gui::Core {

// Insertion priority, mirroring insertPriorityForTrack() /
// insertPriorityForSourceFile() in the two models. Lower sorts first.
int insertPriorityForTrack(Merge::Track const &track);
int insertPriorityForSourceFile(Merge::SourceFile const &file);

// Attaches tracks to same-type tracks of an existing file, mirroring
// TrackModel::appendTracks(). Exposed because removal needs it too, to move
// tracks that would otherwise be orphaned.
void appendTracksTo(Merge::MuxConfig &config, Merge::SourceFile *appendToFile, QList<Merge::TrackPtr> const &tracks);

// Adds identified files to the configuration the way the GUI would.
//
// Honours Settings::m_mergeSortFilesTracksByTypeWhenAdding, which is on by
// default and reorders both the file list and the track list by type.
void addFilesAndTracks(Merge::MuxConfig &config, QVector<Merge::SourceFilePtr> const &files);

}
