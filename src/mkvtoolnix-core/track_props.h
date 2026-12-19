/*
   mkvtoolnix-core — editing track properties, and the rules about which apply

   Two things live here, deliberately together.

   The **schema**: which properties exist, what kind of value each takes, which
   track types each applies to, and whether it is skipped for appended tracks.
   That is domain knowledge — the GUI keeps the same information spread across
   five widget lists in Tab::setupControlLists() (merge/input.cpp:50-140) — and
   a front-end must not have its own copy. It is served over RPC as
   merge.trackSchema so a front-end can render an editor generically and get
   the applicability rules right without knowing any of them.

   The **setter**, mirroring Tab::withSelectedTracks() (merge/input.cpp:927-962),
   including the two behaviours that are easy to miss:

     - a property only reaches tracks whose type supports it, so setting
       cropping across a mixed selection touches only the video tracks;

     - "identity" properties (name, language, the flags, compression, tags)
       skip appended tracks, which inherit them from their parent, while timing
       properties (delay, stretch, character set) do apply per appended segment.
       The GUI's notIfAppendingControls list is the authority for which is which.

   It reports what it actually applied rather than echoing the request, the same
   discipline Core::setMuxThis() already follows: asking is not the same as
   getting, and a front-end that assumes otherwise displays a configuration that
   does not exist.
*/

#pragma once

#include "common/common_pch.h"

#include <optional>
#include <variant>

#include <QJsonObject>
#include <QString>

#include "common/math_fwd.h"
#include "mkvtoolnix-gui/merge/track.h"

namespace mtx::gui::Core {

enum class PropKind {
  Bool,
  String,
  Language,
  Enum,
  /// A path to a file that must already exist.
  ///
  /// Its own kind rather than a string, because what a front-end can safely offer
  /// depends on it: a value can be typed into a cell or a text document, and a path
  /// wants a chooser -- there is nothing to complete against in a text buffer, and a
  /// path that does not exist is not refused until mux time.
  ///
  /// The core owns the distinction because the core owns the property table. A
  /// front-end deciding for itself which keys are paths would be a second copy of
  /// this list, wrong the first time one is added.
  Path,
};

struct TrackProperty {
  QString    key;
  QString    label;
  PropKind   kind;
  QList<Merge::TrackType> appliesTo;
  bool       skipWhenAppended; // Attachment names are independent of appending.
  QStringList choices;      // Enum only

  /// What a valid value looks like, for a person typing one.
  ///
  /// Empty where the kind says it all -- a bool is yes or no, an enum publishes its
  /// choices. Filled where `string` is the kind and the kind is therefore useless:
  /// a delay, a stretch factor and a default duration each have a syntax mkvmerge
  /// defines and nothing else does, and "text" is not a description of any of them.
  ///
  /// Here rather than in a front-end because the syntax is mkvmerge's. Taken from
  /// doc/man/mkvmerge.xml so the guidance cannot drift from what the option accepts
  /// -- but in the reader's words, not the option's. `--sync` calls the stretch
  /// `o/p`, and the first version of these hints said so: two letters that mean
  /// nothing to anyone who has not read the man page, in the one place meant to save
  /// them reading it.
  QString    hint;

  bool appliesToType(Merge::TrackType type) const { return appliesTo.contains(type); }
};

// The whole editable surface, in the order a front-end should present it.
std::vector<TrackProperty> const &trackProperties();

TrackProperty const *findTrackProperty(QString const &key);

// Embedded rows are tracks. A separately added attachment is addressed by its
// config index so multiple edits can replace its shared pointer in one batch.
using EditableRow = std::variant<Merge::Track *, qsizetype>;

enum class SkipReason {
  Appended,
  TypeMismatch,
  NothingApplicable,
};

QString skipReasonName(SkipReason reason);

struct TrackOutcome {
  EditableRow                       row;
  QJsonObject                       applied;           // key -> the value actually set
  std::optional<SkipReason>         skippedReason;     // set only when nothing was applied
  QList<QPair<QString, SkipReason>> skippedProperties; // {key, reason} skipped on this row
};

struct SetTracksResult {
  QList<TrackOutcome> outcomes;
  QString             error;    // set when the request itself was malformed
};

struct TrackPropertyEdit {
  EditableRow row;
  QJsonObject props;
};

struct ParsedDelay {
  bool    empty{};
  bool    reset{};
  int64_t ms{};
};

struct ParsedStretchBy {
  bool              empty{};
  mtx_mp_rational_t factor{1, 1};
};

// Shared syntax for `--sync` / `--chapter-sync` timing fields.
std::optional<ParsedDelay> parseDelayValue(QString const &raw, QString &error,
                                           QString const &fieldName = Q("delay"),
                                           QString const &stretchFieldName = Q("stretchBy"));
std::optional<ParsedStretchBy> parseStretchByValue(QString const &raw, QString &error,
                                                   QString const &fieldName = Q("stretchBy"));

// Validates all edits before writing any. Each result reports what reached
// the track or why the property did not apply.
SetTracksResult setTrackProperties(Merge::MuxConfig &config,
                                   QList<TrackPropertyEdit> const &edits,
                                   bool clearCoverCollisions = true);

}
