#include "common/common_pch.h"

#include <QJsonValue>

#include "common/bcp47.h"
#include "common/qt.h"
#include "mkvtoolnix-core/track_props.h"

namespace mtx::gui::Core {

using TT = Merge::TrackType;

namespace {

// The four track types that carry editable properties. Attachments, tags and
// global tags have none: the GUI's control lists do not mention them, and its
// track tree offers only the copy checkbox for them.
QList<TT> const audioVideoSubs{TT::Audio, TT::Video, TT::Subtitles};
QList<TT> const subsOnly      {TT::Subtitles};
QList<TT> const timingTypes   {TT::Audio, TT::Video, TT::Subtitles, TT::Chapters};
QList<TT> const subsChapters  {TT::Subtitles, TT::Chapters};
QList<TT> const videoOnly     {TT::Video};

// Which types each property reaches, and whether an appended track inherits it,
// transcribed from Tab::setupControlLists() (merge/input.cpp:50-140). The
// audio/video/subtitle lists there decide the first column; membership of
// notIfAppendingControls decides the second.
//
// Note the asymmetry that is easy to get backwards: language, name, the flags,
// compression and tags are in notIfAppendingControls and so are skipped for
// appended tracks; delay, stretch and character set are NOT in that list and so
// do apply to them, because they are properties of a segment rather than of the
// identity a segment inherits.
std::vector<TrackProperty> const &properties() {
  static std::vector<TrackProperty> const s_properties{
    { Q("name"),             Q("Track name"),        PropKind::String,   audioVideoSubs, true,  {} },
    { Q("language"),         Q("Language"),          PropKind::Language, audioVideoSubs, true,  {} },
    { Q("default"),          Q("Default track"),     PropKind::Bool,     audioVideoSubs, true,  {} },
    { Q("forced"),           Q("Forced display"),    PropKind::Bool,     audioVideoSubs, true,  {} },
    { Q("enabled"),          Q("Track enabled"),     PropKind::Bool,     audioVideoSubs, true,  {} },
    { Q("hearingImpaired"),  Q("Hearing impaired"),  PropKind::Bool,     audioVideoSubs, true,  {} },
    { Q("visualImpaired"),   Q("Visual impaired"),   PropKind::Bool,     audioVideoSubs, true,  {} },
    { Q("textDescriptions"), Q("Text descriptions"), PropKind::Bool,     subsOnly,       true,  {} },
    { Q("original"),         Q("Original language"), PropKind::Bool,     audioVideoSubs, true,  {} },
    { Q("commentary"),       Q("Commentary"),        PropKind::Bool,     audioVideoSubs, true,  {} },
    { Q("compression"),      Q("Compression"),       PropKind::Enum,     audioVideoSubs, true,
      QStringList{ Q("default"), Q("none"), Q("zlib") } },
    { Q("tags"),             Q("Tags file"),         PropKind::Path,     audioVideoSubs, true,  {} },
    { Q("characterSet"),     Q("Character set"),     PropKind::String,   subsChapters,   false, {},
      Q("a character set name (e.g. UTF-8 or ISO-8859-15)") },
    { Q("delay"),            Q("Delay (ms)"),        PropKind::String,   timingTypes,    false, {},
      Q("milliseconds, may be negative or fractional (e.g. -200)") },
    { Q("stretchBy"),        Q("Stretch by"),        PropKind::String,   timingTypes,    false, {},
      Q("a factor or a ratio (e.g. 1.0303 or 25/24)") },
    { Q("defaultDuration"),  Q("Default duration"),  PropKind::String,   videoOnly,      true,  {},
      Q("a number with a unit: s, ms, us, ns, fps, p or i (e.g. 25p)") },
  };

  return s_properties;
}

// A flag the GUI stores as an unsigned tri-state but presents, and serialises,
// as yes/no. state.cpp already reports these as booleans; keep both directions
// agreeing.
void
setUnsignedFlag(unsigned int &flag,
                bool value) {
  flag = value ? 1 : 0;
}

} // anonymous namespace

std::vector<TrackProperty> const &
trackProperties() {
  return properties();
}

TrackProperty const *
findTrackProperty(QString const &key) {
  for (auto const &property : properties())
    if (property.key == key)
      return &property;

  return nullptr;
}

namespace {

// Returns the value actually stored, which is not always the value asked for --
// a language is normalised on the way in, so "ger" comes back as "de".
//
// `write` is what makes a bad value cost nothing. Every branch validates before
// it assigns, so the same call answers "would this work" and "do it" -- which is
// what lets setTrackProperties check the whole request against every track
// before touching any of them. Two functions, one checking and one writing,
// would be two lists of setters to keep in step.
std::optional<QJsonValue>
applyOne(Merge::Track &track,
         TrackProperty const &property,
         QJsonValue const &value,
         QString &error,
         bool write) {
  auto const key = property.key;

  if (property.kind == PropKind::Language) {
    auto parsed = mtx::bcp47::language_c::parse(to_utf8(value.toString()));

    if (!parsed.is_valid()) {
      error = Q("not a valid language tag: %1").arg(value.toString());
      return {};
    }

    if (write)
      track.m_language = parsed;

    return QJsonValue{Q(parsed.format())};
  }

  if (property.kind == PropKind::Enum) {
    auto choice = value.toString();

    if (!property.choices.contains(choice)) {
      error = Q("%1 must be one of %2").arg(key).arg(property.choices.join(Q(", ")));
      return {};
    }

    if (key == Q("compression")) {
      if (write)
        track.m_compression = choice == Q("none") ? Merge::TrackCompression::None
                            : choice == Q("zlib") ? Merge::TrackCompression::Zlib
                            :                       Merge::TrackCompression::Default;
      return QJsonValue{choice};
    }
  }

  if (property.kind == PropKind::Bool) {
    auto on = value.toBool();

    if      (key == Q("default"))          { if (write) track.m_defaultTrackFlag     = on; }
    else if (key == Q("hearingImpaired"))  { if (write) track.m_hearingImpairedFlag  = on; }
    else if (key == Q("visualImpaired"))   { if (write) track.m_visualImpairedFlag   = on; }
    else if (key == Q("textDescriptions")) { if (write) track.m_textDescriptionsFlag = on; }
    else if (key == Q("original"))         { if (write) track.m_originalFlag         = on; }
    else if (key == Q("commentary"))       { if (write) track.m_commentaryFlag       = on; }
    else if (key == Q("forced"))           { if (write) setUnsignedFlag(track.m_forcedTrackFlag,  on); }
    else if (key == Q("enabled"))          { if (write) setUnsignedFlag(track.m_trackEnabledFlag, on); }
    else {
      error = Q("no setter for %1").arg(key);
      return {};
    }

    return QJsonValue{on};
  }

  auto text = value.toString();

  if      (key == Q("name"))            { if (write) track.m_name            = text; }
  else if (key == Q("tags"))            { if (write) track.m_tags            = text; }
  else if (key == Q("characterSet"))    { if (write) track.m_characterSet    = text; }
  else if (key == Q("delay"))           { if (write) track.m_delay           = text; }
  else if (key == Q("stretchBy"))       { if (write) track.m_stretchBy       = text; }
  else if (key == Q("defaultDuration")) { if (write) track.m_defaultDuration = text; }
  else {
    error = Q("no setter for %1").arg(key);
    return {};
  }

  return QJsonValue{text};
}

} // anonymous namespace

SetTracksResult
setTrackProperties(QList<TrackPropertyEdit> const &edits) {
  SetTracksResult result;

  for (auto const &[track, props] : edits) {
    if (props.isEmpty()) {
      result.error = Q("no properties given");
      return result;
    }

    for (auto it = props.begin(); it != props.end(); ++it) {
      auto property = findTrackProperty(it.key());
      if (!property) {
        result.error = Q("unknown property: %1").arg(it.key());
        return result;
      }
      auto isBool = property->kind == PropKind::Bool;
      if (isBool ? !it.value().isBool() : !it.value().isString()) {
        result.error = Q("%1 must be %2").arg(it.key(), isBool ? Q("a boolean") : Q("a string"));
        return result;
      }
    }
  }

  // Twice over the same pairs: once asking, once doing. A value that cannot be
  // stored -- a language tag that does not parse -- must cost nothing, and
  // failing partway through the second loop would leave the earlier keys, and
  // the earlier tracks, already written.
  //
  // The check that used to be here was the *key* check above, which is not the
  // same thing: an unknown key was rejected outright while a known key with an
  // unusable value was not. QJsonObject::keys() is sorted, so whether that
  // showed depended on the alphabet.
  for (auto write : { false, true })
  for (auto const &[track, props] : edits) {
    TrackOutcome outcome;
    outcome.track = track;

    auto typeMismatched = false;
    auto wasAppended    = false;

    for (auto const &key : props.keys()) {
      auto property = findTrackProperty(key);

      if (!property->appliesToType(track->m_type)) {
        typeMismatched = true;
        continue;
      }

      if (property->skipWhenAppended && track->isAppended()) {
        wasAppended = true;
        continue;
      }

      QString error;
      auto applied = applyOne(*track, *property, props[key], error, write);

      if (!applied) {
        result.error = error;
        result.outcomes.clear();
        return result;
      }

      outcome.applied[key] = *applied;
    }

    if (outcome.applied.isEmpty())
      // "appended" first: when both are true it is the more specific reason,
      // since the property does exist for this track type.
      outcome.skippedReason = wasAppended    ? Q("appended")
                            : typeMismatched ? Q("type-mismatch")
                            :                  Q("nothing-applicable");

    if (write)
      result.outcomes << outcome;
  }

  return result;
}

}
