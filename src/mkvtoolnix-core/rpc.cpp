#include "common/common_pch.h"

#include <mutex>
#include <thread>

#include <QProcess>
#include <QRegularExpression>

#include <QFileInfo>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QJsonValue>

#include <algorithm>
#include <cctype>
#include <cerrno>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <string>

#if !defined(SYS_WINDOWS)
# include <unistd.h>
#endif

#include "common/at_scope_exit.h"
#include "common/chapters/chapters.h"
#include "common/file_types.h"
#include "common/kax_info.h"
#include "common/math_fwd.h"
#include "common/path.h"
#include "common/qt.h"
#include "common/strings/parsing.h"
#include "common/tags/tags.h"
#include "common/version.h"
#include "common/xml/ebml_tags_converter.h"
#include "mkvtoolnix-core/attachments.h"
#include "mkvtoolnix-core/chapters.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-core/chapters_xml.h"
#include "mkvtoolnix-core/cover_art.h"
#include "mkvtoolnix-core/destination.h"
#include "mkvtoolnix-core/file_extent.h"
#include "mkvtoolnix-core/drop_rules.h"
#include "mkvtoolnix-core/file_adder.h"
#include "mkvtoolnix-core/file_mover.h"
#include "mkvtoolnix-core/file_remover.h"
#include "mkvtoolnix-core/global_props.h"
#include "mkvtoolnix-core/job_queue.h"
#include "mkvtoolnix-core/languages.h"
#include "mkvtoolnix-core/metadata_files.h"
#include "mkvtoolnix-core/mux_runner.h"
#include "mkvtoolnix-core/rpc.h"
#include "mkvtoolnix-core/subtitle_extractor.h"
#include "mkvtoolnix-core/tab_policy.h"
#include "mkvtoolnix-core/track_binding.h"
#include "mkvtoolnix-core/tags.h"
#include "mkvtoolnix-core/track_mover.h"
#include "mkvtoolnix-core/track_props.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/attachment.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/command_line_options.h"
#include "mkvtoolnix-gui/util/settings.h"
#include "mkvtoolnix-gui/util/string.h"

