#include "common/common_pch.h"

#include <limits>
#include <QJsonValue>
#include <QMap>
#include <QPair>

#include "common/bcp47.h"
#include "common/qt.h"
#include "common/strings/parsing.h"
#include "mkvtoolnix-core/track_props.h"
#include "mkvtoolnix-gui/merge/attachment.h"
#include "mkvtoolnix-gui/merge/source_file.h"

namespace mtx::gui::Core {

using TT = Merge::TrackType;

namespace {

QList<TT> const audioVideoSubs{TT::Audio, TT::Video, TT::Subtitles};
QList<TT> const namedTypes    {TT::Audio, TT::Video, TT::Subtitles, TT::Attachment};
QList<TT> const subsOnly      {TT::Subtitles};
QList<TT> const timingTypes   {TT::Audio, TT::Video, TT::Subtitles, TT::Chapters};
QList<TT> const subsChapters  {TT::Subtitles, TT::Chapters};
QList<TT> const videoOnly     {TT::Video};

// Stream and chapter applicability comes from Tab::setupControlLists()
// (merge/input.cpp:50-140). Attachment names are written independently. The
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
    { Q("name"),             Q("Name"),              PropKind::String,   namedTypes,     true,  {} },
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
      Q("whole milliseconds, may be negative (e.g. -200)") },
    { Q("stretchBy"),        Q("Stretch by"),        PropKind::String,   timingTypes,    false, {},
      Q("a factor or a ratio (e.g. 1.0303 or 25/24)") },
    { Q("defaultDuration"),  Q("Default duration"),  PropKind::String,   videoOnly,      true,  {},
      Q("a number with a unit: s, ms, us, ns, fps, p or i (e.g. 25p)") },
  };

  return s_properties;
}

// A flag the GUI stores as an unsigned tri-state but presents, and serialises,
// as yes/no. merge.state in rpc.cpp reports these as booleans; keep both directions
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

std::optional<ParsedDelay>
parseDelayValue(QString const &raw,
                QString &error,
                QString const &fieldName,
                QString const &stretchFieldName) {
  auto trimmed = raw.trimmed();
  if (trimmed.isEmpty())
    return ParsedDelay{true, false, 0};

  if (trimmed == Q("reset"))
    return ParsedDelay{false, true, 0};

  if (trimmed.contains(QLatin1Char{','})) {
    error = Q("%1 must be whole milliseconds (or \"reset\"), not a combined sync expression; put the stretch factor in %2")
              .arg(fieldName, stretchFieldName);
    return {};
  }

  int64_t ms = 0;
  if (!mtx::string::parse_number(to_utf8(trimmed), ms)) {
    error = Q("%1 must be whole milliseconds (e.g. -200) or \"reset\", got %2").arg(fieldName, raw);
    return {};
  }

  constexpr auto minMs = std::numeric_limits<int64_t>::min() / 1'000'000;
  constexpr auto maxMs = std::numeric_limits<int64_t>::max() / 1'000'000;
  if ((ms < minMs) || (ms > maxMs)) {
    error = Q("%1 is out of range: %2").arg(fieldName, raw);
    return {};
  }

  return ParsedDelay{false, false, ms};
}

std::optional<ParsedStretchBy>
parseStretchByValue(QString const &raw,
                    QString &error,
                    QString const &fieldName) {
  auto trimmed = raw.trimmed();
  if (trimmed.isEmpty())
    return ParsedStretchBy{true, {1, 1}};

  if (trimmed.contains(QLatin1Char{','}) || (trimmed.count(QLatin1Char{'/'}) > 1)) {
    error = Q("%1 must be a positive factor or ratio (e.g. 1.0303 or 25/24), got %2").arg(fieldName, raw);
    return {};
  }

  mtx_mp_rational_t factor{1, 1};
  auto utf8 = to_utf8(trimmed);
  auto slash = utf8.find('/');
  auto parsed = false;
  if (slash != std::string::npos) {
    mtx_mp_rational_t num, den;
    auto lhs = utf8.substr(0, slash);
    auto rhs = utf8.substr(slash + 1);
    if (!lhs.empty()
        && !rhs.empty()
        && mtx::string::parse_floating_point_number_as_rational(lhs, num)
        && mtx::string::parse_floating_point_number_as_rational(rhs, den)
        && (num > mtx_mp_rational_t{0, 1})
        && (den > mtx_mp_rational_t{0, 1})) {
      factor = num / den;
      parsed = factor > mtx_mp_rational_t{0, 1};
    }
  } else {
    parsed = mtx::string::parse_floating_point_number_as_rational(utf8, factor)
          && (factor > mtx_mp_rational_t{0, 1});
  }

  if (!parsed) {
    error = Q("%1 must be a positive factor or ratio (e.g. 1.0303 or 25/24), got %2").arg(fieldName, raw);
    return {};
  }

  return ParsedStretchBy{false, factor};
}

