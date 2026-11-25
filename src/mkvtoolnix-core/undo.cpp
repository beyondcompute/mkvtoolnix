#include "common/common_pch.h"

#include "common/qt.h"
#include "mkvtoolnix-core/global_props.h"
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
  for (auto const &attachment : file.m_attachedFiles)
    tracks << attachment.get();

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
      track->m_attachmentOutputName, track->m_smallCoverData,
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
    track.m_attachmentOutputName = was.attachmentOutputName;
    track.m_smallCoverData        = was.smallCoverData;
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
      && (attachmentOutputName == other.attachmentOutputName)
      && (smallCoverData == other.smallCoverData)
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
  layout.firstInputFileName = config.m_firstInputFileName;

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

    for (auto const &part : file->m_additionalParts)
      note(part);
  }

  return layout;
}

void
Layout::restore(Merge::MuxConfig &config)
  const {
  config.m_files = files;
  config.m_firstInputFileName = firstInputFileName;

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
      && (firstInputFileName == other.firstInputFileName)
      && (appended == other.appended)
      && (parts == other.parts)
      && (appendedTo == other.appendedTo)
      && (isAppended == other.isAppended);
}

Globals
Globals::of(Merge::MuxConfig const &config) {
  Globals globals;

  for (auto const &property : globalProperties())
    globals.values[property.key] = globalValue(config, property);

  globals.destinationAuto             = config.m_destinationAuto;
  globals.destinationUniquenessSuffix = config.m_destinationUniquenessSuffix;

  return globals;
}

void
Globals::restore(Merge::MuxConfig &config)
  const {
  for (auto it = values.begin(); it != values.end(); ++it) {
    // An initially unset chapter language serialises as "", which setGlobalProperty
    // rejects as an invalid BCP-47 tag; clear it directly so Undo restores unset state.
    if ((it.key() == Q("chapter-language")) && it.value().toString().isEmpty()) {
      config.m_chapterLanguage = {};
      continue;
    }

    // Through the same setter merge.set uses, so restoring a value goes through
    // whatever normalising storing it did -- a language is round-tripped, a
    // destination is cleaned up. A restore that wrote the members directly would
    // be a second way of storing a global, and the two would disagree the first
    // time one of them learned something.
    QString ignored;
    setGlobalProperty(config, it.key(), it.value(), ignored);
  }

  config.m_destinationAuto             = destinationAuto;
  config.m_destinationUniquenessSuffix = destinationUniquenessSuffix;
}

bool
Globals::operator==(Globals const &other)
  const {
  return (values == other.values)
      && (destinationAuto == other.destinationAuto)
      && (destinationUniquenessSuffix == other.destinationUniquenessSuffix);
}

Snapshot
Snapshot::of(Merge::MuxConfig const &config) {
  return Snapshot{Arrangement::of(config), Layout::of(config), Globals::of(config), config.m_attachments};
}

void
Snapshot::restore(Merge::MuxConfig &config)
  const {
  // The files first: the arrangement names tracks that belong to them, and a
  // list of tracks whose files are not there yet is a half-restored
  // configuration that something could read.
  layout.restore(config);
  arrangement.restore(config);
  globals.restore(config);
  config.m_attachments = attachments;
}

bool
Snapshot::operator==(Snapshot const &other)
  const {
  return (arrangement == other.arrangement) && (layout == other.layout) && (globals == other.globals)
      && (attachments == other.attachments);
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

QStringList
UndoStack::metadataPaths()
  const {
  QStringList paths;

  auto collectFileList = [&paths](QList<Merge::SourceFilePtr> const &list) {
    for (auto const &file : list)
      for (auto const &track : file->m_tracks)
        if (!track->m_tags.isEmpty())
          paths << track->m_tags;
  };

  auto collectSnapshot = [&paths, &collectFileList](Snapshot const &snapshot) {
    for (auto const &prop : snapshot.arrangement.properties)
      if (!prop.tags.isEmpty())
        paths << prop.tags;

    for (auto const &key : { Q("chapters"), Q("globalTags") }) {
      auto value = snapshot.globals.values.value(key).toString();
      if (!value.isEmpty())
        paths << value;
    }

    collectFileList(snapshot.layout.files);
    for (auto it = snapshot.layout.appended.begin(); it != snapshot.layout.appended.end(); ++it)
      collectFileList(it.value());
    for (auto it = snapshot.layout.parts.begin(); it != snapshot.layout.parts.end(); ++it)
      collectFileList(it.value());
  };

  for (auto const &steps : { &m_done, &m_undone })
    for (auto const &step : *steps) {
      collectSnapshot(step.before);
      collectSnapshot(step.after);
    }

  return paths;
}

bool
UndoStack::record(QString const &label,
                  Snapshot const &before,
                  Merge::MuxConfig const &config,
                  bool continues) {
  auto after = Snapshot::of(config);
  if (after == before)
    return false;

  ++m_revision;
  if (!continues)
    m_cancelledGestureLabel.reset();

  // Part of the gesture already recorded: keep where that gesture started and
  // move its end, so the whole drag is one step.
  //
  // The label of the *first* call wins, and the label is no longer part of the
  // condition. It was -- a continuation only folded into a step with the same
  // label -- and that quietly refused to fold the cases that need it most: a
  // gesture made of two different calls. Un-appending a file was a close and an
  // open and so cost two presses of `u`; replacing a file's chapters is a global
  // and a tick, and undoing half of it leaves both sets of chapters in the
  // output. Neither has one label to share.
  //
  // What the guard was protecting against was a front-end setting `continues` on
  // something unrelated. It never protected much: two edits of the same kind fold
  // whether or not they were one gesture, which is the same mistake. The flag is
  // the front-end's statement that this call continues the last one, and it is
  // the only thing that can know.
  if (continues && !m_cancelledGestureLabel && !m_done.isEmpty()) {
    m_done.back().after = after;

    // Back where it started. Dragging a track down and up again is not an edit,
    // and leaving the step would make undo a key that appears to do nothing.
    if (m_done.back().after == m_done.back().before) {
      m_cancelledGestureLabel = m_done.back().label;
      m_done.pop_back();
    }

    m_undone.clear();
    return true;
  }

  m_done.push_back(Step{m_cancelledGestureLabel.value_or(label), before, after});
  m_cancelledGestureLabel.reset();

  // A new edit ends the redo branch. Keeping it would let undo, edit, redo
  // reapply a change to a configuration it was never computed against.
  m_undone.clear();
  return true;
}

bool
UndoStack::undo(Merge::MuxConfig &config) {
  if (m_done.isEmpty())
    return false;

  ++m_revision;
  m_cancelledGestureLabel.reset();
  auto step = m_done.takeLast();
  step.before.restore(config);
  m_undone.push_back(step);

  return true;
}

bool
UndoStack::redo(Merge::MuxConfig &config) {
  if (m_undone.isEmpty())
    return false;

  ++m_revision;
  m_cancelledGestureLabel.reset();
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
  ++m_revision;
  m_cancelledGestureLabel.reset();
  m_done.clear();
  m_undone.clear();
}

}
