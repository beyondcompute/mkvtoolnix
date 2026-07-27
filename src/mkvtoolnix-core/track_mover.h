/*
   mkvtoolnix-core — headless front-end support

   Moving tracks up and down, without the Qt item models.

   Mirrors TrackModel::moveTracksUpOrDown() (merge/track_model.cpp:613-690).
   The shape is the same as file_mover.h's, and so are the traps:

     - a selection can mix top-level and appended tracks;
     - an appended track that runs off the end of its parent's list migrates to
       the adjacent parent — but only to one of the *same type*, because a
       subtitle track cannot be appended to a video track;
     - a track whose neighbour already failed to move must not move either, or
       the selection passes through itself;
     - an appended track whose parent is also selected does not move on its own:
       the parent carries it.

   Track order is what MuxConfig::buildTrackOrder() turns into --track-order, so
   this is the operation behind "put the English audio first".

   This is reimplementation, not characterisation — there was no headless
   version to record — so tests/corpus/differential.rb is the oracle, checking
   it against the real TrackModel for identical operation sequences.
*/

#pragma once

#include "common/common_pch.h"

#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/track.h"

namespace mtx::gui::Core {

// Moves each of the given tracks one position up (or down) in the order the GUI
// would. Tracks that cannot move — at a boundary, or blocked by a neighbour
// that could not move — stay where they are; the rest still move.
void moveTracksUpOrDown(Merge::MuxConfig &config, QList<Merge::Track *> tracks, bool up);

}