namespace {

// Returns the value actually stored, which is not always the value asked for --
// a language is normalised on the way in, so "ger" comes back as "de".
//
// A null track validates the value without writing it, so the whole batch can
// be checked before any edit is applied.
std::optional<QJsonValue>
applyOne(Merge::Track *track,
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

    if (track)
      track->m_language = parsed;

    return QJsonValue{Q(parsed.format())};
  }

  if (property.kind == PropKind::Enum) {
    auto choice = value.toString();

    if (!property.choices.contains(choice)) {
      error = Q("%1 must be one of %2").arg(key).arg(property.choices.join(Q(", ")));
      return {};
    }

    if (key == Q("compression")) {
      if (track)
        track->m_compression = choice == Q("none") ? Merge::TrackCompression::None
                            : choice == Q("zlib") ? Merge::TrackCompression::Zlib
                            :                       Merge::TrackCompression::Default;
      return QJsonValue{choice};
    }
  }

  if (property.kind == PropKind::Bool) {
    auto on = value.toBool();

    if      (key == Q("default"))          { if (track) track->m_defaultTrackFlag     = on; }
    else if (key == Q("hearingImpaired"))  { if (track) track->m_hearingImpairedFlag  = on; }
    else if (key == Q("visualImpaired"))   { if (track) track->m_visualImpairedFlag   = on; }
    else if (key == Q("textDescriptions")) { if (track) track->m_textDescriptionsFlag = on; }
    else if (key == Q("original"))         { if (track) track->m_originalFlag         = on; }
    else if (key == Q("commentary"))       { if (track) track->m_commentaryFlag       = on; }
    else if (key == Q("forced"))           { if (track) setUnsignedFlag(track->m_forcedTrackFlag,  on); }
    else if (key == Q("enabled"))          { if (track) setUnsignedFlag(track->m_trackEnabledFlag, on); }
    else {
      error = Q("no setter for %1").arg(key);
      return {};
    }

    return QJsonValue{on};
  }

  auto text = value.toString();

  if      (key == Q("name"))            { if (track) track->m_name            = text; }
  else if (key == Q("tags"))            { if (track) track->m_tags            = text; }
  else if (key == Q("characterSet"))    { if (track) track->m_characterSet    = text; }
  else if (key == Q("delay")) {
    if (!parseDelayValue(text, error))
      return {};
    text = text.trimmed();
    if (track)
      track->m_delay = text;
  } else if (key == Q("stretchBy")) {
    if (!parseStretchByValue(text, error))
      return {};
    text = text.trimmed();
    if (track)
      track->m_stretchBy = text;
  } else if (key == Q("defaultDuration")) { if (track) track->m_defaultDuration = text; }
  else {
    error = Q("no setter for %1").arg(key);
    return {};
  }

  return QJsonValue{text};
}

QString
clearStaleSmallCoverParent(QString const &outputName) {
  auto folded = outputName.toCaseFolded();
  if ((folded == Q("small_cover.jpg")) || (folded == Q("small_cover.png")))
    return Q("cover");
  if ((folded == Q("small_cover_land.jpg")) || (folded == Q("small_cover_land.png")))
    return Q("cover_land");
  return {};
}

void
clearStaleSmallCoverData(Merge::MuxConfig &config,
                         QString const &parentStem,
                         EditableRow const &renamedRow) {
  auto matchesParent = [&](QString const &name) {
    auto folded = name.toCaseFolded();
    return (folded == parentStem + Q(".jpg")) || (folded == parentStem + Q(".png"));
  };
  auto const *renamedTrack = std::get_if<Merge::Track *>(&renamedRow);
  auto const *renamedIndex = std::get_if<qsizetype>(&renamedRow);

  auto clearInFile = [&](Merge::SourceFile const &file) {
    for (auto const &track : file.m_attachedFiles) {
      if (renamedTrack && (track.get() == *renamedTrack))
        continue;
      if (!track->m_smallCoverData.isEmpty() && matchesParent(track->attachmentOutputName()))
        track->m_smallCoverData.clear();
    }
  };
  for (auto const &file : config.m_files) {
    clearInFile(*file);
    for (auto const &appended : file->m_appendedFiles)
      clearInFile(*appended);
  }

  for (qsizetype i = 0; i < config.m_attachments.size(); ++i) {
    if (renamedIndex && (i == *renamedIndex))
      continue;
    auto const &att = config.m_attachments.at(i);
    if (!att->m_smallCoverData.isEmpty() && matchesParent(att->outputName())) {
      auto copy = std::make_shared<Merge::Attachment>(*att);
      copy->m_smallCoverData.clear();
      config.m_attachments[i] = copy;
    }
  }
}