namespace mtx::gui::Core {

namespace {

QString
nameForType(Merge::TrackType type) {
  switch (type) {
    case Merge::TrackType::Audio:      return Q("audio");
    case Merge::TrackType::Video:      return Q("video");
    case Merge::TrackType::Subtitles:  return Q("subtitles");
    case Merge::TrackType::Buttons:    return Q("buttons");
    case Merge::TrackType::Chapters:   return Q("chapters");
    case Merge::TrackType::GlobalTags: return Q("global-tags");
    case Merge::TrackType::Tags:       return Q("tags");
    case Merge::TrackType::Attachment: return Q("attachment");
  }
  return Q("unknown");
}

QString
attachmentId(Merge::Attachment const &attachment) {
  return attachment.m_sessionId.toString(QUuid::WithoutBraces);
}

std::optional<uint64_t>
optionalUIntProperty(Merge::Track const &track,
                     QString const &key) {
  if (!track.m_properties.contains(key))
    return {};
  bool ok{};
  auto value = track.m_properties.value(key).toULongLong(&ok);
  return ok ? std::optional<uint64_t>{value} : std::nullopt;
}

std::optional<EditableRow>
findEditableRow(Session const &session, QString const &id) {
  if (auto track = session.track(id))
    return EditableRow{track};

  auto const &attachments = session.config->m_attachments;
  for (qsizetype index = 0; index < attachments.size(); ++index)
    if (attachmentId(*attachments.at(index)) == id)
      return EditableRow{index};

  return {};
}

std::optional<int64_t>
effectiveMatroskaStartNs(Merge::Track const &track) {
  if (!track.m_file || (track.m_file->m_type != mtx::file_type_e::matroska))
    return {};

  auto readMinTs = [](Merge::Track const &candidate) -> std::optional<int64_t> {
    if (!candidate.m_properties.contains(Q("minimum_timestamp")))
      return {};
    bool ok = false;
    auto val = candidate.m_properties.value(Q("minimum_timestamp")).toLongLong(&ok);
    return ok ? std::optional<int64_t>{val} : std::nullopt;
  };

  auto trackMin = readMinTs(track);
  if (!trackMin)
    return {};

  std::optional<int64_t> globalMin;
  for (auto const &candidate : track.m_file->m_tracks) {
    if (auto ts = readMinTs(*candidate))
      globalMin = globalMin ? std::min(*globalMin, *ts) : *ts;
  }

  // Matches kax_reader_c::determine_global_timestamp_offset_to_apply() for
  // non-appended files: negative minimum timestamps shift the whole file to 0.
  auto globalOffset = (globalMin && (*globalMin < 0)) ? *globalMin : int64_t{0};
  return *trackMin - globalOffset;
}

QString
composeDelayWithResidualOffset(QString const &originalDelay,
                               QString const &stretchBy,
                               int64_t deltaNs) {
  if (std::abs(deltaNs) <= 1'000'000)
    return originalDelay;

  auto trimmed = originalDelay.trimmed();
  int64_t existingMs = 0;
  if (!trimmed.isEmpty() && !mtx::string::parse_number(to_utf8(trimmed), existingMs))
    return originalDelay;

  mtx_mp_rational_t factor{1, 1};
  auto stretch = to_utf8(stretchBy.trimmed());
  if (!stretch.empty()) {
    mtx_mp_rational_t parsedFactor{1, 1};
    auto parsed = false;
    auto slash = stretch.find('/');
    if (slash != std::string::npos) {
      mtx_mp_rational_t num, den;
      if (mtx::string::parse_floating_point_number_as_rational(stretch.substr(0, slash), num)
          && mtx::string::parse_floating_point_number_as_rational(stretch.substr(slash + 1), den)
          && (num > mtx_mp_rational_t{0, 1}) && (den > mtx_mp_rational_t{0, 1})) {
        parsedFactor = num / den;
        parsed = true;
      }
    } else {
      parsed = mtx::string::parse_floating_point_number_as_rational(stretch, parsedFactor)
            && (parsedFactor > mtx_mp_rational_t{0, 1});
    }
    if (parsed)
      factor = parsedFactor;
  }

  auto shiftMs = mtx::to_int_rounded(factor * mtx::rational(deltaNs, int64_t{1'000'000}));
  auto combined = existingMs + shiftMs;
  if ((combined == 0) && trimmed.isEmpty())
    return {};

  return QString::number(combined);
}

QString
smallAttachmentId(QString const &parent) {
  return Q("small-cover-%1").arg(parent);
}

QJsonObject
smallAttachment(QString const &parent, QString const &name, QString const &mime, QString const &data, bool copy) {
  return {{Q("id"), smallAttachmentId(parent)}, {Q("type"), Q("attachment")}, {Q("codec"), mime},
          {Q("name"), Q("small_") + name}, {Q("copy"), copy},
          {Q("bytes"), static_cast<qint64>(QByteArray::fromBase64(data.toLatin1()).size())},
          {Q("properties"), QJsonObject{{Q("generatedCover"), true}}}};
}

// The configuration stores edited metadata in three different places because
// those are the three mkvmerge options: a chapter file is global, global tags
// are global, and track tags belong to the regular track they target. A
// front-end points at none of those; it points at the chapters/tags row it is
// editing. Resolve that row here, once, so clients do not need a copy of the
// mapping.
QString *
metadataReplacementSlot(Merge::MuxConfig &config,
                        Merge::Track &row) {
  if (row.isChapters())
    return &config.m_chapters;

  if (row.isGlobalTags())
    return &config.m_globalTags;

  if (!row.isTags() || !row.m_file)
    return nullptr;

  for (auto const &track : row.m_file->m_tracks)
    if (track->isRegular() && (track->m_id == row.m_id))
      return &track->m_tags;

  return nullptr;
}

QString
metadataReplacementTarget(Merge::MuxConfig const &config,
                          Merge::Track const &row) {
  if (row.isChapters())
    return config.m_chapters;

  if (row.isGlobalTags())
    return config.m_globalTags;

  if (!row.isTags() || !row.m_file)
    return {};

  for (auto const &track : row.m_file->m_tracks)
    if (track->isRegular() && (track->m_id == row.m_id))
      return track->m_tags;

  return {};
}

bool
sameMetadataPath(QString const &a,
                 QString const &b) {
  return !a.isEmpty()
      && !b.isEmpty()
      && (QDir::fromNativeSeparators(Merge::resolvePathPreservingLeaf(a))
          == QDir::fromNativeSeparators(Merge::resolvePathPreservingLeaf(b)));
}

bool
metadataReplacementActive(Merge::MuxConfig const &config,
                          Merge::Track const &row) {
  auto replacement = metadataReplacementPath(row);
  return !replacement.isEmpty()
      && !row.m_muxThis
      && sameMetadataPath(metadataReplacementTarget(config, row), replacement);
}

bool
hasActiveChaptersOwner(Merge::MuxConfig const &config) {
  auto ownsFile = [&config](Merge::SourceFile const &file) {
    return std::any_of(file.m_tracks.begin(), file.m_tracks.end(), [&config](auto const &track) {
      return track->isChapters() && metadataReplacementActive(config, *track);
    });
  };
  for (auto const &file : config.m_files) {
    if (ownsFile(*file))
      return true;
    for (auto const &appended : file->m_appendedFiles)
      if (ownsFile(*appended))
        return true;
    for (auto const &part : file->m_additionalParts)
      if (ownsFile(*part))
        return true;
  }
  return false;
}

bool
hasStandaloneChapters(Merge::MuxConfig const &config) {
  return !config.m_chapters.trimmed().isEmpty() && !hasActiveChaptersOwner(config);
}

bool
hasCompetingChaptersOption(Merge::MuxConfig const &config) {
  for (auto const &token : Merge::activeAdditionalOptionTokens(config))
    if ((token == Q("--chapters")) || token.startsWith(Q("--chapters=")))
      return true;
  return false;
}

struct PreparedOpenInputs {
  QStringList mediaPaths;
  QString chapterPath;
};

std::optional<PreparedOpenInputs>
classifyOpenInputs(QStringList const &paths,
                   bool classifyXml,
                   QString &error) {
  PreparedOpenInputs prepared;
  QStringList chapterPaths;

  for (auto const &rawPath : paths) {
    auto const path = Merge::resolvePathPreservingLeaf(rawPath);
    if (classifyXml && hasXmlExtension(path)) {
      auto classified = classifyOpenXml(path);
      if ((classified.role == XmlRole::Invalid) || (classified.role == XmlRole::Unsupported)) {
        error = classified.error;
        return {};
      }
      if (classified.role == XmlRole::Chapters) {
        chapterPaths << path;
        continue;
      }
    }
    prepared.mediaPaths << path;
  }

  if (chapterPaths.size() > 1) {
    error = Q("Only one external chapter file is allowed. Unmark the others.\n%1")
              .arg(chapterPaths.join(Q("\n")));
    return {};
  }

  if (!chapterPaths.isEmpty())
    prepared.chapterPath = chapterPaths.first();

  return prepared;
}

std::optional<uint64_t>
metadataEntries(Merge::Track const &row,
                QString const &path,
                QString &error,
                QJsonArray *values = nullptr) {
  if (path.isEmpty() || !QFileInfo{path}.isFile()) {
    error = Q("%1 is not a file").arg(path);
    return {};
  }

  try {
    if (row.isChapters()) {
      ScopedChapterUidReset uidReset;
      auto chapters = mtx::chapters::parse(to_utf8(path), 0, -1, 0, {}, "", true);
      if (!chapters) {
        error = Q("%1 contains no chapters").arg(path);
        return {};
      }

      return mtx::chapters::count_atoms(*chapters);
    }

    auto tags = mtx::xml::ebml_tags_converter_c::parse_file(to_utf8(path), true);
    if (!tags) {
      error = Q("%1 contains no tags").arg(path);
      return {};
    }

    if (values) {
      std::function<void(libebml::EbmlMaster &)> appendValues;
      appendValues = [&](libebml::EbmlMaster &master) {
        for (auto child : master) {
          if (auto simple = dynamic_cast<libmatroska::KaxTagSimple *>(child)) {
            values->append(QJsonObject{
              { Q("name"),  Q(mtx::tags::get_simple_name(*simple))  },
              { Q("value"), Q(mtx::tags::get_simple_value(*simple)) },
            });
          }

          if (auto nested = dynamic_cast<libebml::EbmlMaster *>(child))
            appendValues(*nested);
        }
      };
      appendValues(*tags);
    }

    return mtx::tags::count_simple(*tags);

  } catch (mtx::exception const &ex) {
    error = Q("%1: %2").arg(path, Q(ex.what()));
    return {};
  } catch (std::exception const &ex) {
    error = Q("%1: %2").arg(path, Q(ex.what()));
    return {};
  } catch (...) {
    error = row.isChapters() ? Q("%1 is not a valid chapters file").arg(path)
                             : Q("%1 is not a valid tags file").arg(path);
    return {};
  }
}

QJsonObject
describeTrack(Session const &session,
              Merge::Track const &track) {
  QJsonObject object;

  object[Q("id")]       = session.idFor(&track);
  object[Q("type")]     = nameForType(track.m_type);
  object[Q("codec")]    = track.m_codec;
  object[Q("language")] = Q(track.m_language.format());
  object[Q("name")]     = track.isAttachment() ? track.attachmentOutputName() : track.m_name;
  object[Q("copy")]     = track.m_muxThis;
  object[Q("enabled")]  = track.m_trackEnabledFlag == 1;
  object[Q("default")]  = track.m_defaultTrackFlag;
  object[Q("forced")]   = track.m_forcedTrackFlag == 1;
  object[Q("appended")] = track.isAppended();

  // The other eleven merge.setTrack can write. They were writable and not
  // readable, which is a state nobody meant to build: a front-end could set a
  // delay and then had no way to show it, so none offered any of these and the
  // gap stayed invisible. Anything that hands a track's properties to a person
  // -- a details pane, a file opened in an editor -- needs to say what they are
  // now, and the schema (merge.trackSchema) promises all sixteen.
  //
  // Sent whatever their value, empty and false included. The five above do that
  // already, and a field that appears only when set cannot be told from a field
  // the core does not have.
  object[Q("hearingImpaired")]  = track.m_hearingImpairedFlag;
  object[Q("visualImpaired")]   = track.m_visualImpairedFlag;
  object[Q("textDescriptions")] = track.m_textDescriptionsFlag;
  object[Q("original")]         = track.m_originalFlag;
  object[Q("commentary")]       = track.m_commentaryFlag;
  object[Q("tags")]             = track.m_tags;
  object[Q("delay")]            = track.m_delay;
  object[Q("stretchBy")]        = track.m_stretchBy;
  object[Q("characterSet")]     = track.m_characterSet;
  object[Q("defaultDuration")]  = track.m_defaultDuration;

  // Spelled as merge.setTrack takes it and merge.trackSchema lists it, rather
  // than as the enum: a front-end offering the choices from the schema and
  // reading the current one from here must find the same word in both.
  object[Q("compression")] = track.m_compression == Merge::TrackCompression::None ? Q("none")
                           : track.m_compression == Merge::TrackCompression::Zlib ? Q("zlib")
                           :                                                        Q("default");

  if (track.m_appendedTo)
    object[Q("appendedTo")] = session.idFor(track.m_appendedTo);

  // Which file it came from. The Qt GUI gives this a column of its own
  // (TrackModel, "Source file"), and without it two tracks from two files can be
  // indistinguishable -- chapters, tags and global tags carry no codec, no name
  // and no properties at all, so two of them are the same row twice and
  // excluding "the right one" is a guess.
  if (track.m_file)
    object[Q("file")] = session.idFor(track.m_file);

  // mkvmerge's own id for the track within its file, which is not the stable id
  // above: that one identifies an object in this session, this one identifies a
  // track in a file. It matters because a Tags row carries the id of the track
  // it describes rather than one of its own (FileIdentifier::parseTrackTags), so
  // it is the only thing linking "tags, 3 entries" to the track those tags are
  // about. Left out when absent, which is the default of -1 -- global tags and
  // chapters have no track to point at.
  if (track.m_id >= 0)
    object[Q("trackId")] = static_cast<qint64>(track.m_id);

  // What a scan found, when one has run. Sent under their own names rather than
  // merged into the tag_* properties: those are what the file says about
  // itself, these are what reading it showed, and a front-end that could not
  // tell them apart could not explain where a number came from.
  if (track.m_file) {
    auto number = track.m_properties.value(Q("number")).toULongLong();
    if (auto measured = session.measurementFor(session.idFor(track.m_file), number); measured) {
      object[Q("measuredBytes")]   = static_cast<qint64>(measured->bytes);
      object[Q("measuredBitrate")] = static_cast<qint64>(measured->bitrate);
    }
  }

  if (!track.m_timestamps.trimmed().isEmpty())
    object[Q("timestamps")] = track.m_timestamps;

  if (auto ext = extractableSubtitleExtension(track); ext)
    object[Q("extractableExtension")] = *ext;

  // For those same three types mkvmerge reports a count rather than a codec, and
  // the GUI shows it where the codec would go (TrackModel::setItemsFromTrack).
  // Sent as its own field rather than pushed into "codec": what it counts is a
  // fact, and calling three tag entries a codec would be a front-end's decision
  // made here.
  if (track.isChapters() || track.isGlobalTags() || track.isTags())
    object[Q("entries")] = static_cast<qint64>(track.m_size);

  // An edited metadata file supersedes the source's count and values, even
  // when it becomes unreadable after the edit was applied.
  auto replacement = metadataReplacementPath(track);
  if (!replacement.isEmpty()) {
    object[Q("overridden")]  = true;
    object[Q("replacement")] = replacement;
    object[Q("copy")]        = metadataReplacementActive(*session.config, track);
    object.remove(Q("entries"));

    QString error;
    QJsonArray values;
    if (auto entries = metadataEntries(track, replacement, error, &values); entries) {
      object[Q("entries")] = static_cast<qint64>(*entries);
      if (track.isGlobalTags() || track.isTags())
        object[Q("metadataValues")] = values;

    } else
      object[Q("metadataUnread")] = error;

  } else if (!track.m_simpleTags.isEmpty()) {
    QJsonArray values;
    for (auto const &[name, value] : track.m_simpleTags)
      values.append(QJsonObject{ { Q("name"), name }, { Q("value"), value } });

    object[Q("metadataValues")] = values;

  } else if ((track.isGlobalTags() || track.isTags()) && track.m_file) {
    auto fileId = session.idFor(track.m_file);
    if (track.isGlobalTags())
      object[Q("metadataValues")] = session.globalTagValues(fileId);

    auto why = session.tagReadError(fileId);
    if (why.isEmpty() && track.isGlobalTags())
      why = session.globalTagError(fileId);
    if (!why.isEmpty()) {
      // Without the file name it leads with. The reason is attached to one
      // file's row, which already says which file it is, and a path repeated
      // into a details pane wraps over several lines and buries the sentence
      // that matters.
      auto name = track.m_file->m_fileName;
      if (why.startsWith(name + Q(" ")))
        why = why.mid(name.length() + 1);

      object[Q("metadataUnread")] = why;
    }
  }

  // The same field, and for an attachment it holds something else entirely: the
  // number of bytes mkvmerge reported for the attached file
  // (FileIdentifier::parseAttachment reads identification's "size" into it). Sent
  // under its own name for that reason -- a front-end told "entries: 3000000"
  // would have every right to draw three million tag entries.
  //
  // Worth sending because those bytes go into the output whole, unlike a
  // stream's, and a front-end summing what the output will weigh cannot see them
  // otherwise: a font pack for a subtitle track is tens of megabytes, which is an
  // order more than a container costs.
  if (track.isAttachment()) {
    object[Q("bytes")]        = static_cast<qint64>(track.m_size);
    object[Q("originalName")] = track.m_name;
  }

  // properties preserves the identification output's naming and meaning
  // (pixel_dimensions, audio_channels, audio_sampling_frequency, etc.), while
  // the RPC owns its lossless wire representation.
  //
  // Exception: properties.uid (TrackUID on regular tracks and FileUID on
  // embedded attachments) is an unsigned 64-bit integer that exceeds IEEE-754's
  // 53-bit safe integer range and causes Qt 6 QJsonValue::fromVariant to round
  // unsigned values > INT64_MAX. Always emit it as an exact decimal string
  // (omitted when absent or 0) per I-JSON RFC 7493 section 2.2, leaving
  // mkvmerge -J and .mtxcfg untouched.
  //
  // Raw rather than pre-formatted on purpose. TrackModel::summarizeProperties()
  // renders these as "48000 Hz, 6 channels" for the GUI, but that is
  // presentation, not a merge rule -- a terminal wants "48k 5.1" and something
  // else wants it translated. Sending numbers duplicates no logic; sending
  // sentences would decide the layout for every front-end at once.
  QJsonObject properties;
  for (auto it = track.m_properties.begin(); it != track.m_properties.end(); ++it) {
    if (it.key() == Q("uid")) {
      bool ok{};
      auto uid = it.value().toULongLong(&ok);
      if (ok && (uid != 0))
        properties[Q("uid")] = QString::number(uid);
      continue;
    }
    properties[it.key()] = QJsonValue::fromVariant(it.value());
  }
  object[Q("properties")] = properties;

  return object;
}

QJsonObject
describeFile(Session const &session,
             Merge::SourceFile const &file,
             bool appended,
             bool refreshExtents) {
  QJsonObject object;

  auto id            = session.idFor(&file);
  object[Q("id")]          = id;
  object[Q("fileName")]    = file.m_fileName;
  object[Q("container")]   = file.container();
  object[Q("containerId")] = Q(mtx::file_type_t::get_name(file.m_type).get_untranslated());
  object[Q("appended")]    = appended;

  // *Which* file it is appended to, as a track already reports. Without it a
  // front-end can see that a file is appended and not whose child it is, so
  // "does this file have anything appended to it" was a guess from the order of
  // the list -- and that question decides whether an operation would take other
  // files with it: removing a file removes everything appended to it.
  //
  // Absent rather than empty for a top-level file, so the two cases cannot be
  // confused by a reader that forgets which way round the flag goes.
  if (file.m_appendedTo)
    object[Q("appendedTo")] = session.idFor(file.m_appendedTo);

  // Cached across pure in-memory edits so toggling checkboxes or dragging tracks
  // does not re-stat/open every source file on slow network shares; refreshed
  // explicitly by merge.state, file operations, and run/abort.
  auto extent = session.extentFor(id, file.m_fileName, refreshExtents);
  if (extent.exists)
    object[Q("size")] = static_cast<qint64>(extent.onDisk);
  object[Q("allocatedSize")] = static_cast<qint64>(extent.allocated);
  object[Q("completeness")]  = extent.completenessName();
  if (extent.declared)
    object[Q("declaredSize")] = static_cast<qint64>(*extent.declared);

  // Whether the file on disk is still the file we described. Everything above
  // -- the track list, the sizes, the durations -- came from the identification
  // done when it was added, and a file that has been rewritten since makes all
  // of it a description of something else.
  //
  // Length as well as mtime, which may have coarse filesystem resolution.
  //
  // Reported, not acted on. Reloading shifts track ids and takes the copy
  // flags, the order and any renames with them, which is a decision rather than
  // a consequence.
  // Not for a file that is still arriving. A download changes every second by
  // definition, and a mark that is always lit is one nobody reads. That case
  // has its own report -- completeness -- which says the same thing better.
  auto identified = session.identifiedAs(id);
  auto changed    = identified && ((identified->size != extent.onDisk) || (identified->modified != extent.modified));

  object[Q("stale")] = changed && (extent.completeness() == FileExtent::Completeness::Complete);

  if (!file.m_additionalParts.isEmpty())
    object[Q("multiPart")] = true;
  if (file.m_isPlaylist)
    object[Q("playlist")] = true;

  QJsonObject properties;
  for (auto it = file.m_properties.begin(); it != file.m_properties.end(); ++it)
    properties[it.key()] = QJsonValue::fromVariant(it.value());
  object[Q("properties")] = properties;

  return object;
}

// The same shape the CLI's "state" command emits, with stable ids in place of
// positions. Flat and in mux order, because that is the order the tracks reach
// mkvmerge and the only one a front-end has any use for.
QJsonObject
stateObject(Session const &session,
            bool refreshExtents = false,
            QJsonArray notices = {}) {
  auto const &config = *session.config;
  QJsonObject root, global;

  // Every global merge.set can write, from the same table merge.globalSchema
  // publishes -- so a key added there is reported without anyone remembering to
  // come here.
  //
  // Four of them were listed by hand, and the other ten were writable and not
  // readable. That is the same defect the tracks had, and it hid the same way:
  // a value no front-end can display is one none offers, so nobody misses it.
  // It surfaced when editing a file's chapters set the `chapters` global and
  // there was no way to see that it had.
  for (auto const &property : globalProperties())
    global[property.key] = globalValue(config, property);

  // Derived state. Whether the destination is already there is a
  // filesystem fact, reported like the source files' sizes are so a front-end can
  // ask before it overwrites; whether splitting is on is derived from which of
  // the split settings hold values.
  auto existingDestination = findExistingDestination(config);
  auto const webm = effectiveWebmMode(config);
  global[Q("destinationExists")] = existingDestination.has_value();
  if (existingDestination)
    global[Q("existingDestination")] = *existingDestination;
  global[Q("splitting")]         = config.isSplittingEnabled();
  global[Q("discardsFootage")]   = discardsFootage(config);
  global[Q("effectiveWebm")]     = webm;

  QJsonArray files;
  for (auto const &file : config.m_files) {
    files << describeFile(session, *file, false, refreshExtents);

    // Appended files are not in m_files, so a front-end walking only that list
    // would not see them at all.
    for (auto const &appended : file->m_appendedFiles)
      files << describeFile(session, *appended, true, refreshExtents);
  }
  root[Q("files")] = files;

  QJsonArray tracks;
  for (auto const &track : config.m_tracks) {
    tracks << describeTrack(session, *track);

    for (auto const &appended : track->m_appendedTracks)
      tracks << describeTrack(session, *appended);
  }

  if (hasStandaloneChapters(config)) {
    QJsonObject chap;
    chap[Q("id")]         = Q("chapters");
    chap[Q("type")]       = Q("chapters");
    chap[Q("copy")]       = true;
    chap[Q("path")]       = config.m_chapters;
    chap[Q("name")]       = QFileInfo{config.m_chapters}.fileName();
    chap[Q("properties")] = QJsonObject{};

    if (auto checked = validateChaptersFile(config.m_chapters); checked.ok) {
      chap[Q("entries")] = static_cast<qint64>(checked.atomCount);
      if (webm && !checked.webmWarning.isEmpty()) {
        global[Q("webmChapterWarning")] = checked.webmWarning;
        if (!notices.isEmpty())
          notices.prepend(checked.webmWarning);
      }
    } else
      chap[Q("metadataUnread")] = checked.error;

    tracks << chap;
  }
  root[Q("global")] = global;
  if (!notices.isEmpty())
    root[Q("notices")] = notices;

  // The files carried inside the source files -- fonts for a subtitle track, cover
  // art -- which are not in `m_tracks` and so were in no list a front-end could
  // read. They have ids like every other row (refreshIds mints them), they take
  // `copy` from the same flag mkvmerge's `--attachments` is built from, and their
  // bytes land in the output, so leaving them out made the front-end's own row
  // list disagree with what would be written.
  //
  // At the end rather than after each file's tracks: `m_tracks` is in mux order,
  // which interleaves files, so there is no "after this file's tracks" position to
  // put them in. An attachment has no place in the track order anyway.
  auto attachmentsOf = [&session, &tracks](Merge::SourceFile const &file) {
    for (auto const &attached : file.m_attachedFiles) {
      tracks << describeTrack(session, *attached);
      if (!attached->m_smallCoverData.isEmpty())
        tracks << smallAttachment(session.idFor(attached.get()), attached->attachmentOutputName(),
                                  attached->m_codec, attached->m_smallCoverData, attached->m_muxThis);
    }
  };

  for (auto const &file : config.m_files) {
    attachmentsOf(*file);

    // Appended files carry their own, and mkvmerge is told about them per file --
    // SourceFile::buildMkvmergeOptions recurses into the appended ones and each
    // builds its own `--attachments`.
    for (auto const &appended : file->m_appendedFiles)
      attachmentsOf(*appended);
  }
  for (auto const &attachment : config.m_attachments) {
    auto id = attachmentId(*attachment);
    QJsonObject entry{{Q("id"), id},
                      {Q("type"), Q("attachment")}, {Q("codec"), attachment->m_MIMEType},
                      {Q("name"), attachment->outputName()}, {Q("originalName"), attachment->m_name},
                      {Q("copy"), attachment->m_copy},
                      {Q("path"), attachment->m_fileName}};
    QFileInfo info{attachment->m_fileName};
    if (info.isFile())
      entry[Q("bytes")] = info.size();
    tracks << entry;
    if (!attachment->m_smallCoverData.isEmpty())
      tracks << smallAttachment(id, attachment->outputName(), attachment->m_MIMEType,
                                attachment->m_smallCoverData, attachment->m_copy);
  }
  root[Q("tracks")] = tracks;

  // Which files are being scanned, so a front-end does not have to remember
  // what merge.measure told it and hope the matching notification arrives.
  QJsonArray measuring;
  for (auto const &id : session.measuring())
    measuring << id;
  root[Q("measuring")] = measuring;

  // Whether a mux is running, for the same reason `measuring` is here: a
  // front-end that remembered what "started" said would show a progress bar
  // forever if the finishing notification were ever missed.
  root[Q("muxing")] = session.muxing();
  root[Q("extracting")] = session.extracting();

  // What can be taken back, and what it would take back. Reported rather than
  // remembered: a front-end that counted its own edits would be keeping a
  // second copy of a fact only the core can be right about -- it does not know
  // which edits changed anything, and an edit that changed nothing is not on
  // the stack.
  QJsonObject undo;
  undo[Q("can")]   = session.undo.canUndo();
  undo[Q("label")] = session.undo.undoLabel();
  root[Q("undo")]  = undo;

  QJsonObject redo;
  redo[Q("can")]   = session.undo.canRedo();
  redo[Q("label")] = session.undo.redoLabel();
  root[Q("redo")]  = redo;

  return root;
}

QJsonObject
errorObject(RpcError code,
            QString const &message) {
  QJsonObject error;
  error[Q("code")]    = static_cast<int>(code);
  error[Q("message")] = message;
  return error;
}

bool
isAttachmentRow(EditableRow const &row) {
  if (std::holds_alternative<qsizetype>(row))
    return true;
  auto const *track = std::get<Merge::Track *>(row);
  return track && track->isAttachment();
}

void
applyCopy(Merge::MuxConfig &config,
          EditableRow const &row,
          bool copy) {
  if (auto index = std::get_if<qsizetype>(&row)) {
    auto const &attachment = config.m_attachments.at(*index);
    if (attachment->m_copy != copy) {
      auto updated = std::make_shared<Merge::Attachment>(*attachment);
      updated->m_copy = copy;
      config.m_attachments[*index] = updated;
    }
    return;
  }

  auto &track = *std::get<Merge::Track *>(row);
  auto slot = metadataReplacementSlot(config, track);
  if (slot && !track.m_tags.isEmpty()) {
    // Selecting an edited metadata row activates the replacement and keeps
    // the embedded row excluded. Deselecting parks the edit for later use.
    if (copy)
      *slot = track.m_tags;
    else if (sameMetadataPath(*slot, track.m_tags))
      slot->clear();
    setMuxThis(track, false);
    return;
  }
  setMuxThis(track, copy);
}

bool
effectiveCopy(Merge::MuxConfig const &config,
              EditableRow const &row) {
  if (auto index = std::get_if<qsizetype>(&row))
    return config.m_attachments.at(*index)->m_copy;

  auto const &track = *std::get<Merge::Track *>(row);
  return metadataReplacementPath(track).isEmpty() ? track.m_muxThis : metadataReplacementActive(config, track);
}

void
refreshDestination(Merge::MuxConfig &config) {
  applyDestination(config, computeDestination(config, config.m_destination, false, DestinationEnv::defaults()));
}

enum class ChapterImport { Initial, Undoable };

void
applyImportedChapters(Merge::MuxConfig &config,
                      QString const &chapterPath,
                      ChapterImport mode,
                      QJsonArray &notices) {
  auto hadPrevious = !config.m_chapters.trimmed().isEmpty();
  auto wasEdited   = hadPrevious && hasActiveChaptersOwner(config);
  auto prevName    = wasEdited ? Q("edited chapters") : QFileInfo{config.m_chapters}.fileName();
  auto nextName    = QFileInfo{chapterPath}.fileName();

  QStringList deselectedSources;
  auto deselectFileChapters = [&deselectedSources, &chapterPath](Merge::SourceFile const &file) {
    for (auto const &track : file.m_tracks) {
      if (!track->isChapters())
        continue;
      if (!track->m_tags.isEmpty() && sameMetadataPath(track->m_tags, chapterPath))
        track->m_tags.clear();
      if (track->m_muxThis) {
        setMuxThis(*track, false);
        auto name = QFileInfo{file.m_fileName}.fileName();
        if (!deselectedSources.contains(name))
          deselectedSources << name;
      }
    }
  };
  for (auto const &file : config.m_files) {
    deselectFileChapters(*file);
    for (auto const &appended : file->m_appendedFiles)
      deselectFileChapters(*appended);
    for (auto const &part : file->m_additionalParts)
      deselectFileChapters(*part);
  }

  config.m_chapters = chapterPath;
  if (!deselectedSources.isEmpty())
    refreshDestination(config);

  auto notice = hadPrevious ? Q("replaced %1 with %2").arg(prevName, nextName)
                            : Q("imported chapters from %1").arg(nextName);
  if (!deselectedSources.isEmpty()) {
    notice += Q(" — deselected embedded chapters from %1").arg(deselectedSources.join(Q(", ")));
    notice += mode == ChapterImport::Undoable ? Q(" (Space to re-enable embedded chapters, u to undo)")
                                             : Q(" (Space to re-enable embedded chapters)");
  } else if (wasEdited && (mode == ChapterImport::Undoable)) {
    notice += Q(" (u to undo)");
  }
  notices << notice;
}

void
noteAddedEmbeddedChapters(Merge::MuxConfig const &config,
                          QVector<Merge::SourceFilePtr> const &added,
                          QJsonArray &notices) {
  if (!hasStandaloneChapters(config) || added.isEmpty())
    return;

  QStringList sourcesWithChapters;
  auto inspect = [&sourcesWithChapters](Merge::SourceFile const &file) {
    if (std::any_of(file.m_tracks.begin(), file.m_tracks.end(),
                    [](auto const &track) { return track->isChapters() && track->m_muxThis; })) {
      auto name = QFileInfo{file.m_fileName}.fileName();
      if (!sourcesWithChapters.contains(name))
        sourcesWithChapters << name;
    }
  };
  for (auto const &file : added) {
    inspect(*file);
    for (auto const &appended : file->m_appendedFiles)
      inspect(*appended);
  }

  if (!sourcesWithChapters.isEmpty())
    notices << Q("%1 also has embedded chapters alongside %2 — Space on a chapters row to exclude")
                 .arg(sourcesWithChapters.join(Q(", ")), QFileInfo{config.m_chapters}.fileName());
}

void
deselectAllTracks(QVector<Merge::SourceFilePtr> const &files) {
  std::function<void(Merge::SourceFile const &)> clearFile = [&](Merge::SourceFile const &file) {
    for (auto const &track : file.m_tracks)
      setMuxThis(*track, false);
    for (auto const &attached : file.m_attachedFiles)
      setMuxThis(*attached, false);
    for (auto const &appended : file.m_appendedFiles)
      clearFile(*appended);
  };
  for (auto const &file : files)
    clearFile(*file);
}

bool
containsSource(QList<Merge::SourceFilePtr> const &files,
               boost::filesystem::path const &path) {
  return std::any_of(files.begin(), files.end(), [&path](auto const &file) {
    boost::system::error_code error;
    return boost::filesystem::equivalent(path, mtx::fs::to_path(file->m_fileName), error)
        || containsSource(file->m_appendedFiles, path)
        || containsSource(file->m_additionalParts, path);
  });
}

template<typename Work, typename Cancel>
void
launchWorker(Session &session,
             Work work,
             Cancel cancelReservation) {
  session.scanThreadStarted();
  std::thread worker;
  try {
    worker = std::thread{[&session, work = std::move(work)]() {
      at_scope_exit_c finished([&session]() { session.scanThreadFinished(); });
      work();
    }};
  } catch (...) {
    cancelReservation();
    session.scanThreadFinished();
    throw;
  }
  worker.detach();
}

DispatchResult
committedEdit(Session const &session,
              QJsonObject details,
              bool refreshExtents = false) {
  details[Q("state")] = stateObject(session, refreshExtents);
  return DispatchResult::ok(details);
}

bool
continuesMove(UndoStack const &history,
              bool continues,
              QString const &afterMove) {
  return afterMove.isEmpty() ? continues : afterMove == history.checkpoint();
}

DispatchResult
moveReply(Session const &session,
          bool moved) {
  auto state = stateObject(session);
  state[Q("moved")] = moved;
  if (moved)
    state[Q("moveCheckpoint")] = session.undo.checkpoint();
  return DispatchResult::ok(state);
}

DispatchResult
trackEditsReply(Session const &session,
                QList<TrackOutcome> const &outcomes) {
  QJsonArray applied, skipped;
  for (auto const &outcome : outcomes) {
    auto index = std::get_if<qsizetype>(&outcome.row);
    auto id = index ? attachmentId(*session.config->m_attachments.at(*index))
                    : session.idFor(std::get<Merge::Track *>(outcome.row));
    if (outcome.skippedReason.isEmpty()) {
      auto fields = outcome.applied;
      fields[Q("id")] = id;
      applied << fields;
    } else
      skipped << QJsonObject{{Q("id"), id}, {Q("reason"), outcome.skippedReason}};
  }
  return committedEdit(session, {{Q("applied"), applied}, {Q("skipped"), skipped}});
}

// Every path, or none of them. All-or-nothing so that a caller which is about to
// discard the open configuration -- merge.new -- can find out that a path is bad
// while it still has something to go back to.
std::optional<QVector<Merge::SourceFilePtr>>
identifyAll(QStringList const &paths,
            QString &error) {
  QVector<Merge::SourceFilePtr> identified;

  for (auto const &path : paths) {
    QString reason;
    auto file = identifyFile(path, reason);

    if (!file) {
      error = Q("%1: %2").arg(path).arg(reason);
      return {};
    }

    identified << file;
  }

  return identified;
}

// Files into a configuration, the way the GUI's add does: the tracks, then the
// title, then the destination -- in that order, because the destination can be
// derived from the title (merge/input.cpp:1603).
//
// One copy, called by merge.addFiles and by merge.new, so the files a session
// starts with cannot be added differently from the ones opened later. The two
// differ only at the edges: one records an undo step, the other clears the stack.
// Written out twice, they would drift the first time this sequence gained a step.
void
openFiles(Merge::MuxConfig &config,
          QVector<Merge::SourceFilePtr> const &identified) {
  addFilesAndTracks(config, identified);
  applyTitleFromFiles(config, identified);
  applyDestination(config, computeDestination(config, config.m_destination, false, DestinationEnv::defaults()));
}

// Reads exactly `count` bytes from stdin. On POSIX this uses ::read rather than
// stdio fgetc/fread: ThreadSanitizer intercepts ::read as a blocking syscall,
// whereas macOS stdio enters unintercepted __read_nocancel and defers SIGCHLD
// delivery to Qt's QProcess/forkfd until another request arrives on stdin.
bool
readExactStdin(char *dst,
               std::size_t count) {
#if defined(SYS_WINDOWS)
  return count == 0 ? true : (std::fread(dst, 1, count, stdin) == count);
#else
  std::size_t got = 0;
  while (got < count) {
    auto n = ::read(STDIN_FILENO, dst + got, count - got);
    if (n > 0) {
      got += static_cast<std::size_t>(n);
      continue;
    }
    if ((n < 0) && (errno == EINTR))
      continue;
    return false;
  }
  return true;
#endif
}

// Reads one framed message. Returns false at end of stream.
bool
readMessage(std::string &body) {
  constexpr std::size_t maximumMessage = 64 * 1024 * 1024;
  constexpr std::size_t maximumHeaderLine = 8192;
  constexpr std::size_t maximumHeaders = 64;

  std::size_t length = 0;
  auto haveLength    = false;
  std::size_t headerCount = 0;

  for (;;) {
    std::string line;
    for (;;) {
      char ch = '\0';
      if (!readExactStdin(&ch, 1))
        return false;
      if (ch == '\n')
        break;
      if (ch != '\r') {
        line += ch;
        if (line.size() > maximumHeaderLine)
          return false;
      }
    }

    if (line.empty())
      break;

    ++headerCount;
    if (headerCount > maximumHeaders)
      return false;

    auto colon = line.find(':');
    if (colon == std::string::npos)
      return false;

    auto name = line.substr(0, colon);
    auto value = line.substr(colon + 1);

    // Header names are case-insensitive, as in HTTP and therefore in LSP. A
    // client built on an HTTP library in another language may well send
    // "content-length", and refusing it looks from the outside like the server
    // hanging: the message is silently ignored and no reply ever comes.
    std::transform(name.begin(), name.end(), name.begin(),
                   [](unsigned char c) { return std::tolower(c); });

    if (name == "content-length") {
      if (haveLength)
        return false;

      auto start = value.find_first_not_of(" \t\r\n");
      if (start == std::string::npos)
        return false;
      auto end = value.find_last_not_of(" \t\r\n");
      auto digits = value.substr(start, end - start + 1);
      if (digits.empty())
        return false;

      std::size_t parsed = 0;
      for (char c : digits) {
        if ((c < '0') || (c > '9'))
          return false;
        std::size_t digit = static_cast<std::size_t>(c - '0');
        if (parsed > (maximumMessage - digit) / 10)
          return false;
        parsed = parsed * 10 + digit;
      }

      length     = parsed;
      haveLength = true;
    }
  }

  if (!haveLength)
    return false;

  if (length > maximumMessage)
    return false;

  body.assign(length, '\0');
  return readExactStdin(body.data(), length);
}

// Guards stdout. Notifications are written from scan threads while the dispatch
// thread may be writing a reply, and two interleaved payloads are two corrupt
// messages rather than one late one.
std::mutex s_outputMutex;

void
writeMessage(QJsonObject const &message,
             std::function<void()> const &beforeWrite = {}) {
  std::lock_guard<std::mutex> lock{s_outputMutex};

  auto payload = QJsonDocument{message}.toJson(QJsonDocument::Compact);
  if (beforeWrite)
    beforeWrite();

  std::fprintf(stdout, "Content-Length: %d\r\n\r\n", static_cast<int>(payload.size()));
  std::fwrite(payload.constData(), 1, payload.size(), stdout);
  std::fflush(stdout);
}

} // anonymous namespace

DispatchResult
DispatchResult::error(RpcError code,
                      QString const &message) {
  return { errorObject(code, message), true };
}

Server::Server(Session &session)
  : m_session{session}
  , m_testScanPause{qgetenv("MTXCORE_TEST_MODE").isEmpty() ? QByteArray{} : qgetenv("MTXCORE_TEST_SCAN_PAUSE")}
{
}

void
Server::notify(QString const &method,
               QJsonObject const &params,
               std::function<void()> const &beforeWrite) {
  QJsonObject message;
  message[Q("jsonrpc")] = Q("2.0");
  message[Q("method")]  = method;
  message[Q("params")]  = params;
  writeMessage(message, beforeWrite);
}

void
Server::pauseScanForTest(QByteArray const &point,
                         QString const &id) {
  if (m_testScanPause != point)
    return;

  // The test releases the worker through a file in its scratch directory.
  // This still works after core.shutdown has stopped reading RPC requests.
  auto release = Q("resume-scan");
  if (QFileInfo::exists(release))
    return;

  notify(Q("test.scanPaused"), {{Q("point"), QString::fromLatin1(point)}, {Q("file"), id}});
  using namespace std::chrono_literals;
  auto deadline = std::chrono::steady_clock::now() + 30s;
  while (!QFileInfo::exists(release) && (std::chrono::steady_clock::now() < deadline))
    std::this_thread::sleep_for(5ms);
}

namespace {

QJsonObject
describeJob(QueuedJob const &job) {
  QJsonObject object;
  object[Q("uuid")]        = job.uuid.toString(QUuid::WithoutBraces);
  object[Q("status")]      = describeStatus(job.status);
  object[Q("description")] = job.description;
  object[Q("progress")]    = static_cast<int>(job.progress);
  object[Q("exitCode")]    = job.exitCode;
  object[Q("warnings")]    = job.warnings.size();
  object[Q("errors")]      = job.errors.size();
  return object;
}

QString
describeMuxStatus(MuxOutcome::Status status) {
  return status == MuxOutcome::Status::DoneOk       ? Q("ok")
       : status == MuxOutcome::Status::DoneWarnings ? Q("warnings")
       : status == MuxOutcome::Status::Aborted      ? Q("aborted")
       :                                              Q("failed");
}

} // anonymous namespace

DispatchResult
Server::dispatch(Rpc::Request const &request) {
  QJsonObject result;

  // The worker below owns an immutable snapshot, but allowing the visible
  // configuration to change while that snapshot is being muxed is still a
  // trap: the destination and track choices on screen would no longer describe
  // the file being written. Queries, verification, progress and abort remain
  // usable; mutations and merge.save are refused so on-disk projects never
  // drift from an active mux or extraction.
  if ((m_session.muxing() || m_session.extracting()) && (Rpc::busyPolicy(request) == Rpc::BusyPolicy::RefuseWhileBusy)) {
    auto const isSave = std::holds_alternative<Rpc::Save>(request);
    return DispatchResult::error(RpcError::InvalidParams,
                                 m_session.extracting()
                                   ? (isSave ? Q("the configuration cannot be saved while an extraction is running")
                                             : Q("the configuration cannot be changed while a subtitle extraction is running"))
                                   : (isSave ? Q("the configuration cannot be saved while a mux is running")
                                             : Q("the configuration cannot be changed while a mux is running")));
  }

  if (auto const *command = std::get_if<Rpc::Hello>(&request)) {
    if (command->checkMkvmerge) {
      auto executable = Util::Settings::get().actualMkvmergeExe();
      QProcess process;
      process.start(executable, {Q("--version")});
      if (!process.waitForFinished(4000) || (process.exitStatus() != QProcess::NormalExit) || process.exitCode())
        return DispatchResult::error(RpcError::InternalError, Q("could not check mkvmerge at %1").arg(executable));

      auto const expected = Q(get_current_version().to_string());
      static auto const pattern = QRegularExpression{Q("^mkvmerge\\s+v([0-9.]+)")};
      auto const found = pattern.match(QString::fromUtf8(process.readAllStandardOutput())).captured(1);
      if (found != expected)
        return DispatchResult::error(RpcError::InternalError,
                                     Q("mkvmerge at %1 reports %2, but this core needs %3")
                                     .arg(executable, found.isEmpty() ? Q("an unrecognized version") : found, expected));
    }

    result[Q("protocol")] = PROTOCOL_VERSION;
    result[Q("version")]  = Q(get_version_info("mkvtoolnix-core"));

    // Additive features are announced, never implied by the protocol number,
    // so a partial implementation can declare what it supports and a driver
    // can skip the rest instead of failing it.
    QJsonArray capabilities;
    for (auto const &name : { "merge", "identify", "structure", "options", "jobs", "notifications", "trackEditing", "undo", "languages", "encodedTrack", "trackEditBatch", "moveOutcome", "moveCheckpoint", "coverArt", "addFilesAttachments", "extractSubtitle", "extract" })
      capabilities << Q(name);
    result[Q("capabilities")] = capabilities;

    return DispatchResult::ok(result);
  }

  if (std::holds_alternative<Rpc::Shutdown>(request)) {
    m_shutdown = true;
    return DispatchResult::ok(result);
  }

  if (auto const *command = std::get_if<Rpc::New>(&request)) {
    // Optionally with files: "start over from these". A session's opening
    // configuration is not an edit to it -- nothing preceded it to go back to --
    // and this is where a front-end says so. Without it, the files named on a
    // command line arrive through merge.addFiles like any other, and the first
    // undo of a fresh session closes the file you asked for.
    //
    // The same thing merge.open means, by the same mechanism: a starting point
    // is whatever the stack was cleared over.
    QString error;
    auto prepared = classifyOpenInputs(command->paths, true, error);
    if (!prepared)
      return DispatchResult::error(RpcError::InvalidParams, error);

    if (!prepared->chapterPath.isEmpty() && prepared->mediaPaths.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams,
                                   Q("Mark a media file too — chapters need an open project."));

    auto identified = identifyAll(prepared->mediaPaths, error);

    // Before the reset, so a mistyped path costs nothing. The configuration that
    // is open outlives a merge.new that could not be carried out, exactly as it
    // outlives a merge.open of a file that will not load.
    if (!identified)
      return DispatchResult::error(RpcError::IdentifyFailed, error);

    // The other thing no record survives: everything it names is about to go.
    m_session.undo.clear();
    m_session.reset();

    if (!identified->isEmpty())
      openFiles(*m_session.config, *identified);

    QJsonArray notices;
    if (!prepared->chapterPath.isEmpty())
      applyImportedChapters(*m_session.config, prepared->chapterPath, ChapterImport::Initial, notices);

    m_session.refreshIds();
    return DispatchResult::ok(stateObject(m_session, true, notices));
  }

  if (auto const *command = std::get_if<Rpc::Open>(&request)) {
    auto const resolved = Merge::resolvePathParts(command->path);
    auto const &path = resolved.path;

    QFileInfo openInfo{path};
    if (!openInfo.exists())
      return DispatchResult::error(RpcError::InvalidConfig, Q("cannot open %1: file does not exist").arg(path));
    if (!openInfo.isReadable())
      return DispatchResult::error(RpcError::InvalidConfig, Q("cannot open %1: file is not readable").arg(path));

    // Loaded into a temporary and only adopted on success. Resetting first
    // would mean a front-end that opens a corrupt file loses whatever it had
    // open, which is a bad trade for a mistyped path.
    Merge::MuxConfigPtr loaded;
    try {
      loaded = Merge::MuxConfig::loadSettings(path);
    } catch (Merge::InvalidSettingsX const &) {
      return DispatchResult::error(RpcError::InvalidConfig, Q("invalid settings in %1").arg(path));
    }

    if (auto error = loaded->findErrorInStructure(); !error.isEmpty())
      return DispatchResult::error(RpcError::InvalidConfig, Q("invalid settings in %1: %2").arg(path, error));

    // After the load succeeded, not before it. This is the one thing no record
    // can survive -- every object it names goes -- and clearing it first meant a
    // mistyped path cost the history of the configuration that is still open.
    // It now also means losing the files a record is holding, which are the only
    // copies of anything closed.
    m_session.undo.clear();
    m_session.reset();
    m_session.config = loaded;
    m_session.refreshIds();
    return DispatchResult::ok(stateObject(m_session, true));
  }

  if (auto const *command = std::get_if<Rpc::Save>(&request)) {
    if (command->path.trimmed().isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("path must not be empty"));
    auto const resolved = Merge::resolvePathParts(command->path);
    if (!resolved.parentResolved || resolved.fileName.isEmpty() || QFileInfo{resolved.path}.isDir())
      return DispatchResult::error(RpcError::InvalidParams, Q("saving %1 failed: invalid destination").arg(command->path));
    auto const &path = resolved.path;

    auto options = m_session.config->buildMkvmergeOptions().effectiveOptions(Util::DontEscape);
    auto inputs  = Merge::protectedInputPaths(*m_session.config, options, Merge::OutputProtectionTarget::ProjectSave);
    if (Merge::isSourcePath(path, inputs))
      return DispatchResult::error(RpcError::InvalidParams, Q("saving %1 would overwrite a source file").arg(path));

    try {
      auto scratchDir = m_session.scratchTagsDirPath();
      auto const &chaptersEdits = m_session.standaloneChaptersEdits();
      if (command->persistMetadata || !scratchDir.isEmpty()) {
        saveWithMetadata(m_session.config, path, [&path](auto const &snapshot) {
          snapshot->save(path);
        }, command->persistMetadata ? QString{} : scratchDir,
           command->persistMetadata ? chaptersEdits : QSet<QString>{});
        m_session.config->m_configFileName = path;
      } else
        m_session.config->save(path);
    } catch (std::exception const &ex) {
      return DispatchResult::error(RpcError::InternalError, Q("saving %1 failed: %2").arg(path).arg(QString::fromUtf8(ex.what())));
    }

    if (!QFileInfo{path}.isFile())
      return DispatchResult::error(RpcError::InternalError, Q("saving %1 failed: no file was written").arg(path));

    result[Q("path")] = path;
    return DispatchResult::ok(result);
  }

  if (std::holds_alternative<Rpc::State>(request))
    return DispatchResult::ok(stateObject(m_session, true));

  if (std::holds_alternative<Rpc::Measure>(request)) {
    // Per-track byte counts and bitrates, for the files that carry no
    // statistics tags. mkvmerge writes those into everything it produces; a
    // file from another muxer has none, and then the only way to know is to
    // read the file. mkvinfo already does exactly that.
    //
    // Started rather than performed: it is a pass over the whole file -- around
    // half a minute for eight gigabytes -- and a reply that took that long
    // would stall every other request behind it, since the dispatch loop reads
    // one message at a time.
    // Every level. An appended file is as unmeasured as any other and its tracks
    // are rows in the same table, but this walked only m_files, so appending a
    // file left it with no sizes for the rest of the session. It was hidden by an
    // accident: un-appending used to close the file and open it again, and the
    // opening asked for a scan. Moving the file instead took the accident away.
    QList<Merge::SourceFilePtr> files;
    std::function<void(Merge::SourceFilePtr const &)> collect = [&files, &collect](Merge::SourceFilePtr const &file) {
      if (!file)
        return;

      files << file;

      for (auto const &appended : file->m_appendedFiles)
        collect(appended);
    };

    for (auto const &file : m_session.config->m_files)
      collect(file);

    QJsonArray started;

    for (auto const &file : files) {
      if (!file)
        continue;

      if (file->m_type != mtx::file_type_e::matroska || file->m_tracks.isEmpty())
        continue;

      // Nothing to learn from a file that already says. mkvmerge writes
      // statistics tags into everything it produces, so its own output is the
      // common case, and reading five gigabytes to arrive at a number already
      // in the header is the one thing this must not do.
      auto states_its_sizes = std::all_of(file->m_tracks.begin(), file->m_tracks.end(), [](auto const &track) {
           return !track->isRegular() || track->m_properties.contains(Q("tag_number_of_bytes"));
         });

      auto extent = measureExtent(file->m_fileName);
      if (states_its_sizes || !extent.exists || extent.isIncomplete())
        continue;

      auto id   = m_session.idFor(file.get());
      auto path = file->m_fileName;

      auto generation = m_session.beginMeasuring(id);
      if (!generation)
        continue;

      launchWorker(m_session, [this, id, path, scan = *generation]() {
        // In this process, quietly. It used to run mkvinfo --track-info and
        // regex its output: a third of a gigabyte of prose rendered for a large
        // file in order to state a few hundred integers at the end of it, and
        // the integers were all we ever wanted. The walk is the same walk --
        // every element visited, every block counted -- with the writing
        // switched off, so there is no second implementation of "how big is
        // this track" to drift.
        // One walk at a time, and never on the dispatch thread.
        //
        // kax_info_c and the libebml/libmatroska code under it were written for
        // a program that reads one file and exits: element names live in a
        // static map filled lazily by whoever asks first, and quiet mode gates
        // the writing rather than the formatting, so the walk still builds the
        // strings it discards. Four concurrent scans killed the core -- SIGSEGV
        // one run, SIGABRT the next, which is a race rather than a bug in one
        // place.
        //
        // A subprocess used to give this isolation for free; in this process it
        // has to be arranged. Serialising costs little: measuring is bound by
        // the disk, and four parallel reads of four gigabyte files thrash more
        // than they gain.
        auto scanning = m_session.lockForScanning();

        // Shutdown may have begun while this thread was queued behind another
        // file's walk. Do not turn a request to stop into the start of the next
        // scan in line.
        if (m_session.stoppingScans()) {
          m_session.finishMeasuring(id, scan);
          return;
        }

        mtx::kax_info_c info;
        if (!m_session.scanningWith(&info, id, scan)) {
          auto finish = m_session.finishMeasuring(id, scan);
          scanning.unlock();
          if (finish == Session::ScanFinish::Closed)
            notify(Q("merge.measured"), QJsonObject{
              { Q("file"),   id },
              { Q("tracks"), QJsonObject{} },
              { Q("error"),  Q("the file was closed") },
            });

          return;
        }
        at_scope_exit_c forget([this, id, scan]() { m_session.scanningWith(nullptr, id, scan); });

        info.set_quiet(true);
        info.set_show_track_info(true);
        // Both, because --track-info is both: the option sets show_track_info
        // *and* continue_at_cluster (info_cli_parser.cpp:99), and without the
        // second the walk stops at the first cluster and reports nothing in no
        // time at all -- a success with an empty answer, which is the worst
        // shape a bug can take.
        info.set_continue_at_cluster(true);

        QHash<uint64_t, Session::Measurement> measured;
        QString failure;
        auto completed = false;

        // Nothing escapes a detached thread. An exception leaving one calls
        // std::terminate, which takes the whole core with it -- and a damaged
        // file is exactly the input most likely to throw. The subprocess
        // absorbed that too.
        try {
          if (info.open_and_process_file(path.toStdString()) != mtx::kax_info_c::result_e::succeeded)
            failure = Q("the file could not be read");
          else {
            for (auto const &[number, statistics] : info.track_statistics())
              measured[number] = Session::Measurement{ statistics.size, statistics.bitrate(), statistics.num_blocks };
            completed = true;
          }
        } catch (std::exception const &ex) {
          failure = Q("the file could not be read: %1").arg(Q(ex.what()));
        } catch (...) {
          failure = Q("the file could not be read");
        }

        // Closing the file and publishing the completed scan compete for the
        // same lock. A cancelled scan must not leave cached or partial results.
        if (completed)
          pauseScanForTest("before-commit", id);
        auto finish = m_session.finishMeasuring(id, scan, completed ? &measured : nullptr);
        if (finish == Session::ScanFinish::Superseded)
          return;
        auto closed = finish == Session::ScanFinish::Closed;
        if (closed)
          failure = Q("the file was closed");
        if (closed || !completed)
          measured.clear();

        QJsonObject tracks;
        for (auto it = measured.constBegin(); it != measured.constEnd(); ++it)
          tracks[QString::number(it.key())] = QJsonObject{
            { Q("bytes"),   static_cast<qint64>(it->bytes) },
            { Q("bitrate"), static_cast<qint64>(it->bitrate) },
            { Q("blocks"),  static_cast<qint64>(it->blocks) },
          };

        // Sent whether it worked or not. A front-end showing that a scan is
        // running has to be told it stopped, and silence on failure leaves it
        // showing that forever.
        QJsonObject params;
        params[Q("file")]   = id;
        params[Q("tracks")] = tracks;
        if (!failure.isEmpty())
          params[Q("error")] = failure;
        m_session.scanningWith(nullptr, id, scan);
        scanning.unlock();
        pauseScanForTest("before-notify", id);
        notify(Q("merge.measured"), params);
      }, [this, &id, scan = *generation]() { m_session.finishMeasuring(id, scan); });
      started.push_back(id);
    }

    QJsonObject measurementResult;
    measurementResult[Q("started")] = started;
    return DispatchResult::ok(measurementResult);
  }

  if (std::holds_alternative<Rpc::BuildOptions>(request)) {
    // DontEscape, because a front-end receives an argv array and spawns
    // mkvmerge directly.
    //
    // Note what this argument does and does not control.
    // CommandLineOptions::effectiveOptions() never shell-quotes anything --
    // that happens in formatted(), which is what the GUI's "show command line"
    // dialog uses. Here the mode only selects path separator handling:
    // DontEscape gives QDir::toNativeSeparators(), EscapeShellUnix forces
    // forward slashes. Native separators are what exec() wants, so DontEscape
    // is right; but on a platform whose native separator is already "/" the
    // two are indistinguishable, and a test here cannot tell them apart.
    QJsonArray options;
    for (auto const &option : m_session.config->buildMkvmergeOptions().effectiveOptions(Util::DontEscape))
      options << option;
    result[Q("options")] = options;
    return DispatchResult::ok(result);
  }

  if (auto const *command = std::get_if<Rpc::Identify>(&request)) {
    // Identify without adding. A front-end offering a file picker wants to
    // show what a file contains before committing to it, and merge.addFiles
    // is a one-way door -- it applies the defaults engine, sorts by type and
    // recomputes the destination.
    //
    // Deliberately not identify.fromJson, which the plan sketched as a
    // hermetic door for the corpus. Reaching that would mean moving
    // FileIdentifierPrivate into a _p.h so a subclass could inject canned
    // output, and that is an upstream-owned file. The corpus already gets
    // hermetic identification by putting a fake mkvmerge on PATH, with no
    // patch at all, so the door would buy a second route to a property we
    // already have at a price we have been avoiding paying.
    auto const path = Merge::resolvePathPreservingLeaf(command->path);

    QString error;
    auto file = identifyFile(path, error);
    if (!file)
      return DispatchResult::error(RpcError::IdentifyFailed, Q("%1: %2").arg(path).arg(error));

    // Described from the file itself rather than through the session, since
    // nothing here is added to it and so nothing has an id.
    result[Q("fileName")]    = file->m_fileName;
    result[Q("container")]   = file->container();
    result[Q("containerId")] = Q(mtx::file_type_t::get_name(file->m_type).get_untranslated());

    QJsonArray tracks;
    for (auto const &track : file->m_tracks) {
      QJsonObject object;
      object[Q("type")]     = nameForType(track->m_type);
      object[Q("codec")]    = track->m_codec;
      object[Q("language")] = Q(track->m_language.format());
      object[Q("name")]     = track->m_name;
      object[Q("copy")]     = track->m_muxThis;
      tracks << object;
    }
    result[Q("tracks")] = tracks;
    return DispatchResult::ok(result);
  }

  if (auto const *command = std::get_if<Rpc::AddFiles>(&request)) {
    // Recorded rather than clearing the stack. A record owns the files it names,
    // so the ones this adds stay alive when an undo takes them out again -- which
    // is what lets a redo put back the same objects, with the ids and the ticks
    // they had, instead of reading them off the disk a second time.
    auto before = Snapshot::of(*m_session.config);
    QString error;
    auto prepared = classifyOpenInputs(command->paths, command->select, error);
    if (!prepared)
      return DispatchResult::error(RpcError::InvalidParams, error);

    if (!prepared->chapterPath.isEmpty()) {
      if (m_session.config->m_files.isEmpty() && prepared->mediaPaths.isEmpty())
        return DispatchResult::error(RpcError::InvalidParams,
                                     Q("Mark a media file too — chapters need an open project."));
      if (hasCompetingChaptersOption(*m_session.config))
        return DispatchResult::error(RpcError::InvalidParams,
                                     Q("Active additional options already pass --chapters; clear it before importing a chapters file."));
    }

    QList<Merge::AttachmentPtr> additions;
    if (!command->attachments.isEmpty()) {
      if (effectiveWebmMode(*m_session.config))
        return DispatchResult::error(RpcError::InvalidParams, Q("WebM does not support attachments"));

      for (auto const &rawAttachmentPath : command->attachments) {
        auto const resolvedPath = Merge::resolvePathPreservingLeaf(rawAttachmentPath);
        QFileInfo info{resolvedPath};
        if (!info.isFile() || !info.isReadable() || (info.size() <= 0))
          return DispatchResult::error(RpcError::InvalidParams, Q("Cannot attach %1").arg(rawAttachmentPath));
        auto prep = prepareAttachment(*m_session.config, resolvedPath, true);
        if (!prep.attachment)
          return DispatchResult::error(RpcError::InvalidParams, Q("Attachment %1 exceeds the Matroska size limit").arg(rawAttachmentPath));
        additions << prep.attachment;
      }
    }

    auto identified = identifyAll(prepared->mediaPaths, error);

    if (!identified)
      return DispatchResult::error(RpcError::IdentifyFailed, error);

    if (identified->isEmpty() && additions.isEmpty() && !prepared->chapterPath.isEmpty()
        && !m_session.config->m_chapters.trimmed().isEmpty()
        && sameMetadataPath(m_session.config->m_chapters, prepared->chapterPath)) {
      auto state = stateObject(m_session, true);
      state[Q("notices")] = QJsonArray{Q("%1 is already active").arg(QFileInfo{prepared->chapterPath}.fileName())};
      return DispatchResult::ok(state);
    }

    if (!identified->isEmpty()) {
      openFiles(*m_session.config, *identified);
      if (!command->select) {
        deselectAllTracks(*identified);
        refreshDestination(*m_session.config);
      }
    }

    if (!additions.isEmpty())
      m_session.config->m_attachments << additions;

    QJsonArray notices;
    if (!prepared->chapterPath.isEmpty())
      applyImportedChapters(*m_session.config, prepared->chapterPath, ChapterImport::Undoable, notices);
    else
      noteAddedEmbeddedChapters(*m_session.config, *identified, notices);

    auto label = !prepared->chapterPath.isEmpty() && identified->isEmpty() && additions.isEmpty() ? Q("opening chapters")
               : !prepared->chapterPath.isEmpty()                                                   ? Q("opening files and chapters")
               : !additions.isEmpty()                                                               ? Q("opening files and attachments")
               : identified->size() > 1                                                             ? Q("opening files")
               :                                                                                      Q("opening a file");
    m_session.recordUndo(label, before, *m_session.config);
    m_session.refreshIds();
    return DispatchResult::ok(stateObject(m_session, true, notices));
  }

  if (auto const *command = std::get_if<Rpc::InstallEncodedTrack>(&request)) {
    auto &config = *m_session.config;
    auto original = m_session.track(command->track);
    if (!original)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(command->track));

    if (!original->isAudio() || original->isAppended() || !original->m_appendedTracks.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("the source must be a standalone audio track"));

    if (!original->m_file || !original->m_file->m_additionalParts.isEmpty() || original->m_file->m_isPlaylist)
      return DispatchResult::error(RpcError::InvalidParams, Q("multi-part and playlist sources cannot be re-encoded in place"));

    if (!original->m_timestamps.trimmed().isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("tracks with a custom timestamps file cannot be re-encoded in place"));

    // Replacing a truncated or sparse file turns an unfinished source into a
    // shorter valid audio file that passes mux-time completeness checks.
    // Wait for the download; missing sources are still handled when reading tags/identifying.
    auto const extent = measureExtent(original->m_file->m_fileName);
    if (extent.isIncomplete())
      return DispatchResult::error(RpcError::InvalidParams,
                                   describeIncompleteInput(original->m_file->m_fileName, extent)
                                     + Q(" ")
                                     + QY("Wait for the download to finish before re-encoding in place."));

    if (extent.exists && (original->m_file->m_type == mtx::file_type_e::matroska)) {
      QString bindingError;
      if (!verifyMatroskaTrackBinding(original->m_file->m_fileName,
                                      original->m_id,
                                      original->m_type,
                                      original->m_properties.value(Q("codec_id")).toString(),
                                      original->m_properties.value(Q("uid")).toULongLong(),
                                      bindingError))
        return DispatchResult::error(RpcError::InvalidParams, bindingError);
    }

    if (containsSource(config.m_files, mtx::fs::to_path(command->path)))
      return DispatchResult::error(RpcError::InvalidParams, Q("the encoded file is already open in the project"));

    QString error;
    auto identified = identifyAll({command->path}, error);
    if (!identified)
      return DispatchResult::error(RpcError::IdentifyFailed, error);

    Merge::Track *replacement{};
    for (auto const &track : identified->front()->m_tracks) {
      if (!track->isRegular())
        continue;
      if (!track->isAudio() || replacement)
        return DispatchResult::error(RpcError::InvalidParams, Q("the encoded file must contain one audio stream"));
      replacement = track.get();
    }
    if (!replacement)
      return DispatchResult::error(RpcError::InvalidParams, Q("the encoded file must contain one audio stream"));

    auto findTrackTagsRow = [](Merge::Track const &owner) -> Merge::Track * {
      if (!owner.m_file)
        return nullptr;
      for (auto const &candidate : owner.m_file->m_tracks)
        if (candidate->isTags() && (candidate->m_id == owner.m_id))
          return candidate.get();
      return nullptr;
    };
    auto *origTags = findTrackTagsRow(*original);

    // Export checked authored Matroska track tags before mutating `config`, so a
    // failed read leaves the original selection intact and the completed encode usable.
    QString exportedTagsPath;
    if (origTags
        && metadataReplacementPath(*origTags).isEmpty()
        && origTags->m_muxThis
        && original->m_tags.isEmpty()
        && original->m_file
        && (original->m_file->m_type == mtx::file_type_e::matroska)) {
      auto uid         = optionalUIntProperty(*original, Q("uid"));
      auto trackNumber = optionalUIntProperty(*original, Q("number"));
      if (!uid && !trackNumber)
        return DispatchResult::error(RpcError::IdentifyFailed,
                                     Q("could not resolve source track UID to preserve selected track tags"));

      QString scratchError;
      auto scratchDir = m_session.ensureScratchTagsDir(scratchError);
      if (scratchDir.isEmpty())
        return DispatchResult::error(RpcError::InternalError, scratchError);

      QString tagError;
      TagExportStatus tagStatus = TagExportStatus::Error;
      auto leaf = Q("encoded-tags-%1-%2").arg(original->m_id).arg(m_session.nextTagExportId());
      auto written = writeTagsXml(original->m_file->m_fileName, uid, scratchDir, leaf, tagError, &tagStatus, trackNumber);
      if (tagStatus == TagExportStatus::Error)
        return DispatchResult::error(RpcError::IdentifyFailed,
                                     Q("could not preserve selected track tags from %1: %2").arg(original->m_file->m_fileName, tagError));
      if (written)
        exportedTagsPath = written->path;
    }

    auto before = Snapshot::of(config);
    openFiles(config, *identified);
    auto const sourceIndex = config.m_tracks.indexOf(replacement);
    auto const originalIndex = config.m_tracks.indexOf(original);
    config.m_tracks.move(sourceIndex, originalIndex + (sourceIndex > originalIndex ? 1 : 0));

    // Carry the user's track metadata and timing edits over to the newly
    // encoded track while keeping its own *WasSet / m_nameWasPresent container
    // baselines so mkvmerge emits any overrides that differ from the encoded file.
    replacement->m_name                 = original->m_name;
    replacement->m_language             = original->m_language;
    replacement->m_defaultTrackFlag     = original->m_defaultTrackFlag;
    replacement->m_forcedTrackFlag      = original->m_forcedTrackFlag;
    replacement->m_trackEnabledFlag     = original->m_trackEnabledFlag;
    replacement->m_hearingImpairedFlag  = original->m_hearingImpairedFlag;
    replacement->m_visualImpairedFlag   = original->m_visualImpairedFlag;
    replacement->m_textDescriptionsFlag = original->m_textDescriptionsFlag;
    replacement->m_originalFlag         = original->m_originalFlag;
    replacement->m_commentaryFlag       = original->m_commentaryFlag;
    replacement->m_compression          = original->m_compression;
    replacement->m_cues                 = original->m_cues;
    replacement->m_audioEmphasis        = original->m_audioEmphasis;
    replacement->m_delay                = original->m_delay;
    if (auto origStart = effectiveMatroskaStartNs(*original), replStart = effectiveMatroskaStartNs(*replacement);
        origStart && replStart)
      replacement->m_delay = composeDelayWithResidualOffset(original->m_delay, original->m_stretchBy, *origStart - *replStart);
    replacement->m_stretchBy            = original->m_stretchBy;
    // Custom timestamps are refused upfront above.
    replacement->m_timestamps.clear();
    replacement->m_tags                 = original->m_tags;
    replacement->m_additionalOptions    = original->m_additionalOptions;

    auto *replTags = findTrackTagsRow(*replacement);
    if (origTags) {
      if (!metadataReplacementPath(*origTags).isEmpty()) {
        if (replTags) {
          replTags->m_tags = origTags->m_tags;
          setMuxThis(*replTags, false);
        }
        if (sameMetadataPath(original->m_tags, origTags->m_tags))
          original->m_tags.clear();
      } else {
        if (!exportedTagsPath.isEmpty()) {
          replacement->m_tags = exportedTagsPath;
          if (replTags) {
            replTags->m_tags = exportedTagsPath;
            setMuxThis(*replTags, false);
          }
        } else if (replTags)
          setMuxThis(*replTags, origTags->m_muxThis);
        setMuxThis(*origTags, false);
      }
    } else if (!original->m_tags.isEmpty()) {
      if (replTags) {
        replTags->m_tags = original->m_tags;
        setMuxThis(*replTags, false);
      }
      original->m_tags.clear();
    }

    setMuxThis(*original, false);
    setMuxThis(*replacement, true);
    refreshDestination(config);
    m_session.recordUndo(Q("adding an encoded track"), before, config);

    m_session.refreshIds();
    result[Q("track")] = m_session.idFor(replacement);
    return committedEdit(m_session, result, true);
  }

