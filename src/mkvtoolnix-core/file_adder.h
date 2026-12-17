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

// Mirrors SourceFileModel::appendFilesAndTracks(): joins the given files onto
// the end of an existing one, so mkvmerge concatenates them rather than muxing
// them side by side. This is the "Append" half of the GUI's add/append pair.
//
// The target is resolved to a top-level file first. Appending *to* an already
// appended file appends to its parent instead, because the model reaches for
// Util::toTopLevelIdx() before doing anything -- there is only one level of
// appending, and a front-end that expected otherwise would build a tree the
// serialiser cannot represent.
void appendFilesTo(Merge::MuxConfig &config, Merge::SourceFile *appendTo, QVector<Merge::SourceFilePtr> const &files);

// Moves files that are *already open* between levels, keeping the objects.
//
// The pair below has no counterpart in the Qt GUI, which cannot change an append
// relationship at all: appending is decided when a file is added, and its drag and
// drop refuses both directions. So there is no model to mirror here, and these are
// composed of the two that do mirror one -- removeFiles() and the adders above --
// rather than editing the lists by hand. That is deliberate: it keeps the rules
// about where a file and its tracks belong in the mirrored code, where a change
// upstream can be followed.
//
// Keeping the object is the point. A front-end that wanted this could close the
// file and open it again -- and did -- but that reads it off the disk a second
// time, and what comes back is a different object: new ids, the selections a newly
// added file gets, and nothing left of what a scan measured. Moving it changes
// where it sits and nothing else.
//
// Neither checks whether the move is allowed; both assume a caller that has. See
// the dispatch in rpc.cpp for the refusals -- a file that is not appended has
// nothing to un-append from, and a file with files appended to it cannot itself be
// appended, because only one level of appending exists.

// An appended file becomes a file of its own, with its tracks back in the top-level
// track list. Its selections are untouched.
void unappendFiles(Merge::MuxConfig &config, QList<Merge::SourceFile *> const &files);

// The other direction. Note this one *does* change selections: appendTracksTo()
// gives each moved track the m_muxThis of the track it joins, because mkvmerge
// concatenates the two and an appended track that disagreed with its parent about
// being in the output would be a track that is half there.
void appendOpenFiles(Merge::MuxConfig &config, Merge::SourceFile *appendTo, QList<Merge::SourceFile *> const &files);

// Adds identified files to the configuration, preserving caller order for
// unrelated inputs while grouping unambiguous same-directory sequences at their
// earliest member's slot when sequence reconstruction is enabled.
//
// Honours Settings::m_mergeSortFilesTracksByTypeWhenAdding, which is on by
// default and orders inserted top-level files and tracks by type.
void addFilesAndTracks(Merge::MuxConfig &config, QVector<Merge::SourceFilePtr> const &files);

}
