#include "common/common_pch.h"

#include <mutex>
#include <thread>

#include <QFileInfo>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QJsonValue>
#include <QProcess>
#include <QRegularExpression>

#include <algorithm>
#include <cctype>
#include <cerrno>
#include <chrono>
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
#include "common/path.h"
#include "common/qt.h"
#include "common/tags/tags.h"
#include "common/version.h"
#include "common/xml/ebml_tags_converter.h"
#include "mkvtoolnix-core/chapters.h"
#include "mkvtoolnix-core/chapters_xml.h"
#include "mkvtoolnix-core/cover_art.h"
#include "mkvtoolnix-core/destination.h"
#include "mkvtoolnix-core/file_adder.h"
#include "mkvtoolnix-core/file_extent.h"
#include "mkvtoolnix-core/global_props.h"
#include "mkvtoolnix-core/languages.h"
#include "mkvtoolnix-core/metadata_files.h"
#include "mkvtoolnix-core/process_guard.h"
#include "mkvtoolnix-core/rpc.h"
#include "mkvtoolnix-core/rpc_internal.h"
#include "mkvtoolnix-core/subtitle_extractor.h"
#include "mkvtoolnix-core/tab_policy.h"
#include "mkvtoolnix-core/track_binding.h"
#include "mkvtoolnix-core/track_props.h"
#include "mkvtoolnix-gui/merge/attachment.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/command_line_options.h"
#include "mkvtoolnix-gui/util/settings.h"
#include "mkvtoolnix-gui/util/string.h"

