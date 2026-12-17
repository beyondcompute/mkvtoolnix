#include "common/common_pch.h"

#include <limits>
#include <QJsonValue>

#include "common/bcp47.h"
#include "common/qt.h"
#include "mkvtoolnix-core/global_props.h"
#include "mkvtoolnix-core/track_props.h"
#include "mkvtoolnix-gui/merge/mux_output.h"

namespace mtx::gui::Core {

using MC = Merge::MuxConfig;

namespace {

// Value order matters: these are serialised as integers, so the position in the
// list *is* the stored value. Taken from MuxConfig::SplitMode and
// MuxConfig::ChapterGenerationMode (merge/mux_config.h:53-68).
QStringList const splitModes{
  Q("none"), Q("size"), Q("duration"), Q("timestamps"),
  Q("parts"), Q("parts-frames"), Q("frames"), Q("chapters"),
};

QStringList const chapterGenerationModes{ Q("none"), Q("when-appending"), Q("intervals") };

std::vector<GlobalProperty> const &properties() {
  static std::vector<GlobalProperty> const s_properties{
    { Q("destination"),           Q("Destination file"),      Q("general"),   GlobalKind::String,   {} },
    { Q("title"),                 Q("Title"),                 Q("general"),   GlobalKind::String,   {} },
    { Q("globalTags"),            Q("Global tags"),           Q("general"),   GlobalKind::Path,     {} },
    { Q("segmentInfo"),           Q("Segment info"),          Q("general"),   GlobalKind::String,   {} },

    { Q("split-mode"),            Q("Split mode"),            Q("splitting"), GlobalKind::Enum,     splitModes },
    { Q("split-options"),         Q("Split options"),         Q("splitting"), GlobalKind::String,   {} },
    { Q("split-max-files"),       Q("Maximum files"),         Q("splitting"), GlobalKind::Unsigned, {} },
    { Q("link-files"),            Q("Link files"),            Q("splitting"), GlobalKind::Bool,     {} },

    { Q("webm"),                  Q("WebM mode"),             Q("misc"),      GlobalKind::Bool,     {} },
    { Q("stop-after-video-ends"), Q("Stop after video ends"), Q("misc"),      GlobalKind::Bool,     {} },
    { Q("additional-options"),    Q("Additional options"),    Q("misc"),      GlobalKind::String,   {} },

    { Q("segment-uids"),          Q("Segment UIDs"),          Q("linking"),   GlobalKind::String,   {} },
    { Q("previous-segment-uid"),  Q("Previous segment UID"),  Q("linking"),   GlobalKind::String,   {} },
    { Q("next-segment-uid"),      Q("Next segment UID"),      Q("linking"),   GlobalKind::String,   {} },

    { Q("chapters"),              Q("Chapter file"),          Q("chapters"),  GlobalKind::Path,     {} },
    { Q("chapter-language"),      Q("Chapter language"),      Q("chapters"),  GlobalKind::Language, {} },
    { Q("chapter-charset"),       Q("Chapter character set"), Q("chapters"),  GlobalKind::String,   {} },
    { Q("chapter-delay"),         Q("Chapter delay"),         Q("chapters"),  GlobalKind::String,   {},
      Q("whole milliseconds, may be negative (e.g. -200)") },
    { Q("chapter-stretch-by"),    Q("Chapter stretch by"),    Q("chapters"),  GlobalKind::String,   {},
      Q("a factor or a ratio (e.g. 1.0303 or 25/24)") },
    { Q("chapter-title-number"),  Q("DVD title number"),      Q("chapters"),  GlobalKind::Unsigned, {} },
    { Q("chapter-cue-name-format"), Q("Cue name format"),     Q("chapters"),  GlobalKind::String,   {} },
    { Q("chapter-generation-mode"), Q("Generate chapters"),   Q("chapters"),  GlobalKind::Enum,     chapterGenerationModes },
    { Q("chapter-generation-name-template"), Q("Name template"), Q("chapters"), GlobalKind::String, {} },
    { Q("chapter-generation-interval"), Q("Interval"),        Q("chapters"),  GlobalKind::String,   {} },
  };

  return s_properties;
}

} // anonymous namespace

std::vector<GlobalProperty> const &
globalProperties() {
  return properties();
}

GlobalProperty const *
findGlobalProperty(QString const &key) {
  for (auto const &property : properties())
    if (property.key == key)
      return &property;

  return nullptr;
}

QJsonValue
globalValue(Merge::MuxConfig const &config,
            GlobalProperty const &property) {
  auto const &key = property.key;

  if (key == Q("destination"))                     return config.m_destination;
  if (key == Q("title"))                           return config.m_title;
  if (key == Q("globalTags"))                      return config.m_globalTags;
  if (key == Q("segmentInfo"))                     return config.m_segmentInfo;
  if (key == Q("split-mode"))                      return splitModes.value(static_cast<int>(config.m_splitMode), Q("none"));
  if (key == Q("split-options"))                   return config.m_splitOptions;
  if (key == Q("split-max-files"))                 return static_cast<int>(config.m_splitMaxFiles);
  if (key == Q("link-files"))                      return config.m_linkFiles;
  if (key == Q("webm"))                            return config.m_webmMode;
  if (key == Q("stop-after-video-ends"))           return config.m_stopAfterVideoEnds;
  if (key == Q("additional-options"))              return config.m_additionalOptions;
  if (key == Q("segment-uids"))                    return config.m_segmentUIDs;
  if (key == Q("previous-segment-uid"))            return config.m_previousSegmentUID;
  if (key == Q("next-segment-uid"))                return config.m_nextSegmentUID;
  if (key == Q("chapters"))                        return config.m_chapters;
  if (key == Q("chapter-language"))                return Q(config.m_chapterLanguage.format());
  if (key == Q("chapter-charset"))                 return config.m_chapterCharacterSet;
  if (key == Q("chapter-delay"))                   return config.m_chapterDelay;
  if (key == Q("chapter-stretch-by"))              return config.m_chapterStretchBy;
  if (key == Q("chapter-title-number"))            return static_cast<int>(config.m_chapterTitleNumber);
  if (key == Q("chapter-cue-name-format"))         return config.m_chapterCueNameFormat;
  if (key == Q("chapter-generation-mode"))         return chapterGenerationModes.value(static_cast<int>(config.m_chapterGenerationMode), Q("none"));
  if (key == Q("chapter-generation-name-template")) return config.m_chapterGenerationNameTemplate;
  if (key == Q("chapter-generation-interval"))     return config.m_chapterGenerationInterval;

  return {};
}

std::optional<QJsonValue>
setGlobalProperty(Merge::MuxConfig &config,
                  QString const &key,
                  QJsonValue const &value,
                  QString &error) {
  auto property = findGlobalProperty(key);

  if (!property) {
    error = Q("unknown key: %1").arg(key);
    return {};
  }

  auto text = value.toString();

  if (property->kind == GlobalKind::Enum) {
    auto index = property->choices.indexOf(text);

    if (index < 0) {
      error = Q("%1 must be one of %2").arg(key).arg(property->choices.join(Q(", ")));
      return {};
    }

    if (key == Q("split-mode"))
      config.m_splitMode = static_cast<MC::SplitMode>(index);
    else
      config.m_chapterGenerationMode = static_cast<MC::ChapterGenerationMode>(index);

    return QJsonValue{text};
  }

  if (property->kind == GlobalKind::Bool) {
    auto yes = (text == Q("yes")) || (text == Q("true"));
    if (!value.isBool() && !yes && (text != Q("no")) && (text != Q("false"))) {
      error = Q("%1 must be a boolean or one of yes, no, true, false").arg(key);
      return {};
    }

    auto on = value.toBool(yes);

    if      (key == Q("webm"))                  config.m_webmMode          = on;
    else if (key == Q("link-files"))            config.m_linkFiles         = on;
    else if (key == Q("stop-after-video-ends")) config.m_stopAfterVideoEnds = on;

    return QJsonValue{on};
  }

  if (property->kind == GlobalKind::Unsigned) {
    bool parsed = true;
    auto number = value.isDouble() ? value.toInt(-1) : text.toInt(&parsed);

    if (!parsed || (number < 0)) {
      error = Q("%1 must be a whole number from 0 to %2").arg(key).arg(std::numeric_limits<int>::max());
      return {};
    }

    if (key == Q("split-max-files"))
      config.m_splitMaxFiles = static_cast<unsigned int>(number);
    else
      config.m_chapterTitleNumber = static_cast<unsigned int>(number);

    return QJsonValue{number};
  }

  if (property->kind == GlobalKind::Language) {
    auto parsed = mtx::bcp47::language_c::parse(to_utf8(text));

    if (!parsed.is_valid()) {
      error = Q("not a valid language tag: %1").arg(text);
      return {};
    }

    config.m_chapterLanguage = parsed;
    return QJsonValue{Q(config.m_chapterLanguage.format())};
  }

  if (!value.isString()) {
    error = Q("%1 must be a string").arg(key);
    return {};
  }

  if      (key == Q("destination")) {
    config.m_destination = (!text.isEmpty() && text.contains(Q(".."))) ? Merge::resolvePathPreservingLeaf(text) : text;

    // What was last *derived* is deliberately left alone, because that is what
    // says this one was not: the policy keeps a destination the user chose by
    // comparing the two and finding them different
    // (Tab::setOutputFileNameMaybe, merge/input.cpp:1922-1927).
    //
    // This used to clear it, with a comment claiming that is what marks the
    // value as chosen. It is the opposite: an empty `destinationAuto` switches
    // the guard *off*, since there is nothing to differ from. Harmless while
    // nothing re-derived after files were added, and the moment unticking the
    // video did, a typed destination was overwritten by the next tick.
    //
    // Upstream clears it in two places and neither is this one: when the
    // destination is being emptied (Tab::clearDestination) and just before a
    // forced re-derivation, which wants no guard.
    if (text.isEmpty()) {
      config.m_destinationAuto.clear();
      config.m_destinationUniquenessSuffix.clear();
    }
  }
  else if (key == Q("title"))                           config.m_title                          = text;
  else if (key == Q("globalTags"))                      config.m_globalTags                     = (!text.isEmpty() && text.contains(Q(".."))) ? Merge::resolvePathPreservingLeaf(text) : text;
  else if (key == Q("segmentInfo"))                     config.m_segmentInfo                    = (!text.isEmpty() && text.contains(Q(".."))) ? Merge::resolvePathPreservingLeaf(text) : text;
  else if (key == Q("split-options"))                   config.m_splitOptions                   = text;
  else if (key == Q("additional-options"))              config.m_additionalOptions              = text;
  else if (key == Q("segment-uids"))                    config.m_segmentUIDs                    = text;
  else if (key == Q("previous-segment-uid"))            config.m_previousSegmentUID             = text;
  else if (key == Q("next-segment-uid"))                config.m_nextSegmentUID                 = text;
  else if (key == Q("chapters"))                        config.m_chapters                       = (!text.isEmpty() && text.contains(Q(".."))) ? Merge::resolvePathPreservingLeaf(text) : text;
  else if (key == Q("chapter-charset"))                 config.m_chapterCharacterSet            = text;
  else if (key == Q("chapter-delay")) {
    auto parsed = parseDelayValue(text, error, Q("chapter-delay"), Q("chapter-stretch-by"));
    if (!parsed)
      return {};
    if (parsed->reset && !config.m_chapterStretchBy.trimmed().isEmpty()) {
      error = Q("chapter-delay \"reset\" cannot be combined with chapter-stretch-by");
      return {};
    }
    text = text.trimmed();
    config.m_chapterDelay = text;
  } else if (key == Q("chapter-stretch-by")) {
    auto parsed = parseStretchByValue(text, error, Q("chapter-stretch-by"));
    if (!parsed)
      return {};
    if (!parsed->empty && (config.m_chapterDelay.trimmed() == Q("reset"))) {
      error = Q("chapter-delay \"reset\" cannot be combined with chapter-stretch-by");
      return {};
    }
    text = text.trimmed();
    config.m_chapterStretchBy = text;
  } else if (key == Q("chapter-cue-name-format"))         config.m_chapterCueNameFormat           = text;
  else if (key == Q("chapter-generation-name-template")) config.m_chapterGenerationNameTemplate = text;
  else if (key == Q("chapter-generation-interval"))     config.m_chapterGenerationInterval      = text;
  else {
    error = Q("no setter for %1").arg(key);
    return {};
  }

  return QJsonValue{text};
}

}
