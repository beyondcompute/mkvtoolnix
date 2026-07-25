/*
   mkvtoolnix-core — headless front-end support

   Rules that live inside Merge::Tab rather than in the item models.

   These are the ~800 lines the GUI keeps in a QWidget: not layout or wiring,
   but decisions about what a configuration should contain. A front-end that
   skips them produces a configuration the GUI would not, which is how
   firstInputFileName came to be missing (see README finding 16).

   As with destination.h, each of these returns or applies a decision without
   touching a widget, and takes its inputs explicitly rather than reaching for
   MainWindow.

   Caveat on verification: the differential harness drives the item models, and
   these rules are above the models, so nothing checks them against the running
   GUI automatically. They rest on the manual comparison in finding 16 and on
   the corpus. See testing.md §8.
*/

#pragma once

#include "common/common_pch.h"

#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/source_file.h"

namespace mtx::gui::Core {

// Mirrors Tab::setTitleMaybe(). Takes the segment title from the first
// identified file that offers one, and never overwrites a title already set.
// OGM files additionally offer the name of their first video track.
void applyTitleFromFiles(Merge::MuxConfig &config, QVector<Merge::SourceFilePtr> const &files);

// Sets a track's "copy this track" flag and repairs the invariant that the GUI
// maintains in three separate places (Tab::onTrackItemChanged,
// onMuxThisChanged, toggleMuxThisForSelectedTracks): an appended track cannot
// be muxed unless its parent is, and everything appended to a track follows
// that track.
//
// Returns the flag actually applied, which is not necessarily the one asked
// for -- requesting true on a track whose parent is excluded yields false.
bool setMuxThis(Merge::Track &track, bool muxThis);

}
