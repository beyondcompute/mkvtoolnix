#include "common/common_pch.h"

#include "common/qt.h"
#include "mkvtoolnix-core/undo.h"
#include "mkvtoolnix-gui/merge/source_file.h"

namespace mtx::gui::Core {

namespace {

// Every track in the configuration, appended ones included. MuxConfig::m_tracks
// holds only the top-level ones -- an appended track lives in its parent's
// m_appendedTracks -- so walking the files is the only way to see all of them.
// The same walk refreshIds() does, for the same reason.
void
collect(Merge::SourceFile const &file,
        QList<Merge::Track *> &tracks) {
  for (auto const &track : file.m_tracks)
    tracks << track.get();

  for (auto const &appended : file.m_appendedFiles)
    collect(*appended, tracks);
  for (auto const &part : file.m_additionalParts)
    collect(*part, tracks);
}

QList<Merge::Track *>
allTracks(Merge::MuxConfig const &config) {
  QList<Merge::Track *> tracks;

  for (auto const &file : config.m_files)
    collect(*file, tracks);

  return tracks;
}

}

Arrangement
Arrangement::of(Merge::MuxConfig const &config) {
  Arrangement arrangement;

  arrangement.order = config.m_tracks;

  for (auto const &track : allTracks(config)) {
    arrangement.appendedTo[track]     = track->m_appendedTo;
    arrangement.appendedTracks[track] = track->m_appendedTracks;
    arrangement.muxThis[track]        = track->m_muxThis;
    arrangement.properties[track]     = Properties{
      track->m_name, track->m_tags, track->m_delay, track->m_stretchBy, track->m_defaultDuration, track->m_characterSet,
      track->m_language, track->m_compression,
      track->m_defaultTrackFlag, track->m_hearingImpairedFlag, track->m_visualImpairedFlag,
      track->m_textDescriptionsFlag, track->m_originalFlag, track->m_commentaryFlag,
      track->m_forcedTrackFlag, track->m_trackEnabledFlag,
    };
  }

  return arrangement;
}

void
Arrangement::restore(Merge::MuxConfig &config)
  const {
  config.m_tracks = order;

  for (auto it = appendedTo.begin(); it != appendedTo.end(); ++it)
    it.key()->m_appendedTo = it.value();

  for (auto it = appendedTracks.begin(); it != appendedTracks.end(); ++it)
    it.key()->m_appendedTracks = it.value();

  for (auto it = muxThis.begin(); it != muxThis.end(); ++it)
    it.key()->m_muxThis = it.value();

  for (auto it = properties.begin(); it != properties.end(); ++it) {
    auto &track = *it.key();
    auto const &was = it.value();

    track.m_name                 = was.name;
    track.m_tags                 = was.tags;
    track.m_delay                = was.delay;
    track.m_stretchBy            = was.stretchBy;
    track.m_defaultDuration      = was.defaultDuration;
    track.m_characterSet         = was.characterSet;
    track.m_language             = was.language;
    track.m_compression          = was.compression;
    track.m_defaultTrackFlag     = was.defaultTrack;
    track.m_hearingImpairedFlag  = was.hearingImpaired;
    track.m_visualImpairedFlag   = was.visualImpaired;
    track.m_textDescriptionsFlag = was.textDescriptions;
    track.m_originalFlag         = was.original;
    track.m_commentaryFlag       = was.commentary;
    track.m_forcedTrackFlag      = was.forced;
    track.m_trackEnabledFlag     = was.enabled;
  }
}

bool
Arrangement::operator==(Arrangement const &other)
  const {
  return (order == other.order)
      && (appendedTo == other.appendedTo)
      && (appendedTracks == other.appendedTracks)
      && (muxThis == other.muxThis)
      && (properties == other.properties);
}

bool
Arrangement::Properties::operator==(Properties const &other)
  const {
  return (name == other.name)
      && (tags == other.tags)
      && (delay == other.delay)
      && (stretchBy == other.stretchBy)
      && (defaultDuration == other.defaultDuration)
      && (characterSet == other.characterSet)
      && (language == other.language)
      && (compression == other.compression)
      && (defaultTrack == other.defaultTrack)
      && (hearingImpaired == other.hearingImpaired)
      && (visualImpaired == other.visualImpaired)
      && (textDescriptions == other.textDescriptions)
      && (original == other.original)
      && (commentary == other.commentary)
      && (forced == other.forced)
      && (enabled == other.enabled);
}

Layout
Layout::of(Merge::MuxConfig const &config) {
  Layout layout;
  layout.files = config.m_files;

  auto note = [&layout](Merge::SourceFilePtr const &file) {
    layout.appended[file.get()]   = file->m_appendedFiles;
    layout.parts[file.get()]      = file->m_additionalParts;
    layout.appendedTo[file.get()] = file->m_appendedTo;
    layout.isAppended[file.get()] = file->m_appended;
  };

  // Every level, because a removal can take a file out of any of them: closing
  // an appended file leaves its parent in place, and closing the parent takes
  // the appended one with it.
  for (auto const &file : config.m_files) {
    note(file);

    for (auto const &child : file->m_appendedFiles)
      note(child);
  }

  return layout;
}

void
Layout::restore(Merge::MuxConfig &config)
  const {
  config.m_files = files;

  for (auto it = appended.begin(); it != appended.end(); ++it)
    it.key()->m_appendedFiles = it.value();

  for (auto it = parts.begin(); it != parts.end(); ++it)
    it.key()->m_additionalParts = it.value();

  for (auto it = appendedTo.begin(); it != appendedTo.end(); ++it)
    it.key()->m_appendedTo = it.value();

  for (auto it = isAppended.begin(); it != isAppended.end(); ++it)
    it.key()->m_appended = it.value();
}

bool
Layout::holds(Merge::SourceFile const *file)
  const {
  auto listed = [file](QList<Merge::SourceFilePtr> const &list) {
    return std::any_of(list.begin(), list.end(), [file](auto const &held) { return held.get() == file; });
  };

  if (listed(files))
    return true;

  for (auto it = appended.begin(); it != appended.end(); ++it)
    if (listed(it.value()))
      return true;

  for (auto it = parts.begin(); it != parts.end(); ++it)
    if (listed(it.value()))
      return true;

  return false;
}

bool
Layout::holdsTrack(Merge::Track const *track)
  const {
  auto owns = [track](Merge::SourceFilePtr const &file) {
    auto listed = [track](QList<Merge::TrackPtr> const &list) {
      return std::any_of(list.begin(), list.end(), [track](auto const &held) { return held.get() == track; });
    };

    return listed(file->m_tracks) || listed(file->m_attachedFiles);
  };

  auto in = [&owns](QList<Merge::SourceFilePtr> const &list) {
    return std::any_of(list.begin(), list.end(), owns);
  };

  if (in(files))
    return true;

  for (auto it = appended.begin(); it != appended.end(); ++it)
    if (in(it.value()))
      return true;

  for (auto it = parts.begin(); it != parts.end(); ++it)
    if (in(it.value()))
      return true;

  return false;
}

bool
Layout::operator==(Layout const &other)
  const {
  return (files == other.files)
      && (appended == other.appended)
      && (parts == other.parts)
      && (appendedTo == other.appendedTo)
      && (isAppended == other.isAppended);
}

Snapshot
Snapshot::of(Merge::MuxConfig const &config) {
  return Snapshot{Arrangement::of(config), Layout::of(config)};
}

void
Snapshot::restore(Merge::MuxConfig &config)
  const {
  // The files first: the arrangement names tracks that belong to them, and a
  // list of tracks whose files are not there yet is a half-restored
  // configuration that something could read.
  layout.restore(config);
  arrangement.restore(config);
}

bool
Snapshot::operator==(Snapshot const &other)
  const {
  return (arrangement == other.arrangement) && (layout == other.layout);
}

bool
UndoStack::holds(Merge::SourceFile const *file)
  const {
  auto in = [file](QList<Step> const &steps) {
    return std::any_of(steps.begin(), steps.end(), [file](auto const &step) {
      return step.before.layout.holds(file) || step.after.layout.holds(file);
    });
  };

  return in(m_done) || in(m_undone);
}

bool
UndoStack::holds(Merge::Track const *track)
  const {
  auto in = [track](QList<Step> const &steps) {
    return std::any_of(steps.begin(), steps.end(), [track](auto const &step) {
      return step.before.layout.holdsTrack(track) || step.after.layout.holdsTrack(track);
    });
  };

  return in(m_done) || in(m_undone);
}

void
UndoStack::record(QString const &label,
                  Snapshot const &before,
                  Merge::MuxConfig const &config,
                  bool continues) {
  auto after = Snapshot::of(config);

  // Part of the gesture already recorded: keep where that gesture started and
  // move its end, so the whole drag is one step. Guarded by the label as well,
  // so a continuation cannot fold itself into an unrelated edit.
  if (continues && !m_done.isEmpty() && (m_done.back().label == label)) {
    m_done.back().after = after;

    // Back where it started. Dragging a track down and up again is not an edit,
    // and leaving the step would make undo a key that appears to do nothing.
    if (m_done.back().after == m_done.back().before)
      m_done.pop_back();

    m_undone.clear();
    return;
  }

  // An edit that changed nothing is not an edit. Space on a track that is
  // already excluded, or up on the topmost track, should not cost an undo --
  // and a stack full of steps that undo to the same place reads as a key that
  // does nothing.
  if (after == before)
    return;

  m_done.push_back(Step{label, before, after});

  // A new edit ends the redo branch. Keeping it would let undo, edit, redo
  // reapply a change to a configuration it was never computed against.
  m_undone.clear();
}

bool
UndoStack::undo(Merge::MuxConfig &config) {
  if (m_done.isEmpty())
    return false;

  auto step = m_done.takeLast();
  step.before.restore(config);
  m_undone.push_back(step);

  return true;
}

bool
UndoStack::redo(Merge::MuxConfig &config) {
  if (m_undone.isEmpty())
    return false;

  auto step = m_undone.takeLast();
  step.after.restore(config);
  m_done.push_back(step);

  return true;
}

QString
UndoStack::undoLabel()
  const {
  return m_done.isEmpty() ? QString{} : m_done.back().label;
}

QString
UndoStack::redoLabel()
  const {
  return m_undone.isEmpty() ? QString{} : m_undone.back().label;
}

void
UndoStack::clear() {
  m_done.clear();
  m_undone.clear();
}

}
