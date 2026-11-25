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

   Adding and removing files is in scope too, and the trick is the same one from
   the other end: a record *owns* what a removal took out (see Layout), so the
   object is closed rather than destroyed and its address -- therefore its id --
   survives. What no record can survive is a configuration replaced wholesale,
   merge.open and merge.new, where the objects really do go; those clear it.
*/

#pragma once

#include "common/common_pch.h"

#include <optional>
#include <QHash>
#include <QJsonValue>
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
    QString attachmentOutputName, smallCoverData;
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

/// Which files the configuration held, and which were appended to which.
///
/// Owning, deliberately: holding the shared pointers is what keeps a removed
/// file alive at the same address, which is what lets it come back as itself.
/// The tracks come with it -- a file owns them -- so `Arrangement` can go on
/// naming them by pointer across a removal.
struct Layout {
  QList<Merge::SourceFilePtr> files;
  QString firstInputFileName;
  QHash<Merge::SourceFile *, QList<Merge::SourceFilePtr>> appended;
  QHash<Merge::SourceFile *, QList<Merge::SourceFilePtr>> parts;

  /// Which file each one says it is appended to, which is not the same fact as
  /// the lists above: those are what a parent holds, these are what a child
  /// claims, and `merge.state` reports the claim.
  ///
  /// Recorded because a file can now be moved between levels rather than only
  /// removed. While removal was always the end of an object, restoring the lists
  /// was enough -- nothing was left over to disagree with them. It is not enough
  /// now: un-appending clears the claim, and an undo that put the file back in
  /// its parent's list without restoring it left a file that was appended to
  /// nothing.
  QHash<Merge::SourceFile *, Merge::SourceFile *> appendedTo;
  QHash<Merge::SourceFile *, bool> isAppended;

  static Layout of(Merge::MuxConfig const &config);
  void restore(Merge::MuxConfig &config) const;

  /// Whether this layout holds that file, at any level.
  bool holds(Merge::SourceFile const *file) const;

  /// Whether it holds the file that owns that track. A track is owned by its
  /// file, so it is alive exactly when the file is -- and it has to keep its id
  /// for the same reason the file does.
  bool holdsTrack(Merge::Track const *track) const;

  bool operator==(Layout const &other) const;
};

/// Everything `merge.set` can write, by key.
///
/// Built from `globalProperties()` rather than from a list here, which is what
/// keeps it from drifting: a key added to that table is snapshotted and restored
/// without anyone remembering to come here. The same argument as
/// `Arrangement::Properties`, one layer up.
///
/// These were outside undo entirely, and it showed the moment two calls had to
/// happen together. Editing a file's chapters sets the `chapters` global *and*
/// stops copying the chapters the source carries -- because mkvmerge would
/// otherwise put both sets in the output. Only the second was recorded, so undo
/// put the source's chapters back and left the chapter file in place: both sets,
/// which is the state the pair exists to prevent.
struct Globals {
  QHash<QString, QJsonValue> values;
  QString destinationAuto, destinationUniquenessSuffix;

  static Globals of(Merge::MuxConfig const &config);
  void restore(Merge::MuxConfig &config) const;

  bool operator==(Globals const &other) const;
};

/// Everything an edit can change, in one value.
///
/// The two halves are taken together and restored together, because they are one
/// question -- what did the configuration look like -- and a caller that captured
/// one and forgot the other would record a step that half works. That is a bug
/// nobody would see until an undo left a file in the list with no tracks in it.
struct Snapshot {
  Arrangement arrangement;
  Layout layout;
  Globals globals;
  QList<Merge::AttachmentPtr> attachments;

  static Snapshot of(Merge::MuxConfig const &config);
  void restore(Merge::MuxConfig &config) const;

  bool operator==(Snapshot const &other) const;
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
  // Returns whether this call changed the configuration, even when it
  // brought a continuing gesture back to its starting point.
  bool record(QString const &label, Snapshot const &before, Merge::MuxConfig const &config, bool continues = false);

  QString checkpoint() const { return QString::number(m_revision); }

  bool undo(Merge::MuxConfig &config);
  bool redo(Merge::MuxConfig &config);

  bool canUndo() const { return !m_done.isEmpty(); }
  bool canRedo() const { return !m_undone.isEmpty(); }

  /// What the next undo or redo would reverse, for a front-end to say so.
  QString undoLabel() const;
  QString redoLabel() const;

  /// Whether any record holds this file -- alive because the stack owns it,
  /// rather than because the configuration does. `Session::refreshIds` asks, so
  /// that a file waiting to be restored keeps the id it will come back with.
  bool holds(Merge::SourceFile const *file) const;
  bool holds(Merge::Track const *track) const;
  QStringList metadataPaths() const;

  /// What no record can survive. Nothing calls this for adding or removing files
  /// any more; `merge.open` and `merge.new` replace the configuration wholesale,
  /// which is a different thing -- the objects really do go.
  void clear();

private:
  struct Step {
    QString label;
    Snapshot before, after;
  };

  QList<Step> m_done, m_undone;
  quint64 m_revision{};
  // A gesture can return to its starting point and then continue. Its
  // original label survives even though it currently has no undo step.
  std::optional<QString> m_cancelledGestureLabel;
};

}