  if (auto const *command = std::get_if<Rpc::AppendFiles>(&request)) {
    auto before = Snapshot::of(*m_session.config);
    // The other half of adding. mkvmerge concatenates an appended file onto the
    // one it is appended to instead of muxing them side by side, which is what
    // people reach for when a recording is split across several files.
    auto const &targetId = command->target;
    auto target = m_session.file(targetId);
    if (!target)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(targetId));

    if (target->isAdditionalPart())
      return DispatchResult::error(RpcError::InvalidParams,
                                   Q("%1 is an additional part and cannot be appended to").arg(targetId));

    if (auto const *open = std::get_if<Rpc::AppendFiles::OpenFiles>(&command->sources)) {
      QList<Merge::SourceFile *> files;

      for (auto const &id : open->files) {
        auto file = m_session.file(id);
        if (!file)
          return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(id));

        if (file->isAdditionalPart())
          return DispatchResult::error(RpcError::InvalidParams,
                                       Q("%1 is an additional part and cannot be appended").arg(id));

        // Only one level of appending exists, so a file with files appended to it
        // has nowhere to put them if it becomes appended itself. Refused here
        // rather than silently dropping them -- which is what closing it and
        // opening it again used to do, since removing a file removes everything
        // appended to it.
        if (!file->m_appendedFiles.isEmpty())
          return DispatchResult::error(RpcError::InvalidParams,
                                       Q("%1 has files appended to it and cannot itself be appended").arg(id));

        if (file == target)
          return DispatchResult::error(RpcError::InvalidParams, Q("%1 cannot be appended to itself").arg(id));

        // The target would go with it, and the append would have nothing left to
        // attach to.
        if (target->m_appendedTo == file)
          return DispatchResult::error(RpcError::InvalidParams,
                                       Q("%1 cannot be appended to a file appended to it").arg(id));

        files << file;
      }


