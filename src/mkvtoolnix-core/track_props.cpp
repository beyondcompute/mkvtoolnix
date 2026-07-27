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
    { Q("tags"),             Q("Tags file"),         PropKind::String,   audioVideoSubs, true,  {} },
    { Q("characterSet"),     Q("Character set"),     PropKind::String,   subsChapters,   false, {} },
    { Q("delay"),            Q("Delay"),             PropKind::String,   timingTypes,    false, {} },
    { Q("stretchBy"),        Q("Stretch by"),        PropKind::String,   timingTypes,    false, {} },
    { Q("defaultDuration"),  Q("Default duration"),  PropKind::String,   videoOnly,      true,  {} },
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
std::optional<QJsonValue>
applyOne(Merge::Track &track,
         TrackProperty const &property,
         QJsonValue const &value,
         QString &error) {
  auto const key = property.key;

  if (property.kind == PropKind::Language) {
    auto parsed = mtx::bcp47::language_c::parse(to_utf8(value.toString()));

    if (!parsed.is_valid()) {
      error = Q("not a valid language tag: %1").arg(value.toString());
      return {};
    }

    track.m_language = parsed;
    return QJsonValue{Q(track.m_language.format())};
  }

  if (property.kind == PropKind::Enum) {
    auto choice = value.toString();

    if (!property.choices.contains(choice)) {
      error = Q("%1 must be one of %2").arg(key).arg(property.choices.join(Q(", ")));
      return {};
    }

    if (key == Q("compression")) {
      track.m_compression = choice == Q("none") ? Merge::TrackCompression::None
                          : choice == Q("zlib") ? Merge::TrackCompression::Zlib
                          :                       Merge::TrackCompression::Default;
      return QJsonValue{choice};
    }
  }

  if (property.kind == PropKind::Bool) {
    auto on = value.toBool();

    if      (key == Q("default"))          track.m_defaultTrackFlag     = on;
    else if (key == Q("hearingImpaired"))  track.m_hearingImpairedFlag  = on;
    else if (key == Q("visualImpaired"))   track.m_visualImpairedFlag   = on;
    else if (key == Q("textDescriptions")) track.m_textDescriptionsFlag = on;
    else if (key == Q("original"))         track.m_originalFlag         = on;
    else if (key == Q("commentary"))       track.m_commentaryFlag       = on;
    else if (key == Q("forced"))           setUnsignedFlag(track.m_forcedTrackFlag,  on);
    else if (key == Q("enabled"))          setUnsignedFlag(track.m_trackEnabledFlag, on);
    else {
      error = Q("no setter for %1").arg(key);
      return {};
    }

    return QJsonValue{on};
  }

  auto text = value.toString();

  if      (key == Q("name"))            track.m_name            = text;
  else if (key == Q("tags"))            track.m_tags            = text;
  else if (key == Q("characterSet"))    track.m_characterSet    = text;
  else if (key == Q("delay"))           track.m_delay           = text;
  else if (key == Q("stretchBy"))       track.m_stretchBy       = text;
  else if (key == Q("defaultDuration")) track.m_defaultDuration = text;
  else {
    error = Q("no setter for %1").arg(key);
    return {};
  }

  return QJsonValue{text};
}

} // anonymous namespace

SetTracksResult
setTrackProperties(QList<Merge::Track *> const &tracks,
                   QJsonObject const &props) {
  SetTracksResult result;

  if (props.isEmpty()) {
    result.error = Q("no properties given");
    return result;
  }

  // Reject the whole request on an unknown key rather than silently applying
  // the rest: a front-end with a typo should hear about it, not half-succeed.
  for (auto const &key : props.keys())
    if (!findTrackProperty(key)) {
      result.error = Q("unknown property: %1").arg(key);
      return result;
    }

  for (auto track : tracks) {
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
      auto applied = applyOne(*track, *property, props[key], error);

      if (!applied) {
        result.error = error;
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

    result.outcomes << outcome;
  }

  return result;
}

}
