/*
   mkvtoolnix-core — headless front-end support

   Whether a set of tracks may be dropped onto a target.

   Mirrors TrackModel::canDropMimeData() together with
   TrackModel::updateSelectionStatus(), which computes the facts it decides on.
   In the GUI this is reached through drag and drop, but the rules themselves
   are not about dragging: they are the legality constraints on the track tree.
   A front-end with no drag and drop still needs them, to refuse an illegal
   rearrangement or to grey the option out before offering it.

   Exposed as a query returning a reason rather than a bare bool, so a
   front-end can say why something is not allowed.

   See doc/frontend-decoupling/README.md finding 6.
*/

#pragma once

#include "common/common_pch.h"

#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/track.h"

namespace mtx::gui::Core {

struct DropVerdict {
  enum class Reason {
    Allowed,
    NothingSelected,
    NonRegularSelected,          // chapters, tags and attachments do not reorder
    MixedAppendedAndTopLevel,
    AppendedToDifferentParents,
    AppendedOfDifferentTypes,
    TargetIsAppended,            // no dropping inside an appended track
    TypeMismatch,                // appended tracks only onto the same kind
    AppendedNeedsATarget,        // ... and never onto the root
    TopLevelNeedsTheRoot,        // top-level tracks only onto the root
  };

  Reason reason{Reason::Allowed};

  bool allowed() const { return Reason::Allowed == reason; }

  // Prose, for showing a user.
  QString describe() const;

  // A stable slug, for a front-end that wants to branch on the reason or
  // translate it itself. Kept separate from describe() so the wording can be
  // improved without breaking anything that reads it.
  QString slug() const;
};

// target == nullptr means the root, i.e. "make these top-level".
DropVerdict canDropTracks(QList<Merge::Track *> const &selected, Merge::Track *target);

}