      QSet<Merge::SourceFile const *> moving{ files.begin(), files.end() };
      auto hasRemainingRegularTrack = std::any_of(m_session.config->m_tracks.begin(), m_session.config->m_tracks.end(),
                                                  [&moving](auto const *track) {
                                                    return track->isRegular() && !moving.contains(track->m_file);
                                                  });
      if (!hasRemainingRegularTrack)
        return DispatchResult::error(RpcError::InvalidParams, Q("there are no regular tracks to append to"));

      appendOpenFiles(*m_session.config, target, files);

      // The suffix follows what is going in, as it does after every other change
      // to what is selected -- and this is one: an appended track takes the
      // selection of the track it joins, so appending the only video onto a file
      // whose video is excluded leaves an audio file, which mkvtoolnix calls
      // `.mka`.
      applyDestination(*m_session.config,
                       computeDestination(*m_session.config, m_session.config->m_destination, false,
                                          DestinationEnv::defaults()));

      // One call, so one step, and no `continues` for a front-end to remember.
      // This used to be a close and an open, which was two steps unless the
      // caller folded them, and cost the files their ids on the way through.
      m_session.recordUndo(Q("appending"), before, *m_session.config);
      m_session.refreshIds();
      return DispatchResult::ok(stateObject(m_session, true));
    }

    auto hasRegularTrack = std::any_of(m_session.config->m_tracks.begin(), m_session.config->m_tracks.end(),
                                       [](auto const *track) { return track->isRegular(); });
    if (!hasRegularTrack)
      return DispatchResult::error(RpcError::InvalidParams, Q("there are no regular tracks to append to"));

    QStringList resolvedPaths;
    for (auto const &rawPath : std::get<Rpc::AppendFiles::Paths>(command->sources).paths)
      resolvedPaths << Merge::resolvePathPreservingLeaf(rawPath);
    QString error;
    auto identified = identifyAll(resolvedPaths, error);

    if (!identified)
      return DispatchResult::error(RpcError::IdentifyFailed, error);

    appendFilesTo(*m_session.config, target, *identified);
    applyTitleFromFiles(*m_session.config, *identified);
    applyDestination(*m_session.config,
                     computeDestination(*m_session.config, m_session.config->m_destination, false,
                                        DestinationEnv::defaults()));

    // `continues` still, for a front-end that appends several files as one
    // gesture. It is no longer what makes un-appending one step -- that has its
    // own method now -- but a drag that drops four files is still one thing to
    // take back.
    m_session.recordUndo(Q("appending"), before, *m_session.config, command->continues);
    m_session.refreshIds();
    return DispatchResult::ok(stateObject(m_session, true));
  }

  if (auto const *command = std::get_if<Rpc::ChaptersOf>(&request)) {
    // Identification says how many chapters a file has, which is all the merge
    // side ever needed: mkvmerge either copies them or does not. Editing them
    // needs the chapters themselves, and the only way to have them is to open
    // the file -- so this does what mkvextract does, with the same writer.
    auto const &id = command->file;

    auto file = m_session.file(id);
    if (!file)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(id));

    if (file->m_type != mtx::file_type_e::matroska)
      return DispatchResult::error(RpcError::IdentifyFailed, Q("editing embedded chapters is only supported for Matroska files"));

    QString error;
    auto chapters = readChapters(file->m_fileName, error);

    if (!chapters)
      return DispatchResult::error(RpcError::IdentifyFailed, error);

    // Every chapter, flattened but not filtered, with what each one is beside
    // it. A flat list cannot hold nesting, a second edition, a hidden chapter or
    // a second name -- so these say which of those a chapter has, and a
    // front-end can present all of them as editable and record what saving would
    // cost. mkvextract's own writer drops them instead: measured on a nested
    // file, one chapter out of three.
    //
    // Facts, not sentences. What to *say* about a nested chapter belongs to
    // whoever is saying it.
    QJsonArray listed;
    for (auto const &chapter : chapters->chapters) {
      QJsonObject object;
      object[Q("at")]      = chapter.at;
      object[Q("name")]    = chapter.name;
      object[Q("edition")] = static_cast<int>(chapter.edition);

      // Left out when they say nothing, which keeps the common chapter -- one
      // name, top level, visible -- a three-field object rather than a form with
      // most of it empty.
      if (!chapter.nestedUnder.isEmpty())
        object[Q("nestedUnder")] = chapter.nestedUnder;
      if (chapter.hidden)
        object[Q("hidden")] = true;
      if (chapter.disabled)
        object[Q("disabled")] = true;

      if (!chapter.alsoCalled.isEmpty()) {
        QJsonArray names;
        for (auto const &named : chapter.alsoCalled)
          names << QJsonObject{ { Q("language"), named.language }, { Q("name"), named.name } };
        object[Q("alsoCalled")] = names;
      }

      listed << object;
    }

    result[Q("chapters")] = listed;
    result[Q("editions")] = static_cast<int>(chapters->editions);
    return DispatchResult::ok(result);
  }

  if (std::holds_alternative<Rpc::CoverArtContext>(request)) {
    if (effectiveWebmMode(*m_session.config))
      return DispatchResult::error(RpcError::InvalidParams, Q("Cover art requires a Matroska project"));
    return DispatchResult::ok(coverArtContext(m_session));
  }

  if (auto const *command = std::get_if<Rpc::AddAttachments>(&request)) {
    if (effectiveWebmMode(*m_session.config))
      return DispatchResult::error(RpcError::InvalidParams, Q("WebM does not support attachments"));
    QList<Merge::AttachmentPtr> additions;
    for (auto const &rawAttachmentPath : command->paths) {
      auto const resolvedPath = Merge::resolvePathPreservingLeaf(rawAttachmentPath);
      QFileInfo info{resolvedPath};
      if (!info.isFile() || !info.isReadable() || (info.size() <= 0))
        return DispatchResult::error(RpcError::InvalidParams, Q("Cannot attach %1").arg(rawAttachmentPath));
      auto result = prepareAttachment(*m_session.config, resolvedPath, true);
      if (!result.attachment)
        return DispatchResult::error(RpcError::InvalidParams, Q("Attachment %1 exceeds the Matroska size limit").arg(rawAttachmentPath));
      additions << result.attachment;
    }
    auto before = Snapshot::of(*m_session.config);
    m_session.config->m_attachments << additions;
    m_session.recordUndo(Q("adding attachments"), before, *m_session.config);
    return DispatchResult::ok(stateObject(m_session));
  }

  if (auto const *command = std::get_if<Rpc::RemoveAttachments>(&request)) {
    QSet<QString> wanted;
    for (auto const &id : command->attachments) {
      auto found = std::any_of(m_session.config->m_attachments.cbegin(), m_session.config->m_attachments.cend(),
                               [&](auto const &attachment) { return attachmentId(*attachment) == id; });
      if (!found)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such attachment: %1").arg(id));
      wanted.insert(id);
    }

    auto before = Snapshot::of(*m_session.config);
    auto &attachments = m_session.config->m_attachments;
    attachments.erase(std::remove_if(attachments.begin(), attachments.end(),
                                     [&](auto const &attachment) { return wanted.contains(attachmentId(*attachment)); }),
                      attachments.end());

    m_session.recordUndo(wanted.size() > 1 ? Q("removing attachments") : Q("removing an attachment"),
                          before, *m_session.config, command->continues);
    return DispatchResult::ok(stateObject(m_session));
  }

  if (auto const *command = std::get_if<Rpc::PreviewCoverArt>(&request)) {
    QString error;
    auto preview = coverArtPlan(m_session, command->choices, nullptr, error);
    return preview ? DispatchResult::ok(*preview) : DispatchResult::error(RpcError::InvalidParams, error);
  }

  if (auto const *command = std::get_if<Rpc::ApplyCoverArt>(&request)) {
    QString error;
    if (coverArtPlan(m_session, command->choices, &command->preview, error))
      return DispatchResult::ok(stateObject(m_session));
    return DispatchResult::error(RpcError::InvalidParams, error);
  }

  if (auto const *command = std::get_if<Rpc::ViewAttachment>(&request)) {
    auto const &id = command->track;
    auto respond = [](std::optional<Viewable> const &viewable, QString const &error) {
      if (!viewable)
        return DispatchResult::error(RpcError::IdentifyFailed, error);
      return DispatchResult::ok(QJsonObject{{Q("path"), viewable->path}, {Q("kind"), viewable->kind},
                                           {Q("bytes"), static_cast<double>(viewable->bytes)}});
    };
    auto viewSmall = [&](QString const &data) {
      QString error;
      auto viewable = viewAttachmentData(QByteArray::fromBase64(data.toLatin1()), command->into, error);
      return respond(viewable, error);
    };
    if (id.startsWith(Q("small-cover-"))) {
      auto parent = m_session.track(id.mid(QStringLiteral("small-cover-").size()));
      if (parent && parent->isAttachment() && !parent->m_smallCoverData.isEmpty())
        return viewSmall(parent->m_smallCoverData);
    }
    for (auto const &attachment : m_session.config->m_attachments) {
      auto parent = attachmentId(*attachment);
      if ((id == smallAttachmentId(parent)) && !attachment->m_smallCoverData.isEmpty())
        return viewSmall(attachment->m_smallCoverData);
      if (id == parent) {
        QString error;
        auto viewable = viewAttachmentFile(attachment->m_fileName, command->into, error);
        return respond(viewable, error);
      }
    }

    // An attachment's bytes are only in the file, so looking at one means
    // reading it out -- the same shape as merge.chaptersOf. What comes back is a
    // path a front-end can hand to the desktop.
    //
    // The name and the extension are ours, not the file's, and the type is
    // sniffed rather than believed. See mkvtoolnix-core/attachments.h: on every
    // desktop the handler is chosen by the extension, so writing the extension
    // ourselves is the only thing that makes the allowlist mean anything.
    auto const &into = command->into;

    auto track = m_session.track(id);
    if (!track)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));

    if (!track->isAttachment())
      return DispatchResult::error(RpcError::InvalidParams, Q("%1 is not an attachment").arg(id));

    auto file = track->m_file;
    if (!file)
      return DispatchResult::error(RpcError::UnknownObject, Q("%1 belongs to no file").arg(id));

    QString error;
    auto viewable = extractEmbeddedAttachment(*track, into, Q("attachment-row-%1").arg(id), error);

    return respond(viewable, error);
  }

  if (auto const *command = std::get_if<Rpc::EditTags>(&request)) {
    // Read the selected tags from the source and write a document the frontend can edit.
    auto const &id = command->track;

    auto const &into = command->into;

    auto row = m_session.track(id);
    if (!row)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));

    auto global = row->isType(Merge::TrackType::GlobalTags);
    if (!global && !row->isType(Merge::TrackType::Tags))
      return DispatchResult::error(RpcError::InvalidParams, Q("%1 is not a tags row").arg(id));

    auto file = row->m_file;
    if (!file)
      return DispatchResult::error(RpcError::UnknownObject, Q("%1 belongs to no file").arg(id));

    auto leaf = global ? Q("tags-global-%1").arg(id) : Q("tags-%1").arg(id);

    QString error;
    std::optional<Tagged> written;

    if (file->m_type != mtx::file_type_e::matroska) {
      written = writeSimpleTagsXml(row->m_simpleTags, into, leaf, error);
    } else {
      // A tags row is identified by the *track id* it belongs to, and a tag targets
      // that track's KaxTrackUID. Both come from identification, so the mapping is a
      // lookup among the file's own tracks rather than a second read of the file.
      //
      // Nothing for the global row: those tags are the ones no track claims.
      std::optional<uint64_t> uid;
      std::optional<uint64_t> trackNumber;
      auto foundTrack = false;

      if (!global) {
        for (auto const &track : file->m_tracks)
          if (track->isRegular() && (track->m_id == row->m_id)) {
            foundTrack  = true;
            uid         = optionalUIntProperty(*track, Q("uid"));
            trackNumber = optionalUIntProperty(*track, Q("number"));
            break;
          }

        if (!foundTrack || (!uid && !trackNumber))
          return DispatchResult::error(RpcError::UnknownObject,
                                       Q("%1 names tags for a track that is not in the file").arg(id));
      }

      written = writeTagsXml(file->m_fileName, uid, into, leaf, error, nullptr, trackNumber);
    }

    if (!written)
      return DispatchResult::error(RpcError::IdentifyFailed, error);

    result[Q("path")] = written->path;
    return DispatchResult::ok(result);
  }

  if (auto const *command = std::get_if<Rpc::UnappendFiles>(&request)) {
    auto before = Snapshot::of(*m_session.config);

    // The one operation the Qt GUI has no counterpart for, and the reason it is
    // here: without it a front-end has to close the file and open it again, which
    // reads it off the disk a second time and gives back a different object --
    // new ids, the selections a newly added file gets, nothing left of what a
    // scan measured. This moves it, so none of that is lost.
    auto const &ids = command->files;

    QList<Merge::SourceFile *> files;

    for (auto const &id : ids) {
      auto file = m_session.file(id);
      if (!file)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(id));

      // Nothing to un-append from. A no-op that answered ok would let a
      // front-end's bookkeeping be wrong for a whole session without a word.
      if (!file->isAppended())
        return DispatchResult::error(RpcError::InvalidParams, Q("%1 is not appended to anything").arg(id));

      files << file;
    }

    unappendFiles(*m_session.config, files);

    // Nothing this does changes a selection, so this normally decides nothing.
    // Asked anyway, because the alternative is a reader working out whether it
    // could have -- and the answer would change the day appending stops copying
    // the parent's selection.
    applyDestination(*m_session.config,
                     computeDestination(*m_session.config, m_session.config->m_destination, false,
                                        DestinationEnv::defaults()));

    m_session.recordUndo(files.size() > 1 ? Q("un-appending files") : Q("un-appending"), before, *m_session.config);
    m_session.refreshIds();
    return DispatchResult::ok(stateObject(m_session, true));
  }

  if (auto const *command = std::get_if<Rpc::RemoveFiles>(&request)) {
    auto before = Snapshot::of(*m_session.config);
    auto const &ids = command->files;

    QVector<Merge::SourceFile *> files;

    for (auto const &id : ids) {
      auto file = m_session.file(id);
      if (!file)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(id));
      files << file;
    }

    removeFiles(*m_session.config, files);

    if (m_session.config->m_files.isEmpty()) {
      auto const &settings = Util::Settings::get();
      if (settings.m_autoClearFileTitle)
        m_session.config->m_title.clear();
      if (settings.m_autoClearOutputFileName) {
        m_session.config->m_destination.clear();
        m_session.config->m_destinationAuto.clear();
        m_session.config->m_destinationUniquenessSuffix.clear();
      }
    } else
      refreshDestination(*m_session.config);

    // The record owns what left, so the objects are still there -- closed, not
    // destroyed -- and an undo puts back the file that was closed rather than a
    // fresh reading of the same path. Its id, its ticks and what a scan learned
    // about it all come back with it.
    m_session.recordUndo(files.size() > 1 ? Q("closing files") : Q("closing a file"), before, *m_session.config,
                          command->continues);
    m_session.refreshIds();
    return DispatchResult::ok(stateObject(m_session, true));
  }

  if (auto const *command = std::get_if<Rpc::ReplaceMetadata>(&request)) {
    auto const &id = command->track;
    auto const path = command->path.isEmpty() ? QString{} : Merge::resolvePathPreservingLeaf(command->path);

    if (id == Q("chapters")) {
      if (!hasStandaloneChapters(*m_session.config))
        return DispatchResult::error(RpcError::UnknownObject, Q("no standalone chapters row"));

      if (path.isEmpty()) {
        auto before = Snapshot::of(*m_session.config);
        m_session.config->m_chapters.clear();
        m_session.recordUndo(Q("removing chapters"), before, *m_session.config);
        return DispatchResult::ok(stateObject(m_session));
      }

      if (auto checked = validateChaptersFile(path); !checked.ok)
        return DispatchResult::error(RpcError::InvalidParams, checked.error);

      auto before = Snapshot::of(*m_session.config);
      m_session.config->m_chapters = path;
      m_session.markStandaloneChaptersEdit(path);
      m_session.recordUndo(Q("editing chapters"), before, *m_session.config);
      return DispatchResult::ok(stateObject(m_session));
    }

    auto row = m_session.track(id);
    if (!row)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));

    auto slot = metadataReplacementSlot(*m_session.config, *row);
    if (!slot)
      return DispatchResult::error(RpcError::InvalidParams, Q("%1 is not a chapters or tags row").arg(id));

    if (!path.isEmpty() && row->isChapters() && hasStandaloneChapters(*m_session.config))
      return DispatchResult::error(RpcError::InvalidParams,
                                   Q("External chapters '%1' are active; edit the external chapters row or remove it first.")
                                     .arg(QFileInfo{m_session.config->m_chapters}.fileName()));

    if (!path.isEmpty()) {
      QString error;
      if (!metadataEntries(*row, path, error))
        return DispatchResult::error(RpcError::InvalidParams, error);
    }

    auto before = Snapshot::of(*m_session.config);

    if (path.isEmpty()) {
      // Only the row that owns a shared global path may clear it. Restoring a
      // second, ordinarily excluded chapters/global-tags row must not discard
      // the edit associated with the first one.
      if (sameMetadataPath(row->m_tags, *slot))
        slot->clear();
      row->m_tags.clear();
      setMuxThis(*row, true);

    } else {
      *slot       = path;
      row->m_tags = path;
      setMuxThis(*row, false);
    }

    // One operation and therefore one undo step. This used to be two client
    // calls whose order and `continues` flag had to agree: install the path,
    // then stop copying the embedded row. The invalid state between them was
    // observable, and every client had to know which global or track property
    // held which kind of metadata.
    m_session.recordUndo(path.isEmpty() ? Q("restoring metadata") : Q("editing metadata"), before,
                          *m_session.config);

    return DispatchResult::ok(stateObject(m_session));
  }

  if (auto const *command = std::get_if<Rpc::SetCopy>(&request)) {
    auto const webm = effectiveWebmMode(*m_session.config);
    auto const standaloneChapters = hasStandaloneChapters(*m_session.config);
    QList<EditableRow> tracks;
    for (auto const &id : command->tracks) {
      if (id == Q("chapters") && standaloneChapters)
        return DispatchResult::error(RpcError::InvalidParams,
                                     Q("External chapters cannot be toggled off; remove them instead."));
      auto row = findEditableRow(m_session, id);
      if (!row)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));
      if (command->copy && webm && isAttachmentRow(*row))
        return DispatchResult::error(RpcError::InvalidParams, Q("WebM does not support attachments"));
      if (command->copy && standaloneChapters)
        if (auto const *track = std::get_if<Merge::Track *>(&*row);
            track && (*track)->isChapters() && !(*track)->m_tags.isEmpty())
          return DispatchResult::error(RpcError::InvalidParams,
                                       Q("Remove external chapters first before reactivating edited embedded chapters."));
      tracks << *row;
    }

    auto before = Snapshot::of(*m_session.config);
    for (auto const &row : tracks)
      applyCopy(*m_session.config, row, command->copy);

    // The suffix follows what is going in. Dropping the video from a film leaves
    // an audio file, and mkvtoolnix calls that `.mka` -- Tab::onMuxThisChanged
    // re-derives the destination for exactly this reason, and until now this
    // side did it only when files arrived, so a configuration muxed to `.mkv`
    // whatever was left in it.
    //
    // The same call `merge.addFiles` makes, so the same rule decides: nothing is
    // touched if the destination is one the user typed, or if the settings say
    // not to derive one at all.
    refreshDestination(*m_session.config);

    // Keep the derived destination in the same undo step as the selection.
    m_session.recordUndo(tracks.size() > 1 ? Q("copying") : Q("copy"), before, *m_session.config,
                          command->continues);

    // A later track can change an earlier one through a shared slot or an
    // append relationship. Report the final effective values in request order.
    QJsonArray applied;
    for (auto const &row : tracks)
      applied.append(effectiveCopy(*m_session.config, row));

    result[Q("applied")] = applied.size() == 1 ? applied.first() : QJsonValue{applied};
    return committedEdit(m_session, result);
  }

  if (std::holds_alternative<Rpc::Undo>(request) || std::holds_alternative<Rpc::Redo>(request)) {
    auto moved = std::holds_alternative<Rpc::Undo>(request) ? m_session.undo.undo(*m_session.config)
                                           : m_session.undo.redo(*m_session.config);

    // Rebuilt, which it never used to need: undo changed fields and order, and
    // the objects were the same objects throughout. It can put a closed file back
    // now, and a file that is open again has to be reachable by the id it kept --
    // the lookups are built from what is live, deliberately, so this is where a
    // restored file rejoins them.
    m_session.refreshIds();

    // Not an error when there is nothing to take back. "Nothing happened" is a
    // legitimate answer to a key held down, and a front-end that has to tell an
    // error from an empty stack learns nothing either way.
    auto state = stateObject(m_session);
    state[Q("moved")] = moved;

    return DispatchResult::ok(state);
  }

  if (std::holds_alternative<Rpc::GlobalSchema>(request)) {
    // The output-tab fields, published rather than hand-listed on both sides.
    // Each carries its current value too, so a front-end can render the pane
    // from one call instead of a schema call plus a state read.
    QJsonArray properties;

    for (auto const &property : globalProperties()) {
      QJsonObject object;
      object[Q("key")]   = property.key;
      object[Q("label")] = property.label;
      object[Q("group")] = property.group;
      object[Q("kind")]  = property.kind == GlobalKind::Bool     ? Q("bool")
                         : property.kind == GlobalKind::Language ? Q("language")
                         : property.kind == GlobalKind::Unsigned ? Q("unsigned")
                         : property.kind == GlobalKind::Enum     ? Q("enum")
                         : property.kind == GlobalKind::Path     ? Q("path")
                         :                                         Q("string");

      if (!property.hint.isEmpty())
        object[Q("hint")] = property.hint;

      if (!property.choices.isEmpty()) {
        QJsonArray choices;
        for (auto const &choice : property.choices)
          choices << choice;
        object[Q("choices")] = choices;
      }

      object[Q("value")] = globalValue(*m_session.config, property);

      properties << object;
    }

    result[Q("properties")] = properties;
    return DispatchResult::ok(result);
  }

  if (auto const *command = std::get_if<Rpc::SetGlobal>(&request)) {
    auto key    = command->key;
    auto before = Snapshot::of(*m_session.config);

    QString error;
    auto applied = setGlobalProperty(*m_session.config, key, command->value, error);

    if (!applied)
      return DispatchResult::error(RpcError::InvalidParams, error);

    if ((key == Q("webm")) || (key == Q("title")) || (key == Q("additional-options")))
      refreshDestination(*m_session.config);

    // Recorded, which globals were not originally. `continues` for the same
    // reason every other property method has it: a saved document can contain
    // globals and track properties, and the front-end is the only thing that
    // knows those calls were one gesture.
    m_session.recordUndo(Q("edit"), before, *m_session.config, command->continues);

    result[Q("key")]   = key;
    // The stored value, which is not always the one sent: a language is
    // normalised, and an enum comes back as its canonical name.
    result[Q("value")] = *applied;
    return committedEdit(m_session, result);
  }

  if (std::holds_alternative<Rpc::FileTypes>(request)) {
    // What this build can read, as mkvmerge's own table of it -- the same table
    // the Qt GUI builds its file dialog's filters from (Util::FileTypeFilter).
    //
    // Asked for rather than assumed on the other side, and that is the whole
    // point of answering it here: which extensions are media is a fact about
    // mkvmerge, and a front-end keeping its own list of them would be keeping a
    // second copy of something only this side can be right about. It changes with
    // the build -- a version without libFLAC reads no FLAC -- so even a correct
    // list would be correct only for one binary.
    //
    // Bare extensions, lower case, as the table stores them: `mkv`, not `*.mkv`
    // and not `.mkv`. A front-end matching a file name does that comparison
    // itself, and the glob is a Qt dialog's convention rather than a fact.
    QJsonArray types;

    for (auto const &type : mtx::file_type_t::get_supported()) {
      QJsonArray extensions;
      for (auto const &extension : Q(type.extensions).split(QChar{' '}, Qt::SkipEmptyParts))
        extensions << extension;

      if (extensions.isEmpty())
        continue;

      QJsonObject described;
      described[Q("title")]      = Q(type.title);
      described[Q("extensions")] = extensions;
      types << described;
    }

    result[Q("types")] = types;
    return DispatchResult::ok(result);
  }

  if (auto const *command = std::get_if<Rpc::Languages>(&request)) {
    // Searched rather than listed: there are 8,783 of them, and half a megabyte
    // of JSON at startup to serve the session that opens a picker is not a
    // trade worth making. See languages.h.
    result[Q("languages")] = languagesMatching(command->query, std::max(1, command->limit));
    return DispatchResult::ok(result);
  }

  if (std::holds_alternative<Rpc::TrackSchema>(request)) {
    // The applicability rules, served rather than duplicated. A front-end
    // renders its editor from this and gets "cropping is video-only" right
    // without knowing it -- which is the point, because that fact belongs to
    // the merge logic and there must be exactly one copy of it.
    QJsonArray properties;

    for (auto const &property : trackProperties()) {
      QJsonObject object;
      object[Q("key")]   = property.key;
      object[Q("label")] = property.label;
      object[Q("kind")]  = property.kind == PropKind::Bool     ? Q("bool")
                         : property.kind == PropKind::Language ? Q("language")
                         : property.kind == PropKind::Enum     ? Q("enum")
                         : property.kind == PropKind::Path     ? Q("path")
                         :                                       Q("string");

      QJsonArray appliesTo;
      for (auto type : property.appliesTo)
        appliesTo << nameForType(type);
      object[Q("appliesTo")] = appliesTo;

      object[Q("skipWhenAppended")] = property.skipWhenAppended;

      // Left out when empty, which is most of them: a bool or an enum needs no
      // description of its values, and a front-end that got `"hint": ""` would have
      // to decide whether an empty hint means "no guidance" or "guidance is
      // nothing". Absent says the first without being asked.
      if (!property.hint.isEmpty())
        object[Q("hint")] = property.hint;

      if (!property.choices.isEmpty()) {
        QJsonArray choices;
        for (auto const &choice : property.choices)
          choices << choice;
        object[Q("choices")] = choices;
      }

      properties << object;
    }

    result[Q("properties")] = properties;
    return DispatchResult::ok(result);
  }

  if (auto const *command = std::get_if<Rpc::SetTrack>(&request)) {
    QList<TrackPropertyEdit> edits;

    for (auto const &id : command->tracks) {
      auto row = findEditableRow(m_session, id);
      if (!row)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));
      edits << TrackPropertyEdit{*row, command->props};
    }

    auto before  = Snapshot::of(*m_session.config);
    auto outcome = setTrackProperties(*m_session.config, edits);

    if (!outcome.error.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, outcome.error);

    m_session.recordUndo(Q("edit"), before, *m_session.config, command->continues);
    return trackEditsReply(m_session, outcome.outcomes);
  }

  if (auto const *command = std::get_if<Rpc::EditTracks>(&request)) {
    auto &config    = *m_session.config;
    auto const webm = effectiveWebmMode(config);
    auto const standaloneChapters = hasStandaloneChapters(config);
    QList<TrackPropertyEdit> properties;
    QList<EditableRow> rows;
    for (auto const &edit : command->edits) {
      if (edit.track == Q("chapters") && standaloneChapters)
        return DispatchResult::error(RpcError::InvalidParams,
                                     Q("External chapters cannot be edited in column mode."));
      auto row = findEditableRow(m_session, edit.track);
      if (!row)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(edit.track));

      if (auto copy = std::get_if<Rpc::TrackEdit::Copy>(&edit.change); copy && copy->copy && webm && isAttachmentRow(*row))
        return DispatchResult::error(RpcError::InvalidParams, Q("WebM does not support attachments"));
      if (auto copy = std::get_if<Rpc::TrackEdit::Copy>(&edit.change); copy && copy->copy && standaloneChapters)
        if (auto const *track = std::get_if<Merge::Track *>(&*row);
            track && (*track)->isChapters() && !(*track)->m_tags.isEmpty())
          return DispatchResult::error(RpcError::InvalidParams,
                                       Q("Remove external chapters first before reactivating edited embedded chapters."));

      rows << *row;
      if (auto property = std::get_if<Rpc::TrackEdit::Property>(&edit.change))
        properties << TrackPropertyEdit{*row, {{property->key, property->value}}};
    }

    auto before = Snapshot::of(config);
    auto propertyResults = setTrackProperties(config, properties);
    if (!propertyResults.error.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, propertyResults.error);

    // Property edits validate across the whole batch before writing. Copy edits
    // can then apply in request order, including dependent parent/child tracks.
    auto hasCopyEdit = false;
    for (qsizetype idx = 0; idx < rows.size(); ++idx)
      if (auto copy = std::get_if<Rpc::TrackEdit::Copy>(&command->edits[idx].change)) {
        applyCopy(config, rows[idx], copy->copy);
        hasCopyEdit = true;
      }
    if (hasCopyEdit)
      refreshDestination(config);

    QList<TrackOutcome> outcomes;
    auto property = propertyResults.outcomes.cbegin();
    for (qsizetype idx = 0; idx < rows.size(); ++idx) {
      auto const &row = rows[idx];
      if (std::holds_alternative<Rpc::TrackEdit::Copy>(command->edits[idx].change))
        outcomes << TrackOutcome{row, {{Q("copy"), effectiveCopy(config, row)}}, {}};
      else
        outcomes << *property++;
    }

    m_session.recordUndo(Q("editing tracks"), before, config);
    return trackEditsReply(m_session, outcomes);
  }

  if (auto const *command = std::get_if<Rpc::CanDrop>(&request)) {
    // A query, not an attempt. A front-end asks before offering the move, so
    // it can grey the option out rather than let a user try and be refused --
    // which is the whole reason drop_rules returns a reason instead of a bool.
    QList<Merge::Track *> selected;
    for (auto const &id : command->tracks) {
      auto track = m_session.track(id);
      if (!track)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));
      selected << track;
    }

    // An absent or empty target means the root: "make these top-level".
    Merge::Track *target = nullptr;
    auto targetId        = command->target;
    if (!targetId.isEmpty() && (targetId != Q("root"))) {
      target = m_session.track(targetId);
      if (!target)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(targetId));
    }

    auto verdict         = canDropTracks(selected, target);
    result[Q("allowed")] = verdict.allowed();
    result[Q("reason")]  = verdict.slug();
    result[Q("message")] = verdict.describe();
    return DispatchResult::ok(result);
  }

  if (auto const *command = std::get_if<Rpc::MoveFiles>(&request)) {
    auto before = Snapshot::of(*m_session.config);
    // `files`, and refused when empty -- see merge.removeFiles for what the
    // other spelling cost.
    auto const &ids = command->files;

    QList<Merge::SourceFile *> files;
    for (auto const &id : ids) {
      auto file = m_session.file(id);
      if (!file)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(id));
      if (!files.contains(file))
        files << file;
    }

    auto const *topBefore = m_session.config->m_files.isEmpty() ? nullptr : m_session.config->m_files.first().get();
    moveFilesUpOrDown(*m_session.config, files, command->direction == Rpc::Direction::Up);
    auto const *topAfter = m_session.config->m_files.isEmpty() ? nullptr : m_session.config->m_files.first().get();
    if (topAfter != topBefore)
      refreshDestination(*m_session.config);

    // A move destroys nothing, but it reorders the list a record holds, so it is
    // recorded like any other edit -- and `continues` folds a drag into one step,
    // as it does for tracks.
    auto continues = continuesMove(m_session.undo, command->continues, command->afterMove);
    auto moved = m_session.recordUndo(Q("moving a file"), before, *m_session.config, continues);
    m_session.refreshIds();
    return moveReply(m_session, moved);
  }

  if (auto const *command = std::get_if<Rpc::MoveTracks>(&request)) {
    QList<Merge::Track *> tracks;

    for (auto const &id : command->tracks) {
      auto track = m_session.track(id);
      if (!track)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));
      if (!tracks.contains(track))
        tracks << track;
    }


    auto before = Snapshot::of(*m_session.config);
    moveTracksUpOrDown(*m_session.config, tracks, command->direction == Rpc::Direction::Up);
    auto continues = continuesMove(m_session.undo, command->continues, command->afterMove);
    auto moved = m_session.recordUndo(Q("reorder"), before, *m_session.config, continues);

    m_session.refreshIds();
    return moveReply(m_session, moved);
  }

  if (auto const *command = std::get_if<Rpc::Run>(&request)) {
    if (auto readinessError = checkReadyToMux(*m_session.config); readinessError)
      return DispatchResult::error(RpcError::InvalidParams, *readinessError);
    auto overwrite = command->overwrite;
    auto allowIncomplete = command->allowIncomplete;
    auto inputCheck = inspectMuxInputs(*m_session.config);
    if (!inputCheck.missingMessage.isEmpty())
      return DispatchResult::error(RpcError::IdentifyFailed, inputCheck.missingMessage);
    if (!allowIncomplete && !inputCheck.incompleteMessage.isEmpty())
      return DispatchResult::error(RpcError::IncompleteInput, inputCheck.incompleteMessage);

    QString bindingError;
    if (!verifyMatroskaConfigBindings(*m_session.config, {}, bindingError))
      return DispatchResult::error(RpcError::InvalidParams, bindingError);

    // Started rather than performed. A mux is minutes; a reply that took
    // minutes would stall every other request behind it, since the dispatch
    // loop reads one message at a time -- and a front-end that could not ask
    // anything meanwhile could not draw progress, or stop it.
    //
    // Same shape as merge.measure, for the same reason.
    // MuxConfig's copy constructor rebuilds the raw track pointers it owns.
    // Taking that deep copy on the dispatch thread means the worker never
    // observes a later request changing or replacing Session::config, even if
    // a new mutating method is added without being included in the guard above.
    auto config = std::make_shared<Merge::MuxConfig>(*m_session.config);

    if (!m_session.beginMuxing())
      return DispatchResult::error(RpcError::InvalidParams,
                                   m_session.extracting()
                                     ? Q("a subtitle extraction is already running")
                                     : Q("a mux is already running"));

    launchWorker(m_session, [this, config, overwrite, allowIncomplete]() {
      MuxCallbacks callbacks;

      // Progress and output stream out as notifications while the mux runs.
      // That is the whole reason the framing carries a length rather than
      // relying on newlines -- mkvmerge output is arbitrary bytes and lands in
      // these messages verbatim -- and writeMessage takes the output lock, so
      // notifying from this thread is safe.
      callbacks.progress = [this](unsigned percent) {
        QJsonObject params;
        params[Q("percent")] = static_cast<int>(percent);
        notify(Q("merge.progress"), params);
      };
      callbacks.line = [this](QString const &text, char kind) {
        QJsonObject params;
        params[Q("text")] = text;
        params[Q("kind")] = kind == 'w' ? Q("warning") : kind == 'e' ? Q("error") : Q("info");
        notify(Q("merge.line"), params);
      };
      callbacks.stopping = [this]() { return m_session.stoppingMux(); };

      QJsonObject params;

      try {
        auto outcome = runMux(*config, callbacks, overwrite, {}, allowIncomplete);

        params[Q("status")]   = describeMuxStatus(outcome.status);
        params[Q("exitCode")] = outcome.exitCode;
        params[Q("warnings")] = static_cast<int>(outcome.warnings);
        params[Q("errors")]   = static_cast<int>(outcome.errors);
        if (outcome.recoveredIncompleteInput)
          params[Q("recoveredIncompleteInput")] = true;

      } catch (std::exception const &error) {
        // An exception here would otherwise cross a thread boundary and take
        // the process with it, which is what a detached thread does with one.
        params[Q("status")] = Q("failed");
        params[Q("error")]  = Q(error.what());
      } catch (...) {
        params[Q("status")] = Q("failed");
        params[Q("error")]  = Q("the mux failed");
      }

      // Publish idle state before the client can see completion. Keep the
      // output lock across both so the next mux's progress cannot overtake it.
      notify(Q("merge.finished"), params, [this]() { m_session.endMuxing(); });
    }, [this]() { m_session.endMuxing(); });

    result[Q("started")] = true;
    return committedEdit(m_session, result, true);
  }

  if (std::holds_alternative<Rpc::Abort>(request)) {
    if (!m_session.muxing())
      return DispatchResult::error(RpcError::InvalidParams, Q("nothing is running"));

    m_session.stopMuxing();
    result[Q("stopping")] = true;
    return committedEdit(m_session, result, true);
  }

  if (std::holds_alternative<Rpc::Extract>(request) || std::holds_alternative<Rpc::ExtractSubtitle>(request)) {
    bool const subtitleOnly = std::holds_alternative<Rpc::ExtractSubtitle>(request);
    QString id, rawPath;
    bool overwrite{};
    if (auto const *cmd = std::get_if<Rpc::Extract>(&request)) {
      id        = cmd->track;
      rawPath   = cmd->path;
      overwrite = cmd->overwrite;
    } else if (auto const *cmd = std::get_if<Rpc::ExtractSubtitle>(&request)) {
      id        = cmd->track;
      rawPath   = cmd->path;
      overwrite = cmd->overwrite;
    }

    if (!subtitleOnly) {
      if ((id == Q("chapters")) && hasStandaloneChapters(*m_session.config))
        return DispatchResult::error(RpcError::InvalidParams, Q("external chapters are already on disk"));
      if (id.startsWith(Q("small-cover-")))
        return DispatchResult::error(RpcError::InvalidParams, Q("generated cover thumbnails cannot be extracted"));
      auto isExternalAttachment = std::any_of(m_session.config->m_attachments.cbegin(),
                                              m_session.config->m_attachments.cend(),
                                              [&](auto const &attachment) { return attachmentId(*attachment) == id; });
      if (isExternalAttachment)
        return DispatchResult::error(RpcError::InvalidParams, Q("external attachments are already on disk"));
    }

    auto track = m_session.track(id);
    if (!track)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));

    ExtractAssetKind kind{ExtractAssetKind::Subtitle};
    std::optional<QString> expectedSubtitleExt;
    if (subtitleOnly || track->isSubtitles()) {
      QString reason;
      expectedSubtitleExt = extractableSubtitleExtension(*track, &reason);
      if (!expectedSubtitleExt)
        return DispatchResult::error(RpcError::InvalidParams, reason);
      kind = ExtractAssetKind::Subtitle;
    } else if (track->isAttachment()) {
      if (!track->m_file)
        return DispatchResult::error(RpcError::InvalidParams, Q("that attachment belongs to no source file"));
      kind = ExtractAssetKind::Attachment;
    } else if (track->isChapters()) {
      if (!track->m_file)
        return DispatchResult::error(RpcError::InvalidParams, Q("that chapters row belongs to no source file"));
      kind = ExtractAssetKind::Chapters;
    } else {
      return DispatchResult::error(RpcError::InvalidParams,
                                   Q("only text subtitles, embedded attachments, and embedded chapters can be extracted"));
    }

    // Check the source file and any additional parts before overwrite prompts or
    // worker launch so an incomplete download cannot replace a complete asset.
    auto checkExtent = [kind](QString const &sourcePath) -> std::optional<QString> {
      auto extent = measureExtent(sourcePath);
      if (extent.isIncomplete())
        return describeIncompleteInput(sourcePath, extent)
             + Q(" ")
             + (kind == ExtractAssetKind::Subtitle
                  ? QY("Wait for the download to finish before extracting subtitles.")
                  : QY("Wait for the download to finish before extracting."));
      return std::nullopt;
    };
    if (auto incompleteError = checkExtent(track->m_file->m_fileName))
      return DispatchResult::error(RpcError::InvalidParams, *incompleteError);
    for (auto const &part : track->m_file->m_additionalParts)
      if (auto incompleteError = checkExtent(part->m_fileName))
        return DispatchResult::error(RpcError::InvalidParams, *incompleteError);

    if (rawPath.trimmed().isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("path must not be empty"));

    auto const resolved = Merge::resolvePathParts(rawPath);
    if (!resolved.parentResolved || !QFileInfo{resolved.parentPath}.isDir())
      return DispatchResult::error(RpcError::InvalidParams, Q("output folder does not exist: %1").arg(resolved.parentPath));

    QFileInfo destInfo{resolved.path};
    if (resolved.fileName.isEmpty() || destInfo.isDir())
      return DispatchResult::error(RpcError::InvalidParams, Q("the destination is a directory: %1").arg(resolved.path));

    auto options        = m_session.config->buildMkvmergeOptions().effectiveOptions(Util::DontEscape);
    auto protectedPaths = Merge::protectedInputPaths(*m_session.config, options, Merge::OutputProtectionTarget::MediaOrAsset);
    protectedPaths << track->m_file->m_fileName;
    for (auto const &part : track->m_file->m_additionalParts)
      protectedPaths << part->m_fileName;

    auto const &destination = resolved.path;
    if (Merge::isSourcePath(destination, protectedPaths))
      return DispatchResult::error(RpcError::InvalidParams, Q("the destination would overwrite a source file: %1").arg(destination));

    auto const exists = destInfo.exists() || destInfo.isSymLink();
    if (exists && !overwrite)
      return DispatchResult::error(RpcError::InvalidParams, Q("the destination already exists: %1").arg(destination));

    ExtractJob job;
    job.kind = kind;
    job.sourceFiles << track->m_file->m_fileName;
    for (auto const &part : track->m_file->m_additionalParts)
      job.sourceFiles << part->m_fileName;
    job.trackId           = track->m_id;
    if (kind == ExtractAssetKind::Subtitle) {
      job.expectedTrackUid          = track->m_properties.value(Q("uid")).toULongLong();
      job.expectedSubtitleExtension = *expectedSubtitleExt;
    } else if (kind == ExtractAssetKind::Attachment) {
      job.attachmentUid     = track->m_properties.value(Q("uid")).toULongLong();
      job.attachmentOrdinal = static_cast<uint64_t>(std::max<int64_t>(track->m_id, 0));
      job.allowVorbisBridge = mayBeVorbisPictureAttachment(*track);
    }
    job.destination    = destination;
    job.directMatroska = (track->m_file->m_type == mtx::file_type_e::matroska) && track->m_file->m_additionalParts.isEmpty() && !track->m_file->m_isPlaylist;
    job.overwrite      = overwrite;
    job.protectedPaths = std::move(protectedPaths);

    if (!m_session.beginExtracting())
      return DispatchResult::error(RpcError::InvalidParams,
                                   m_session.muxing()
                                     ? Q("a mux is already running")
                                     : Q("an extraction is already running"));

    launchWorker(m_session, [this, job = std::move(job)]() {
      MuxCallbacks callbacks;
      callbacks.progress = [this](unsigned percent) {
        QJsonObject params;
        params[Q("percent")] = static_cast<int>(percent);
        notify(Q("merge.extractProgress"), params);
      };
      callbacks.line = [this](QString const &text, char kind) {
        QJsonObject params;
        params[Q("text")] = text;
        params[Q("kind")] = kind == 'w' ? Q("warning") : kind == 'e' ? Q("error") : Q("info");
        notify(Q("merge.extractLine"), params);
      };
      callbacks.stopping = [this]() { return m_session.stoppingExtract(); };

      QJsonObject params;
      params[Q("path")] = job.destination;

      try {
        auto outcome = runExtraction(job, callbacks);
        params[Q("status")]   = describeMuxStatus(outcome.status);
        params[Q("exitCode")] = outcome.exitCode;
        params[Q("warnings")] = static_cast<int>(outcome.warnings);
        params[Q("errors")]   = static_cast<int>(outcome.errors);
      } catch (std::exception const &error) {
        params[Q("status")] = Q("failed");
        params[Q("error")]  = Q(error.what());
      } catch (...) {
        params[Q("status")] = Q("failed");
        params[Q("error")]  = Q("extraction failed");
      }

      notify(Q("merge.extractFinished"), params, [this]() { m_session.endExtracting(); });
    }, [this]() { m_session.endExtracting(); });

    result[Q("started")] = true;
    return committedEdit(m_session, result, true);
  }

  if (std::holds_alternative<Rpc::AbortExtract>(request)) {
    if (!m_session.extracting())
      return DispatchResult::error(RpcError::InvalidParams, Q("no extraction is running"));

    m_session.stopExtracting();
    result[Q("stopping")] = true;
    return committedEdit(m_session, result, true);
  }

  if (std::holds_alternative<Rpc::ListJobs>(request)) {
    JobQueue queue;
    queue.load();

    QJsonArray jobs;
    for (auto const &job : queue.jobs())
      jobs << describeJob(*job);
    result[Q("jobs")] = jobs;
    return DispatchResult::ok(result);
  }

  if (auto const *command = std::get_if<Rpc::AddJob>(&request)) {
    JobQueue queue;
    if (!queue.lockForWriting())
      return DispatchResult::error(RpcError::QueueUnavailable, QY("The job queue could not be locked for writing."));
    queue.load();

    QString error;
    auto job = queue.add(m_session.config,
                         command->description,
                         command->startNow,
                         m_session.standaloneChaptersEdits(),
                         &error);
    if (!job)
      return DispatchResult::error(RpcError::InvalidParams,
                                   error.isEmpty() ? Q("invalid path in queued job") : error);
    return DispatchResult::ok(describeJob(*job));
  }

  if (auto const *command = std::get_if<Rpc::RemoveJob>(&request)) {
    JobQueue queue;
    if (!queue.lockForWriting())
      return DispatchResult::error(RpcError::QueueUnavailable, QY("The job queue could not be locked for writing."));
    queue.load();

    if (!queue.remove(command->uuid))
      return DispatchResult::error(RpcError::UnknownObject, Q("no such job: %1").arg(command->uuidText));

    result[Q("removed")] = command->uuidText;
    return DispatchResult::ok(result);
  }

  if (std::holds_alternative<Rpc::RunPending>(request)) {
    if (m_session.muxing() || m_session.extracting())
      return DispatchResult::error(RpcError::InvalidParams,
                                   m_session.extracting()
                                     ? Q("queued jobs cannot run while a subtitle extraction is running")
                                     : Q("queued jobs cannot run while a foreground mux is running"));

    JobQueue queue;
    if (!queue.lockForWriting())
      return DispatchResult::error(RpcError::QueueUnavailable, QY("The job queue could not be locked for writing."));
    queue.load();

    MuxCallbacks callbacks;
    callbacks.progress = [this](unsigned percent) {
      QJsonObject p;
      p[Q("percent")] = static_cast<int>(percent);
      notify(Q("jobs.progress"), p);
    };
    callbacks.line = [this](QString const &text, char kind) {
      QJsonObject p;
      p[Q("text")] = text;
      p[Q("kind")] = kind == 'w' ? Q("warning") : kind == 'e' ? Q("error") : Q("info");
      notify(Q("jobs.line"), p);
    };

    result[Q("ran")] = static_cast<int>(queue.runPending(callbacks));
    return DispatchResult::ok(result);
  }

  if (std::holds_alternative<Rpc::Validate>(request)) {
    // Two different questions, both of which the GUI asks before muxing.
    //
    // findErrorInStructure() checks that the object graph is internally
    // consistent -- it catches a corrupting front-end, and an empty
    // configuration passes it perfectly. isReadyToMux mirrors
    // Tab::isReadyForMerging(): a destination that is set and usable. A
    // front-end that only asked the first would happily start a mux with no
    // destination at all.
    auto structureError = m_session.config->findErrorInStructure();
    auto readinessError = checkReadyToMux(*m_session.config);

    result[Q("ok")] = structureError.isEmpty() && !readinessError;
    if (!structureError.isEmpty())
      result[Q("error")] = structureError;
    else if (readinessError)
      result[Q("error")] = *readinessError;
    return DispatchResult::ok(result);
  }

  if (auto const *command = std::get_if<Rpc::VerifyTrack>(&request)) {
    auto track = m_session.track(command->track);
    if (!track)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(command->track));
    if (!track->isRegular() || !track->m_file)
      return DispatchResult::error(RpcError::InvalidParams, Q("track %1 is not a regular container stream").arg(command->track));

    if (track->m_file->m_type == mtx::file_type_e::matroska) {
      QString bindingError;
      if (!verifyMatroskaTrackBinding(track->m_file->m_fileName,
                                      track->m_id,
                                      track->m_type,
                                      track->m_properties.value(Q("codec_id")).toString(),
                                      track->m_properties.value(Q("uid")).toULongLong(),
                                      bindingError))
        return DispatchResult::error(RpcError::InvalidParams, bindingError);
    }

    result[Q("ok")] = true;
    return DispatchResult::ok(result);
  }

  return DispatchResult::error(RpcError::InternalError, Q("request has no handler"));
}