QString
setAttachmentName(Merge::MuxConfig &config,
                  EditableRow const &row,
                  QString const &name) {
  QString effectiveName;
  bool changed = false;
  if (auto track = std::get_if<Merge::Track *>(&row)) {
    auto outputName = name == (*track)->m_name ? QString{} : name;
    if ((*track)->m_attachmentOutputName != outputName) {
      (*track)->m_attachmentOutputName = outputName;
      (*track)->m_smallCoverData.clear();
      changed = true;
    }
    effectiveName = (*track)->attachmentOutputName();
  } else {
    auto index = std::get<qsizetype>(row);
    auto attachment = config.m_attachments.at(index);
    auto outputName = name == attachment->m_name ? QString{} : name;
    // Undo snapshots share the attachment pointer. Replace it only on change.
    if (attachment->m_outputName != outputName) {
      attachment = std::make_shared<Merge::Attachment>(*attachment);
      attachment->m_outputName = outputName;
      attachment->m_smallCoverData.clear();
      config.m_attachments[index] = attachment;
      changed = true;
    }
    effectiveName = attachment->outputName();
  }

  if (changed) {
    if (auto parentStem = clearStaleSmallCoverParent(effectiveName); !parentStem.isEmpty())
      clearStaleSmallCoverData(config, parentStem, row);
  }
  return effectiveName;
}

} // anonymous namespace

SetTracksResult
setTrackProperties(Merge::MuxConfig &config,
                   QList<TrackPropertyEdit> const &edits) {
  SetTracksResult result;

  auto const *delayProp   = findTrackProperty(Q("delay"));
  auto const *stretchProp = findTrackProperty(Q("stretchBy"));
  QMap<Merge::Track *, QPair<QString, QString>> effectiveTiming;

  for (auto const &edit : edits) {
    auto const &props = edit.props;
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
      if (!applyOne(nullptr, *property, it.value(), result.error))
        return result;
    }

    auto embedded = std::get_if<Merge::Track *>(&edit.row);
    if (embedded && *embedded) {
      auto *track = *embedded;
      if (!effectiveTiming.contains(track))
        effectiveTiming.insert(track, qMakePair(track->m_delay.trimmed(), track->m_stretchBy.trimmed()));
      auto &timing = effectiveTiming[track];
      if (delayProp->appliesToType(track->m_type) && props.contains(Q("delay")))
        timing.first = props.value(Q("delay")).toString().trimmed();
      if (stretchProp->appliesToType(track->m_type) && props.contains(Q("stretchBy")))
        timing.second = props.value(Q("stretchBy")).toString().trimmed();
    }
  }

  for (auto it = effectiveTiming.cbegin(); it != effectiveTiming.cend(); ++it) {
    if ((it.value().first == Q("reset")) && !it.value().second.isEmpty()) {
      result.error = Q("delay \"reset\" cannot be combined with stretchBy");
      return result;
    }
  }

  // Applicability decides where valid edits go. Validation above must visit
  // even skipped properties so a malformed value cannot partially commit a batch.
  for (auto const &[row, props] : edits) {
    auto embedded = std::get_if<Merge::Track *>(&row);
    auto track = embedded ? *embedded : nullptr;
    auto type  = track ? track->m_type : TT::Attachment;
    TrackOutcome outcome{row, {}, {}, {}};

    auto typeMismatched = false;
    auto wasAppended    = false;

    for (auto const &key : props.keys()) {
      auto property = findTrackProperty(key);

      if (!property->appliesToType(type)) {
        typeMismatched = true;
        outcome.skippedProperties << qMakePair(key, Q("type-mismatch"));
        continue;
      }

      if (property->skipWhenAppended && track && !track->isAttachment() && track->isAppended()) {
        wasAppended = true;
        outcome.skippedProperties << qMakePair(key, Q("appended"));
        continue;
      }

      if ((type == TT::Attachment) && (key == Q("name"))) {
        outcome.applied[key] = setAttachmentName(config, row, props[key].toString());
        continue;
      }

      QString error;
      auto applied = applyOne(track, *property, props[key], error);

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

    result.outcomes << outcome;
  }

  return result;
}

}
