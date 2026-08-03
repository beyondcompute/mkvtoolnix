/*
   mkvtoolnix-core — undoing an edit without rebuilding the configuration

   The obvious design is to serialise MuxConfig before every edit and load it
   back to undo. It works, and it is wrong: it undoes by rebuilding the world,
   and rebuilding destroys identity. Session's ids are keyed by object address
   (session.h), so every id would change and a front-end's cursor, its selection
   and any measurement in flight would all be pointing at nothing.

   So this records the fields the edits actually write, and restores them. Every
   object stays where it is; only its state moves.

   What the edits write, exhaustively:

     * the order of MuxConfig::m_tracks, and of each track's m_appendedTracks
     * m_appendedTo, when a track migrates from one parent to another
       (track_mover.cpp:125-138)
     * m_muxThis, which cascades to appended tracks (tab_policy.cpp:229)
     * every property merge.setTrack can set (track_props.cpp:35-53)

   The last is recorded whole rather than property by property. Sixteen fields
   are cheap to copy and the alternative is a list that has to be extended in
   step with the schema -- and would be, silently and wrongly, the first time
   someone added a property and did not think about undo.

   Anything that adds or removes objects is out of scope and clears the stack.
   An undo record holds raw pointers; a record naming an object that has been
   destroyed is the one way this becomes unsafe, so it is not allowed to exist.
*/

#pragma once

#include "common/common_pch.h"

#include <QHash>
#include <QList>
#include <QString>

#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/track.h"

namespace mtx::gui::Core {

/// The mutable state an edit can touch, for every track in the configuration.
struct Arrangement {
  QList<Merge::Track *> order;
  QHash<Merge::Track *, Merge::Track *> appendedTo;
  QHash<Merge::Track *, QList<Merge::Track *>> appendedTracks;
  QHash<Merge::Track *, bool> muxThis;

  /// Everything merge.setTrack writes, per track, in one lump.
  struct Properties {
    QString name, tags, delay, stretchBy, defaultDuration, characterSet;
    mtx::bcp47::language_c language;
    Merge::TrackCompression compression{};
    bool defaultTrack{}, hearingImpaired{}, visualImpaired{}, textDescriptions{}, original{}, commentary{};
    unsigned int forced{}, enabled{};

    bool operator==(Properties const &other) const;
  };

  QHash<Merge::Track *, Properties> properties;

  static Arrangement of(Merge::MuxConfig const &config);
  void restore(Merge::MuxConfig &config) const;

  bool operator==(Arrangement const &other) const;
};

class UndoStack {
public:
  /// Records an edit, given what the configuration looked like before it.
  ///
  /// Takes the "before" and reads the "after" itself, so a caller cannot record
  /// a step whose halves came from different moments. An edit that changed
  /// nothing is not recorded: pressing space on a track already excluded should
  /// not cost an undo.
  ///
  /// `continues` folds the edit into the one before it instead of pushing a new
  /// step: a drag that carries a track past three rows is three calls and one
  /// gesture, and undo should take back the gesture. Only the front-end knows
  /// where a gesture ends -- the core sees three identical calls -- so it says
  /// so, and this decides what that means. Folding two steps can leave a step
  /// that changes nothing, which is dropped: dragging a track down and back up
  /// again is not an edit.
  void record(QString const &label, Arrangement const &before, Merge::MuxConfig const &config, bool continues = false);

  bool undo(Merge::MuxConfig &config);
  bool redo(Merge::MuxConfig &config);

  bool canUndo() const { return !m_done.isEmpty(); }
  bool canRedo() const { return !m_undone.isEmpty(); }

  /// What the next undo or redo would reverse, for a front-end to say so.
  QString undoLabel() const;
  QString redoLabel() const;

  /// Anything that adds or removes objects. The stack cannot survive it: its
  /// records name objects by pointer.
  void clear();

private:
  struct Step {
    QString label;
    Arrangement before, after;
  };

  QList<Step> m_done, m_undone;
};

}