std::optional<QJsonObject>
Server::handle(QJsonObject const &request) {
  auto hasId  = request.contains(Q("id"));
  auto id     = request[Q("id")];
  auto method = request[Q("method")].toString();

  QJsonObject reply;
  reply[Q("jsonrpc")] = Q("2.0");
  if (hasId)
    reply[Q("id")] = id;

  if (method.isEmpty()) {
    if (!hasId)
      return {};
    reply[Q("error")] = errorObject(RpcError::InvalidRequest, Q("no method given"));
    return reply;
  }

  auto outcome = [&] {
    try {
      auto command = Rpc::decodeRequest(method, request[Q("params")]);
      if (!command)
        return DispatchResult::error(RpcError::MethodNotFound, Q("unknown method: %1").arg(method));
      return dispatch(*command);
    } catch (Rpc::InvalidParameters const &ex) {
      return DispatchResult::error(RpcError::InvalidParams, ex.message);
    } catch (std::exception const &ex) {
      return DispatchResult::error(RpcError::InternalError, QString::fromUtf8(ex.what()));
    }
  }();

  // A notification gets no reply even when it failed; there is nobody waiting
  // for one, and inventing an id to answer would be worse than silence.
  if (!hasId)
    return {};

  reply[outcome.isError ? Q("error") : Q("result")] = outcome.value;

  return reply;
}


int
Server::serve() {
  std::string body;

  while (!m_shutdown && readMessage(body)) {
    QJsonParseError parseError;
    auto document = QJsonDocument::fromJson(QByteArray::fromStdString(body), &parseError);

    if ((parseError.error != QJsonParseError::NoError) || !document.isObject()) {
      QJsonObject reply;
      reply[Q("jsonrpc")] = Q("2.0");
      reply[Q("id")]      = QJsonValue{QJsonValue::Null};
      reply[Q("error")]   = errorObject(RpcError::ParseError, parseError.errorString());
      writeMessage(reply);
      continue;
    }

    auto reply = handle(document.object());
    if (reply)
      writeMessage(*reply);
  }

  // Nothing may still be reading a file when this returns. The scan threads are
  // detached and they touch both the session and the process's static state, so
  // returning while one was walking took the whole core down -- reliably, and
  // only since the walk moved into this process. A subprocess died with its
  // parent; a thread carries on into the destructors.
  std::function<void()> onWait;
  if (m_testScanPause == "before-notify")
    onWait = [this]() { notify(Q("test.waitingForScanWorkers"), {}); };
  m_session.stopScanning(std::move(onWait));

  return 0;
}

}