namespace mtx::gui::Core {

namespace {

QJsonObject
smallAttachment(QString const &parent, QString const &name, QString const &mime, QString const &data, bool copy) {
  return {{Q("id"), RpcDetail::smallAttachmentId(parent)}, {Q("type"), Q("attachment")}, {Q("codec"), mime},
          {Q("name"), Q("small_") + name}, {Q("copy"), copy},
          {Q("bytes"), static_cast<qint64>(QByteArray::fromBase64(data.toLatin1()).size())},
          {Q("properties"), QJsonObject{{Q("generatedCover"), true}}}};
}

QJsonObject
describeTrack(Session const &session,
              Merge::Track const &track) {
  QJsonObject object;

  object[Q("id")]       = session.idFor(&track);
  object[Q("type")]     = RpcDetail::nameForType(track.m_type);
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

  if (auto spec = extractableSubtitleSpec(track); spec)
    object[Q("extractableExtension")] = spec->defaultExtension;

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
    if (auto entries = RpcDetail::metadataEntries(track, replacement, error, &values); entries) {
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

QJsonObject
errorObject(RpcError code,
            QString const &message) {
  QJsonObject error;
  error[Q("code")]    = static_cast<int>(code);
  error[Q("message")] = message;
  return error;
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
    if (terminationRequested())
      return false;
    auto n = ::read(STDIN_FILENO, dst + got, count - got);
    if (n > 0) {
      got += static_cast<std::size_t>(n);
      continue;
    }
    if ((n < 0) && (errno == EINTR)) {
      if (terminationRequested())
        return false;
      continue;
    }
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

namespace RpcDetail {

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

QString
smallAttachmentId(QString const &parent) {
  return Q("small-cover-%1").arg(parent);
}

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
                QJsonArray *values) {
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

// The same shape the CLI's "state" command emits, with stable ids in place of
// positions. Flat and in mux order, because that is the order the tracks reach
// mkvmerge and the only one a front-end has any use for.
QJsonObject
stateObject(Session const &session,
            bool refreshExtents,
            QJsonArray notices) {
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

void
refreshDestination(Merge::MuxConfig &config) {
  applyDestination(config, computeDestination(config, config.m_destination, false, DestinationEnv::defaults()));
}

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

DispatchResult
committedEdit(Session const &session,
              QJsonObject details,
              bool refreshExtents) {
  details[Q("state")] = stateObject(session, refreshExtents);
  return DispatchResult::ok(details);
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

} // namespace RpcDetail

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

DispatchResult
Server::dispatch(Rpc::Request const &request) {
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
                                             : Q("the configuration cannot be changed while an extraction is running"))
                                   : (isSave ? Q("the configuration cannot be saved while a mux is running")
                                             : Q("the configuration cannot be changed while a mux is running")));
  }

  return std::visit([this](auto const &command) { return handleCommand(command); }, request);
}

DispatchResult
Server::handleCommand(Rpc::Hello const &command) {
  QJsonObject result;
  if (command.checkMkvmerge) {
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
  for (auto const &name : { "merge", "identify", "structure", "options", "jobs", "notifications", "trackEditing", "undo", "languages", "encodedTrack", "trackEditBatch", "moveOutcome", "moveCheckpoint", "coverArt", "addFilesAttachments", "extract" })
    capabilities << Q(name);
  result[Q("capabilities")] = capabilities;

  return DispatchResult::ok(result);
}

DispatchResult
Server::handleCommand(Rpc::Shutdown const &/*command*/) {
  QJsonObject result;
  m_shutdown = true;
  return DispatchResult::ok(result);
}

DispatchResult
Server::handleCommand(Rpc::New const &command) {
  // Optionally with files: "start over from these". A session's opening
  // configuration is not an edit to it -- nothing preceded it to go back to --
  // and this is where a front-end says so. Without it, the files named on a
  // command line arrive through merge.addFiles like any other, and the first
  // undo of a fresh session closes the file you asked for.
  //
  // The same thing merge.open means, by the same mechanism: a starting point
  // is whatever the stack was cleared over.
  QString error;
  auto prepared = RpcDetail::classifyOpenInputs(command.paths, true, error);
  if (!prepared)
    return DispatchResult::error(RpcError::InvalidParams, error);

  if (!prepared->chapterPath.isEmpty() && prepared->mediaPaths.isEmpty())
    return DispatchResult::error(RpcError::InvalidParams,
                                 Q("Mark a media file too — chapters need an open project."));

  auto identified = RpcDetail::identifyAll(prepared->mediaPaths, error);

  // Before the reset, so a mistyped path costs nothing. The configuration that
  // is open outlives a merge.new that could not be carried out, exactly as it
  // outlives a merge.open of a file that will not load.
  if (!identified)
    return DispatchResult::error(RpcError::IdentifyFailed, error);

  // The other thing no record survives: everything it names is about to go.
  m_session.undo.clear();
  m_session.reset();

  if (!identified->isEmpty())
    RpcDetail::openFiles(*m_session.config, *identified);
  clearCollidingSmallCoverData(*m_session.config);

  QJsonArray notices;
  if (!prepared->chapterPath.isEmpty())
    RpcDetail::applyImportedChapters(*m_session.config, prepared->chapterPath, RpcDetail::ChapterImport::Initial, notices);

  m_session.refreshIds();
  return DispatchResult::ok(RpcDetail::stateObject(m_session, true, notices));
}
DispatchResult
Server::handleCommand(Rpc::Open const &command) {
  auto const resolved = Merge::resolvePathParts(command.path);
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
  clearCollidingSmallCoverData(*m_session.config);
  m_session.refreshIds();
  return DispatchResult::ok(RpcDetail::stateObject(m_session, true));
}
DispatchResult
Server::handleCommand(Rpc::Save const &command) {
  QJsonObject result;
  if (command.path.trimmed().isEmpty())
    return DispatchResult::error(RpcError::InvalidParams, Q("path must not be empty"));
  auto const resolved = Merge::resolvePathParts(command.path);
  if (!resolved.parentResolved || resolved.fileName.isEmpty() || QFileInfo{resolved.path}.isDir())
    return DispatchResult::error(RpcError::InvalidParams, Q("saving %1 failed: invalid destination").arg(command.path));
  auto const &path = resolved.path;

  auto options = m_session.config->buildMkvmergeOptions().effectiveOptions(Util::DontEscape);
  auto inputs  = Merge::protectedInputPaths(*m_session.config, options, Merge::OutputProtectionTarget::ProjectSave);
  if (Merge::isSourcePath(path, inputs))
    return DispatchResult::error(RpcError::InvalidParams, Q("saving %1 would overwrite a source file").arg(path));

  try {
    auto scratchDir = m_session.scratchTagsDirPath();
    auto const &chaptersEdits = m_session.standaloneChaptersEdits();
    if (command.persistMetadata || !scratchDir.isEmpty()) {
      saveWithMetadata(m_session.config, path, [&path](auto const &snapshot) {
        snapshot->save(path);
      }, command.persistMetadata ? QString{} : scratchDir,
         command.persistMetadata ? chaptersEdits : QSet<QString>{},
         &m_session.publishedMetadataCache());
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
DispatchResult
Server::handleCommand(Rpc::State const &/*command*/) {
  return DispatchResult::ok(RpcDetail::stateObject(m_session, true));
}
DispatchResult
Server::handleCommand(Rpc::Measure const &/*command*/) {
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

    RpcDetail::launchWorker(m_session, [this, id, path, scan = *generation]() {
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
DispatchResult
Server::handleCommand(Rpc::BuildOptions const &/*command*/) {
  QJsonObject result;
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

DispatchResult
Server::handleCommand(Rpc::Validate const &/*command*/) {
  QJsonObject result;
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

DispatchResult
Server::handleCommand(Rpc::VerifyTrack const &command) {
  QJsonObject result;
  auto track = m_session.track(command.track);
  if (!track)
    return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(command.track));
  if (!track->isRegular() || !track->m_file)
    return DispatchResult::error(RpcError::InvalidParams, Q("track %1 is not a regular container stream").arg(command.track));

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

DispatchResult
Server::handleCommand(Rpc::GlobalSchema const &/*command*/) {
  QJsonObject result;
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

DispatchResult
Server::handleCommand(Rpc::TrackSchema const &/*command*/) {
  QJsonObject result;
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
      appliesTo << RpcDetail::nameForType(type);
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

DispatchResult
Server::handleCommand(Rpc::FileTypes const &/*command*/) {
  QJsonObject result;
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

DispatchResult
Server::handleCommand(Rpc::Languages const &command) {
  QJsonObject result;
  // Searched rather than listed: there are 8,783 of them, and half a megabyte
  // of JSON at startup to serve the session that opens a picker is not a
  // trade worth making. See languages.h.
  result[Q("languages")] = languagesMatching(command.query, command.limit);
  return DispatchResult::ok(result);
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

  while (!m_shutdown && !terminationRequested() && readMessage(body)) {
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
  if (!m_session.stopScanning(std::move(onWait))) {
    std::fprintf(stderr, "mkvtoolnix-core: timed out waiting for worker threads during shutdown\n");
    std::fflush(stderr);
#if defined(SYS_WINDOWS)
    std::_Exit(1);
#else
    ::_exit(1);
#endif
  }

  return 0;
}

}
