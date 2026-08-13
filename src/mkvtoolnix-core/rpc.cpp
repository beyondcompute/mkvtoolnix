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
#include <cstdio>
#include <string>

#include "common/at_scope_exit.h"
#include "common/chapters/chapters.h"
#include "common/file_types.h"
#include "common/kax_info.h"
#include "common/qt.h"
#include "common/tags/tags.h"
#include "common/version.h"
#include "common/xml/ebml_tags_converter.h"
#include "mkvtoolnix-core/attachments.h"
#include "mkvtoolnix-core/chapters.h"
#include "mkvtoolnix-core/destination.h"
#include "mkvtoolnix-core/file_extent.h"
#include "mkvtoolnix-core/drop_rules.h"
#include "mkvtoolnix-core/file_adder.h"
#include "mkvtoolnix-core/file_mover.h"
#include "mkvtoolnix-core/file_remover.h"
#include "mkvtoolnix-core/global_props.h"
#include "mkvtoolnix-core/job_queue.h"
#include "mkvtoolnix-core/languages.h"
#include "mkvtoolnix-core/mux_runner.h"
#include "mkvtoolnix-core/rpc.h"
#include "mkvtoolnix-core/tab_policy.h"
#include "mkvtoolnix-core/tags.h"
#include "mkvtoolnix-core/track_mover.h"
#include "mkvtoolnix-core/track_props.h"
#include "mkvtoolnix-gui/merge/source_file.h"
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

QString
metadataReplacementPath(Merge::Track const &row) {
  if (!row.isChapters() && !row.isGlobalTags() && !row.isTags())
    return {};

  // Make sure a track-tags row still names an owner. Chapters/global tags need
  // no lookup, but this also keeps a detached or malformed tags row from being
  // presented as a working edit merely because its marker survived.
  if (row.isTags()) {
    if (!row.m_file)
      return {};

    auto hasOwner = std::any_of(row.m_file->m_tracks.begin(), row.m_file->m_tracks.end(), [&row](auto const &track) {
      return track->isRegular() && (track->m_id == row.m_id);
    });
    if (!hasOwner)
      return {};
  }

  // Chapters and global tags have one configuration-wide path even when
  // several source rows exist. The row's otherwise-unused `m_tags` remembers
  // which one owns an edit, whether that edit is currently included or not. It
  // is part of the ordinary track snapshot and serialization, so deselecting,
  // undoing and saving do not erase the edited file.
  return row.m_tags;
}

bool
metadataReplacementActive(Merge::MuxConfig const &config,
                          Merge::Track const &row) {
  auto replacement = metadataReplacementPath(row);
  return !replacement.isEmpty()
      && !row.m_muxThis
      && (metadataReplacementTarget(config, row) == replacement);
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
  object[Q("name")]     = track.m_name;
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

  // For those same three types mkvmerge reports a count rather than a codec, and
  // the GUI shows it where the codec would go (TrackModel::setItemsFromTrack).
  // Sent as its own field rather than pushed into "codec": what it counts is a
  // fact, and calling three tag entries a codec would be a front-end's decision
  // made here.
  if (track.isChapters() || track.isGlobalTags() || track.isTags())
    object[Q("entries")] = static_cast<qint64>(track.m_size);

  // Identification flattens track-tag values onto their owning stream, but a
  // global-tags row has no owner and otherwise exposes only its count. The
  // session reads these once per source file; state carries them so a pure
  // renderer can show the same values the editor opens.
  if (track.isGlobalTags() && track.m_file) {
    auto fileId = session.idFor(track.m_file);
    object[Q("metadataValues")] = session.globalTagValues(fileId);

    // And why there are none, when there are none to be had. The count comes
    // from mkvmerge, which reads every container it knows; the values come back
    // through a Matroska parser, so a source that is not Matroska reports a
    // number and yields nothing. Saying so is the difference between a row that
    // looks broken and one that has told you what it can.
    // Identification's own entries, for the containers whose tags cannot be
    // read back out of the file. The count and the values then come from one
    // place -- the reader that will also do the muxing -- rather than from a
    // second parser of ours that could disagree with it.
    if (!track.m_simpleTags.isEmpty()) {
      QJsonArray values;
      for (auto const &[name, value] : track.m_simpleTags)
        values.append(QJsonObject{ { Q("name"), name }, { Q("value"), value } });

      object[Q("metadataValues")] = values;
    }

    auto why = session.globalTagError(fileId);
    if (!why.isEmpty() && track.m_simpleTags.isEmpty()) {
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

  // An edited metadata file supersedes this embedded row. The row remains the
  // thing a front-end points at; the path's storage location and the fact that
  // the embedded copy bit is off are implementation details. Report the state
  // explicitly, and report the edited count rather than leaving the original
  // number on screen in a stronger style.
  auto replacement = metadataReplacementPath(track);
  if (!replacement.isEmpty()) {
    object[Q("overridden")]  = true;
    object[Q("replacement")] = replacement;
    // `copy` is the UI/API question: does this row contribute metadata? The
    // embedded copy bit is necessarily false while an edit is active, but
    // exposing that implementation bit made saving an edit visibly untick it.
    object[Q("copy")] = metadataReplacementActive(*session.config, track);

    QString ignored;
    QJsonArray values;
    if (auto entries = metadataEntries(track, replacement, ignored, &values); entries) {
      object[Q("entries")] = static_cast<qint64>(*entries);
      if (track.isGlobalTags() || track.isTags())
        object[Q("metadataValues")] = values;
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
  if (track.isAttachment())
    object[Q("bytes")] = static_cast<qint64>(track.m_size);

  // The identification output, verbatim: pixel_dimensions, audio_channels,
  // audio_sampling_frequency, and whatever else mkvmerge reported. Without it
  // two audio tracks are indistinguishable in a list.
  //
  // Raw rather than pre-formatted on purpose. TrackModel::summarizeProperties()
  // renders these as "48000 Hz, 6 channels" for the GUI, but that is
  // presentation, not a merge rule -- a terminal wants "48k 5.1" and something
  // else wants it translated. Sending numbers duplicates no logic; sending
  // sentences would decide the layout for every front-end at once.
  QJsonObject properties;
  for (auto it = track.m_properties.begin(); it != track.m_properties.end(); ++it)
    properties[it.key()] = QJsonValue::fromVariant(it.value());
  object[Q("properties")] = properties;

  return object;
}

QJsonObject
describeFile(Session const &session,
             Merge::SourceFile const &file,
             bool appended) {
  QJsonObject object;

  object[Q("id")]        = session.idFor(&file);
  object[Q("fileName")]  = file.m_fileName;
  object[Q("container")] = file.container();
  object[Q("appended")]  = appended;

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

  // From the filesystem, because mkvmerge does not report it. Per-track byte
  // sizes are not available at all unless the source carries statistics tags,
  // in which case they turn up in the track properties as tag_number_of_bytes.
  QFileInfo info{file.m_fileName};
  if (info.exists())
    object[Q("size")] = static_cast<qint64>(info.size());

  // How much of the file is actually there. Recomputed each time the state is
  // built rather than cached, which costs two syscalls and a few dozen bytes
  // and is what makes a download that finishes stop being reported as
  // unfinished.
  auto extent = measureExtent(file.m_fileName);
  object[Q("allocatedSize")] = static_cast<qint64>(extent.allocated);
  object[Q("completeness")]  = extent.completenessName();
  if (extent.declared)
    object[Q("declaredSize")] = static_cast<qint64>(*extent.declared);

  // Whether the file on disk is still the file we described. Everything above
  // -- the track list, the sizes, the durations -- came from the identification
  // done when it was added, and a file that has been rewritten since makes all
  // of it a description of something else.
  //
  // Length as well as mtime: two writes inside one second share an mtime.
  //
  // Reported, not acted on. Reloading shifts track ids and takes the copy
  // flags, the order and any renames with them, which is a decision rather than
  // a consequence.
  // Not for a file that is still arriving. A download changes every second by
  // definition, and a mark that is always lit is one nobody reads. That case
  // has its own report -- completeness -- which says the same thing better.
  auto identified = session.identifiedAs(session.idFor(&file));
  auto changed    = identified && ((identified->size != extent.onDisk) || (identified->modified != extent.modified));

  object[Q("stale")] = changed && (extent.completeness() == FileExtent::Completeness::Complete);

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
stateObject(Session const &session) {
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

  // The two that are not settings. Whether the destination is already there is a
  // filesystem fact, reported like the source files' sizes are so a front-end can
  // ask before it overwrites; whether splitting is on is derived from which of
  // the split settings hold values.
  global[Q("destinationExists")] = !config.m_destination.isEmpty() && QFileInfo::exists(config.m_destination);
  global[Q("splitting")]         = config.isSplittingEnabled();
  root[Q("global")]              = global;

  QJsonArray files;
  for (auto const &file : config.m_files) {
    files << describeFile(session, *file, false);

    // Appended files are not in m_files, so a front-end walking only that list
    // would not see them at all.
    for (auto const &appended : file->m_appendedFiles)
      files << describeFile(session, *appended, true);
  }
  root[Q("files")] = files;

  QJsonArray tracks;
  for (auto const &track : config.m_tracks) {
    tracks << describeTrack(session, *track);

    for (auto const &appended : track->m_appendedTracks)
      tracks << describeTrack(session, *appended);
  }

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
    for (auto const &attached : file.m_attachedFiles)
      tracks << describeTrack(session, *attached);
  };

  for (auto const &file : config.m_files) {
    attachmentsOf(*file);

    // Appended files carry their own, and mkvmerge is told about them per file --
    // SourceFile::buildMkvmergeOptions recurses into the appended ones and each
    // builds its own `--attachments`.
    for (auto const &appended : file->m_appendedFiles)
      attachmentsOf(*appended);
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

QStringList
stringList(QJsonValue const &value) {
  QStringList list;
  for (auto const &entry : value.toArray())
    list << entry.toString();
  return list;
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

// Reads one framed message. Returns false at end of stream.
bool
readMessage(std::string &body) {
  std::size_t length = 0;
  auto haveLength    = false;

  for (;;) {
    std::string line;
    for (;;) {
      auto ch = std::fgetc(stdin);
      if (ch == EOF)
        return false;
      if (ch == '\n')
        break;
      if (ch != '\r')
        line += static_cast<char>(ch);
    }

    if (line.empty())
      break;

    auto colon = line.find(':');
    if (colon == std::string::npos)
      continue;

    auto name = line.substr(0, colon);
    auto value = line.substr(colon + 1);
    while (!value.empty() && (value.front() == ' '))
      value.erase(value.begin());

    // Header names are case-insensitive, as in HTTP and therefore in LSP. A
    // client built on an HTTP library in another language may well send
    // "content-length", and refusing it looks from the outside like the server
    // hanging: the message is silently ignored and no reply ever comes.
    std::transform(name.begin(), name.end(), name.begin(),
                   [](unsigned char c) { return std::tolower(c); });

    if (name == "content-length") {
      length     = std::strtoul(value.c_str(), nullptr, 10);
      haveLength = true;
    }
  }

  if (!haveLength)
    return false;

  // A sanity cap. Nothing legitimate approaches this, and without it a
  // mistyped header makes the server allocate whatever number was sent before
  // discovering the body is not there.
  constexpr std::size_t maximumMessage = 64 * 1024 * 1024;
  if (length > maximumMessage)
    return false;

  body.assign(length, '\0');
  return length == 0 ? true : (std::fread(body.data(), 1, length, stdin) == length);
}

// Guards stdout. Notifications are written from scan threads while the dispatch
// thread may be writing a reply, and two interleaved payloads are two corrupt
// messages rather than one late one.
std::mutex s_outputMutex;

void
writeMessage(QJsonObject const &message) {
  std::lock_guard<std::mutex> lock{s_outputMutex};

  auto payload = QJsonDocument{message}.toJson(QJsonDocument::Compact);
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
{
}

void
Server::notify(QString const &method,
               QJsonObject const &params) {
  QJsonObject message;
  message[Q("jsonrpc")] = Q("2.0");
  message[Q("method")]  = method;
  message[Q("params")]  = params;
  writeMessage(message);
}

namespace {

bool
mutatesMergeConfiguration(QString const &method) {
  return (method == Q("merge.new"))
      || (method == Q("merge.open"))
      || (method == Q("merge.addFiles"))
      || (method == Q("merge.appendFiles"))
      || (method == Q("merge.removeFiles"))
      || (method == Q("merge.replaceMetadata"))
      || (method == Q("merge.setCopy"))
      || (method == Q("merge.undo"))
      || (method == Q("merge.redo"))
      || (method == Q("merge.set"))
      || (method == Q("merge.setTrack"))
      || (method == Q("merge.moveFiles"))
      || (method == Q("merge.moveTracks"));
}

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

// A direction, said rather than defaulted.
//
// This was `params[Q("direction")].toString() == Q("up")` at both call sites,
// which reads an absent key -- or a misspelled one, or "Up" -- as *down*. So a
// caller that meant up moved the track the other way and was told it worked, and
// a move is an edit rather than a query. The documentation has always listed
// `direction` as required; only the code was generous.
// Takes the word rather than the object, so that the parameter is read where it
// is used: `tests/corpus/rpc.rb` compares the keys each handler reads against the
// ones protocol.md promises, and a read hidden inside a helper is a read it cannot
// see -- it said so the moment this was written the other way.
std::optional<bool>
upwards(QString const &named) {
  if (named == Q("up"))
    return true;
  if (named == Q("down"))
    return false;

  return std::nullopt;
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
Server::dispatch(QString const &method,
                 QJsonObject const &params) {
  QJsonObject result;

  // The worker below owns an immutable snapshot, but allowing the visible
  // configuration to change while that snapshot is being muxed is still a
  // trap: the destination and track choices on screen would no longer describe
  // the file being written. Queries, saving, progress and abort remain usable.
  if (m_session.muxing() && mutatesMergeConfiguration(method))
    return DispatchResult::error(RpcError::InvalidParams, Q("the configuration cannot be changed while a mux is running"));

  if (method == Q("core.hello")) {
    result[Q("protocol")] = PROTOCOL_VERSION;
    result[Q("version")]  = Q(get_version_info("mkvtoolnix-core"));

    // Additive features are announced, never implied by the protocol number,
    // so a partial implementation can declare what it supports and a driver
    // can skip the rest instead of failing it.
    QJsonArray capabilities;
    for (auto const &name : { "merge", "identify", "structure", "options", "jobs", "notifications", "trackEditing", "undo", "languages" })
      capabilities << Q(name);
    result[Q("capabilities")] = capabilities;

    return DispatchResult::ok(result);
  }

  if (method == Q("core.shutdown")) {
    m_shutdown = true;
    return DispatchResult::ok(result);
  }

  if (method == Q("merge.new")) {
    // Optionally with files: "start over from these". A session's opening
    // configuration is not an edit to it -- nothing preceded it to go back to --
    // and this is where a front-end says so. Without it, the files named on a
    // command line arrive through merge.addFiles like any other, and the first
    // undo of a fresh session closes the file you asked for.
    //
    // The same thing merge.open means, by the same mechanism: a starting point
    // is whatever the stack was cleared over.
    auto paths = stringList(params[Q("paths")]);

    QString error;
    auto identified = identifyAll(paths, error);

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

    m_session.refreshIds();
    return DispatchResult::ok(stateObject(m_session));
  }

  if (method == Q("merge.open")) {
    auto path = params[Q("path")].toString();
    if (path.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.open needs a path"));

    // Loaded into a temporary and only adopted on success. Resetting first
    // would mean a front-end that opens a corrupt file loses whatever it had
    // open, which is a bad trade for a mistyped path.
    Merge::MuxConfigPtr loaded;
    try {
      loaded = Merge::MuxConfig::loadSettings(path);
    } catch (Merge::InvalidSettingsX const &) {
      return DispatchResult::error(RpcError::InvalidConfig, Q("invalid settings in %1").arg(path));
    }

    // After the load succeeded, not before it. This is the one thing no record
    // can survive -- every object it names goes -- and clearing it first meant a
    // mistyped path cost the history of the configuration that is still open.
    // It now also means losing the files a record is holding, which are the only
    // copies of anything closed.
    m_session.undo.clear();
    m_session.reset();
    m_session.config = loaded;
    m_session.refreshIds();
    return DispatchResult::ok(stateObject(m_session));
  }

  if (method == Q("merge.save")) {
    auto path = params[Q("path")].toString();
    if (path.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.save needs a path"));

    try {
      m_session.config->save(path);
    } catch (std::exception const &ex) {
      return DispatchResult::error(RpcError::InternalError, Q("saving %1 failed: %2").arg(path).arg(QString::fromUtf8(ex.what())));
    }

    if (!QFileInfo{path}.isFile())
      return DispatchResult::error(RpcError::InternalError, Q("saving %1 failed: no file was written").arg(path));

    result[Q("path")] = path;
    return DispatchResult::ok(result);
  }

  if (method == Q("merge.state"))
    return DispatchResult::ok(stateObject(m_session));

  if (method == Q("merge.measure")) {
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

      // Nothing to learn from a file that already says. mkvmerge writes
      // statistics tags into everything it produces, so its own output is the
      // common case, and reading five gigabytes to arrive at a number already
      // in the header is the one thing this must not do.
      auto states_its_sizes = !file->m_tracks.isEmpty()
        && std::all_of(file->m_tracks.begin(), file->m_tracks.end(), [](auto const &track) {
             return !track->isRegular() || track->m_properties.contains(Q("tag_number_of_bytes"));
           });

      if (states_its_sizes)
        continue;

      auto id   = m_session.idFor(file.get());
      auto path = file->m_fileName;

      // Already measured: the numbers are kept against an id that is never
      // reused, so this is the same file and the same answer. Nothing here
      // checked, and the check above cannot stand in for it -- it reads the
      // track properties, and a finished scan is recorded beside them rather
      // than in them. So every call re-read every file that carries no
      // statistics tags, from the top.
      //
      // The front-end asks after anything that could bring a file in, undo
      // included, and an undo step is usually nothing of the kind: taking back a
      // language re-read every source file in the configuration. Half a minute
      // per eight gigabytes, for a number already in hand.
      //
      // It follows that a file rewritten on disk keeps the numbers taken before
      // the rewrite, where every call used to correct them by accident. That is
      // right, and not merely tolerable: nothing here acts on staleness -- it is
      // reported and left alone, because reloading shifts track ids and takes the
      // copy flags with it, which is a decision rather than a consequence. So the
      // track list, the codecs and the properties are all from before the rewrite
      // too, and re-measuring alone would put the new file's sizes against the old
      // file's tracks. Stale together beats half corrected.
      if (m_session.measured(id))
        continue;

      // Already being scanned: say nothing and start nothing. Two calls in a
      // row used to walk every file twice.
      if (!m_session.beginMeasuring(id))
        continue;

      started.push_back(id);

      // Detached, and holding nothing but two strings. It never touches the
      // session's configuration -- only recordMeasurements, which takes a lock
      // -- so there is nothing here for the dispatch thread to race with.
      m_session.scanThreadStarted();

      std::thread{[this, id, path]() {
        // Last of all, and after everything else this thread touches: it is
        // what shutdown waits for.
        at_scope_exit_c finished([this]() { m_session.scanThreadFinished(); });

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
          m_session.endMeasuring(id);
          return;
        }

        mtx::kax_info_c info;
        // Refused when shutdown is starting, and also when this file was closed
        // while the thread waited its turn -- there is nothing to learn about a
        // file that is no longer in the configuration.
        if (!m_session.scanningWith(&info, id)) {
          auto closed = m_session.abandoned(id);
          m_session.scanningWith(nullptr);
          m_session.endMeasuring(id);

          // Said, because a front-end may have fetched the state between the
          // removal and this moment and be showing a scan that is not running.
          // Not said during shutdown, where there is nobody left to tell.
          if (closed)
            notify(Q("merge.measured"), QJsonObject{
              { Q("file"),   id },
              { Q("tracks"), QJsonObject{} },
              { Q("error"),  Q("the file was closed") },
            });

          return;
        }
        at_scope_exit_c forget([this]() { m_session.scanningWith(nullptr); });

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

        // Nothing escapes a detached thread. An exception leaving one calls
        // std::terminate, which takes the whole core with it -- and a damaged
        // file is exactly the input most likely to throw. The subprocess
        // absorbed that too.
        try {
          if (info.open_and_process_file(path.toStdString()) != mtx::kax_info_c::result_e::succeeded)
            // Aborted counts as not succeeded, and from in here an abort looks
            // exactly like a damaged file. So the reason comes from the session:
            // the walk was stopped because the file was closed, and saying "could
            // not be read" about a file the caller closed on purpose is a lie
            // that would be read as a warning about the file.
            failure = m_session.abandoned(id) ? Q("the file was closed") : Q("the file could not be read");
          else {
            for (auto const &[number, statistics] : info.track_statistics())
              measured[number] = Session::Measurement{ statistics.size, statistics.bitrate(), statistics.num_blocks };

            // Unless the file went while this was finishing -- a walk that beats
            // the abort by a moment must not put the entry back that closing the
            // file just took out. Nothing would ever read it: ids come from a
            // counter that never goes back, so no later file can be told this
            // one's sizes. It would simply sit there for the rest of the session.
            if (!m_session.abandoned(id))
              m_session.recordMeasurements(id, measured);
          }
        } catch (std::exception const &ex) {
          failure = Q("the file could not be read: %1").arg(Q(ex.what()));
        } catch (...) {
          failure = Q("the file could not be read");
        }

        QJsonObject tracks;
        for (auto it = measured.constBegin(); it != measured.constEnd(); ++it)
          tracks[QString::number(it.key())] = QJsonObject{
            { Q("bytes"),   static_cast<qint64>(it->bytes) },
            { Q("bitrate"), static_cast<qint64>(it->bitrate) },
            { Q("blocks"),  static_cast<qint64>(it->blocks) },
          };

        // Out of the set before the notification goes out, so a front-end that
        // asks for the state on hearing it is told the scan has finished. It is
        // also what makes the notification a convenience rather than the only
        // record: a dropped one no longer leaves a spinner turning, because the
        // next state says the file is not being scanned.
        m_session.endMeasuring(id);

        // Sent whether it worked or not. A front-end showing that a scan is
        // running has to be told it stopped, and silence on failure leaves it
        // showing that forever.
        QJsonObject params;
        params[Q("file")]   = id;
        params[Q("tracks")] = tracks;
        if (!failure.isEmpty())
          params[Q("error")] = failure;
        notify(Q("merge.measured"), params);
      }}.detach();
    }

    QJsonObject measurementResult;
    measurementResult[Q("started")] = started;
    return DispatchResult::ok(measurementResult);
  }

  if (method == Q("merge.buildOptions")) {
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

  if (method == Q("identify.file")) {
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
    auto path = params[Q("path")].toString();
    if (path.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("identify.file needs a path"));

    QString error;
    auto file = identifyFile(path, error);
    if (!file)
      return DispatchResult::error(RpcError::IdentifyFailed, Q("%1: %2").arg(path).arg(error));

    // Described from the file itself rather than through the session, since
    // nothing here is added to it and so nothing has an id.
    result[Q("fileName")]  = file->m_fileName;
    result[Q("container")] = file->container();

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

  if (method == Q("merge.addFiles")) {
    // Recorded rather than clearing the stack. A record owns the files it names,
    // so the ones this adds stay alive when an undo takes them out again -- which
    // is what lets a redo put back the same objects, with the ids and the ticks
    // they had, instead of reading them off the disk a second time.
    auto before = Snapshot::of(*m_session.config);
    auto paths = stringList(params[Q("paths")]);
    if (paths.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.addFiles needs paths"));

    QString error;
    auto identified = identifyAll(paths, error);

    if (!identified)
      return DispatchResult::error(RpcError::IdentifyFailed, error);

    openFiles(*m_session.config, *identified);
    m_session.undo.record(identified->size() > 1 ? Q("opening files") : Q("opening a file"), before, *m_session.config);
    m_session.refreshIds();
    return DispatchResult::ok(stateObject(m_session));
  }

  if (method == Q("merge.appendFiles")) {
    auto before = Snapshot::of(*m_session.config);
    // The other half of adding. mkvmerge concatenates an appended file onto the
    // one it is appended to instead of muxing them side by side, which is what
    // people reach for when a recording is split across several files.
    // Absent and unknown are different failures, and saying so is not
    // pedantry: an absent key reads as an empty string, an empty string finds
    // no file, and "no such file: " -- naming nothing -- is what a front-end
    // spelling this key differently got for every append it ever sent. One of
    // those is a bug in the caller's message and the other is a bug in its
    // bookkeeping, and a caller cannot tell them apart from one code.
    auto targetId = params[Q("target")].toString();
    if (targetId.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.appendFiles needs a target"));

    auto target = m_session.file(targetId);
    if (!target)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(targetId));

    // Paths to read, or files already open to move -- one of the two, the same
    // shape merge.setCopy uses for `track` and `tracks`. A request carrying both
    // is refused rather than half honoured: they mean different things about the
    // files that come out the other end (fresh objects, or the same ones), and a
    // caller that sent both has not decided which it wanted.
    auto wantsPaths = params.contains(Q("paths"));
    auto wantsOpen  = params.contains(Q("files"));

    if (wantsPaths && wantsOpen)
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.appendFiles takes paths or files, not both"));

    if (!wantsPaths && !wantsOpen)
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.appendFiles needs paths or files"));

    if (wantsOpen) {
      QList<Merge::SourceFile *> files;

      for (auto const &id : stringList(params[Q("files")])) {
        auto file = m_session.file(id);
        if (!file)
          return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(id));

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

      if (files.isEmpty())
        return DispatchResult::error(RpcError::InvalidParams, Q("merge.appendFiles needs files"));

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
      m_session.undo.record(Q("appending"), before, *m_session.config);
      m_session.refreshIds();
      return DispatchResult::ok(stateObject(m_session));
    }

    auto paths = stringList(params[Q("paths")]);
    if (paths.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.appendFiles needs paths"));

    QString error;
    auto identified = identifyAll(paths, error);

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
    m_session.undo.record(Q("appending"), before, *m_session.config, params[Q("continues")].toBool());
    m_session.refreshIds();
    return DispatchResult::ok(stateObject(m_session));
  }

  if (method == Q("merge.chaptersOf")) {
    // Identification says how many chapters a file has, which is all the merge
    // side ever needed: mkvmerge either copies them or does not. Editing them
    // needs the chapters themselves, and the only way to have them is to open
    // the file -- so this does what mkvextract does, with the same writer.
    auto id = params[Q("file")].toString();
    if (id.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.chaptersOf needs a file"));

    auto file = m_session.file(id);
    if (!file)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(id));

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

  if (method == Q("merge.viewAttachment")) {
    // An attachment's bytes are only in the file, so looking at one means
    // reading it out -- the same shape as merge.chaptersOf. What comes back is a
    // path a front-end can hand to the desktop.
    //
    // The name and the extension are ours, not the file's, and the type is
    // sniffed rather than believed. See mkvtoolnix-core/attachments.h: on every
    // desktop the handler is chosen by the extension, so writing the extension
    // ourselves is the only thing that makes the allowlist mean anything.
    auto id = params[Q("track")].toString();
    if (id.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.viewAttachment needs a track"));

    auto into = params[Q("into")].toString();
    if (into.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.viewAttachment needs a directory to write into"));

    auto track = m_session.track(id);
    if (!track)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));

    if (!track->isAttachment())
      return DispatchResult::error(RpcError::InvalidParams, Q("%1 is not an attachment").arg(id));

    auto file = track->m_file;
    if (!file)
      return DispatchResult::error(RpcError::UnknownObject, Q("%1 belongs to no file").arg(id));

    // The UID first, because it does not depend on iteration order; the ordinal
    // is what identification counted, for the files that carry no UID -- see
    // tests/test-0420matroska_attachment_no_fileuid.rb.
    auto uid     = track->m_properties.value(Q("uid")).toULongLong();
    auto ordinal = static_cast<uint64_t>(std::max<int64_t>(track->m_id, 0));

    QString error;
    auto viewable = extractAttachment(file->m_fileName, uid, ordinal, into, error);

    if (!viewable)
      return DispatchResult::error(RpcError::IdentifyFailed, error);

    result[Q("path")]  = viewable->path;
    result[Q("kind")]  = viewable->kind;
    result[Q("bytes")] = static_cast<double>(viewable->bytes);
    return DispatchResult::ok(result);
  }

  if (method == Q("merge.editTags")) {
    // A tags row reports a count, so seeing what is in it means reading the file --
    // the same shape as merge.chaptersOf and merge.viewAttachment. What comes back
    // is a path a front-end can hand to a viewer, written read-only because nothing
    // reads it back.
    auto id = params[Q("track")].toString();
    if (id.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("%1 needs a track").arg(method));

    auto into = params[Q("into")].toString();
    if (into.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("%1 needs a directory to write into").arg(method));

    auto row = m_session.track(id);
    if (!row)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));

    auto global = row->isType(Merge::TrackType::GlobalTags);
    if (!global && !row->isType(Merge::TrackType::Tags))
      return DispatchResult::error(RpcError::InvalidParams, Q("%1 is not a tags row").arg(id));

    auto file = row->m_file;
    if (!file)
      return DispatchResult::error(RpcError::UnknownObject, Q("%1 belongs to no file").arg(id));

    // A tags row is identified by the *track id* it belongs to, and a tag targets
    // that track's KaxTrackUID. Both come from identification, so the mapping is a
    // lookup among the file's own tracks rather than a second read of the file.
    //
    // Nothing for the global row: those tags are the ones no track claims.
    std::optional<uint64_t> uid;

    if (!global) {
      for (auto const &track : file->m_tracks)
        if (track->isRegular() && (track->m_id == row->m_id)) {
          uid = track->m_properties.value(Q("uid")).toULongLong();
          break;
        }

      if (!uid)
        return DispatchResult::error(RpcError::UnknownObject,
                                     Q("%1 names tags for a track that is not in the file").arg(id));
    }

    // Named after the row rather than after the file, because one file has several
    // and they would otherwise overwrite each other in the same directory.
    auto leaf = global ? Q("tags-global") : Q("tags-%1").arg(row->m_id);

    QString error;
    auto written = writeTagsXml(file->m_fileName, uid, into, leaf, error);

    if (!written)
      return DispatchResult::error(RpcError::IdentifyFailed, error);

    result[Q("path")] = written->path;
    return DispatchResult::ok(result);
  }

  if (method == Q("merge.unappendFiles")) {
    auto before = Snapshot::of(*m_session.config);

    // The one operation the Qt GUI has no counterpart for, and the reason it is
    // here: without it a front-end has to close the file and open it again, which
    // reads it off the disk a second time and gives back a different object --
    // new ids, the selections a newly added file gets, nothing left of what a
    // scan measured. This moves it, so none of that is lost.
    auto ids = stringList(params[Q("files")]);
    if (ids.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.unappendFiles needs files"));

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

    m_session.undo.record(files.size() > 1 ? Q("un-appending files") : Q("un-appending"), before, *m_session.config);
    m_session.refreshIds();
    return DispatchResult::ok(stateObject(m_session));
  }

  if (method == Q("merge.removeFiles")) {
    auto before = Snapshot::of(*m_session.config);
    // `files`, as the documentation promises and as every other method here
    // names the objects it acts on -- `tracks`, `paths`, `target`. It read
    // `ids` while the front-end sent `files`, and an untyped bag makes that
    // silent: an absent key is an empty list, an empty list removes nothing,
    // and the reply is a successful state with the file still in it. Empty is
    // refused now for the same reason -- asking to remove nothing is a bug in
    // the caller, and a no-op that answers ok is how this hid.
    auto ids = stringList(params[Q("files")]);
    if (ids.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.removeFiles needs files"));

    QVector<Merge::SourceFile *> files;

    for (auto const &id : ids) {
      auto file = m_session.file(id);
      if (!file)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(id));
      files << file;
    }

    removeFiles(*m_session.config, files);

    // The record owns what left, so the objects are still there -- closed, not
    // destroyed -- and an undo puts back the file that was closed rather than a
    // fresh reading of the same path. Its id, its ticks and what a scan learned
    // about it all come back with it.
    m_session.undo.record(files.size() > 1 ? Q("closing files") : Q("closing a file"), before, *m_session.config,
                          params[Q("continues")].toBool());
    m_session.refreshIds();
    return DispatchResult::ok(stateObject(m_session));
  }

  if (method == Q("merge.replaceMetadata")) {
    auto id = params[Q("track")].toString();
    if (id.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.replaceMetadata needs a track"));

    if (!params[Q("path")].isString())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.replaceMetadata needs a path"));

    auto row = m_session.track(id);
    if (!row)
      return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));

    auto slot = metadataReplacementSlot(*m_session.config, *row);
    if (!slot)
      return DispatchResult::error(RpcError::InvalidParams, Q("%1 is not a chapters or tags row").arg(id));

    auto path = params[Q("path")].toString();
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
      if (row->m_tags == *slot)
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
    m_session.undo.record(path.isEmpty() ? Q("restoring metadata") : Q("editing metadata"), before,
                          *m_session.config);

    return DispatchResult::ok(stateObject(m_session));
  }

  if (method == Q("merge.setCopy")) {
    // One track or many. Many because a front-end's "keep or drop every tags
    // row" is one decision, and sending it as one call is what makes it one
    // thing to undo rather than twenty-five.
    // Named, rather than an empty id standing in for a missing key. Without
    // this the fallback produced a list holding one empty string, which failed
    // the lookup below as "no such track: " -- naming nothing, and telling a
    // caller its bookkeeping was wrong when its message was.
    if (!params.contains(Q("track")) && !params.contains(Q("tracks")))
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.setCopy needs a track or tracks"));

    QList<Merge::Track *> tracks;
    auto named = params.contains(Q("tracks")) ? stringList(params[Q("tracks")]) : QStringList{params[Q("track")].toString()};

    for (auto const &id : named) {
      auto track = m_session.track(id);
      if (!track)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));
      tracks << track;
    }

    if (tracks.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.setCopy needs a track"));

    // Said, not assumed. `toBool()` on an absent key is false, so a request that
    // named a track and forgot to say what to do with it *unticked* the track --
    // an edit nobody asked for, answered as though they had. A value that is not
    // a boolean is the same mistake with a different spelling: `"true"` reads as
    // false here.
    if (!params[Q("copy")].isBool())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.setCopy needs copy to be true or false"));

    auto before = Snapshot::of(*m_session.config);
    auto copy   = params[Q("copy")].toBool();

    // The applied value is returned rather than assumed: asking for true on a
    // track whose parent is excluded yields false, and a front-end that
    // assumed otherwise would show a tick the configuration does not have.
    QJsonArray applied;
    for (auto const &track : tracks) {
      auto slot = metadataReplacementSlot(*m_session.config, *track);
      if (slot && !track->m_tags.isEmpty()) {
        // The marker is the edited value; the target slot is whether it is
        // active. Toggling copy moves only the latter. The edit itself survives
        // until the explicit restore operation (Ctrl+U in the TUI) clears it.
        if (copy)
          *slot = track->m_tags;
        else if (*slot == track->m_tags)
          slot->clear();

        // Never copy the embedded row beside the edit, active or parked.
        setMuxThis(*track, false);
        applied.append(copy);
        continue;
      }

      applied.append(setMuxThis(*track, copy));
    }

    // `continues` because a document edit can change copy beside ordinary track
    // properties. The front-end is the only thing that knows those calls came
    // from one saved document.
    m_session.undo.record(tracks.size() > 1 ? Q("copying") : Q("copy"), before, *m_session.config,
                          params[Q("continues")].toBool());

    // The suffix follows what is going in. Dropping the video from a film leaves
    // an audio file, and mkvtoolnix calls that `.mka` -- Tab::onMuxThisChanged
    // re-derives the destination for exactly this reason, and until now this
    // side did it only when files arrived, so a configuration muxed to `.mkv`
    // whatever was left in it.
    //
    // The same call `merge.addFiles` makes, so the same rule decides: nothing is
    // touched if the destination is one the user typed, or if the settings say
    // not to derive one at all.
    applyDestination(*m_session.config,
                     computeDestination(*m_session.config, m_session.config->m_destination, false,
                                        DestinationEnv::defaults()));

    result[Q("applied")] = applied.size() == 1 ? applied.first() : QJsonValue{applied};
    return DispatchResult::ok(result);
  }

  if ((method == Q("merge.undo")) || (method == Q("merge.redo"))) {
    auto moved = method == Q("merge.undo") ? m_session.undo.undo(*m_session.config)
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

  if (method == Q("merge.globalSchema")) {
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

  if (method == Q("merge.set")) {
    auto key    = params[Q("key")].toString();
    auto before = Snapshot::of(*m_session.config);

    QString error;
    auto applied = setGlobalProperty(*m_session.config, key, params[Q("value")], error);

    if (!applied)
      return DispatchResult::error(RpcError::InvalidParams, error);

    // Recorded, which globals were not originally. `continues` for the same
    // reason every other property method has it: a saved document can contain
    // globals and track properties, and the front-end is the only thing that
    // knows those calls were one gesture.
    m_session.undo.record(Q("edit"), before, *m_session.config, params[Q("continues")].toBool());

    result[Q("key")]   = key;
    // The stored value, which is not always the one sent: a language is
    // normalised, and an enum comes back as its canonical name.
    result[Q("value")] = *applied;
    return DispatchResult::ok(result);
  }

  if (method == Q("prefs.fileTypes")) {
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

  if (method == Q("prefs.languages")) {
    // Searched rather than listed: there are 8,783 of them, and half a megabyte
    // of JSON at startup to serve the session that opens a picker is not a
    // trade worth making. See languages.h.
    auto limit = params.contains(Q("limit")) ? params[Q("limit")].toInt() : 40;

    result[Q("languages")] = languagesMatching(params[Q("query")].toString(), std::max(1, limit));
    return DispatchResult::ok(result);
  }

  if (method == Q("merge.trackSchema")) {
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

  if (method == Q("merge.setTrack")) {
    QList<Merge::Track *> tracks;

    for (auto const &id : stringList(params[Q("tracks")])) {
      auto track = m_session.track(id);
      if (!track)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));
      tracks << track;
    }

    if (tracks.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.setTrack needs tracks"));

    auto before  = Snapshot::of(*m_session.config);
    auto outcome = setTrackProperties(tracks, params[Q("props")].toObject());

    if (!outcome.error.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, outcome.error);

    // After the refusal, so a request that changed nothing leaves no step. The
    // stack drops a no-op edit of its own accord, but a refused request never
    // reaches it at all.
    //
    // `continues` for the same reason a drag has it, and for a case the others
    // cannot cover: one call sets one value across many tracks, so twenty tracks
    // with twenty *different* values is twenty calls, and undoing them one at a
    // time is not undoing what the caller did. Which run of calls is one gesture
    // is the caller's to know -- editing a whole column somewhere else and
    // handing back the result is one, twenty keystrokes are twenty.
    m_session.undo.record(Q("edit"), before, *m_session.config, params[Q("continues")].toBool());

    // Reported per track, and as what was applied rather than what was asked.
    QJsonArray applied, skipped;

    for (auto const &one : outcome.outcomes)
      if (one.skippedReason.isEmpty()) {
        auto object = one.applied;
        object[Q("id")] = m_session.idFor(one.track);
        applied << object;

      } else {
        QJsonObject object;
        object[Q("id")]     = m_session.idFor(one.track);
        object[Q("reason")] = one.skippedReason;
        skipped << object;
      }

    result[Q("applied")] = applied;
    result[Q("skipped")] = skipped;
    // Included so one round trip suffices: the caller replaces its mirror from
    // the reply instead of following up with merge.state.
    result[Q("state")]   = stateObject(m_session);
    return DispatchResult::ok(result);
  }

  if (method == Q("merge.canDrop")) {
    // A query, not an attempt. A front-end asks before offering the move, so
    // it can grey the option out rather than let a user try and be refused --
    // which is the whole reason drop_rules returns a reason instead of a bool.
    QList<Merge::Track *> selected;
    for (auto const &id : stringList(params[Q("tracks")])) {
      auto track = m_session.track(id);
      if (!track)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));
      selected << track;
    }

    // An absent or empty target means the root: "make these top-level".
    Merge::Track *target = nullptr;
    auto targetId        = params[Q("target")].toString();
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

  if (method == Q("merge.moveFiles")) {
    auto before = Snapshot::of(*m_session.config);
    // `files`, and refused when empty -- see merge.removeFiles for what the
    // other spelling cost.
    auto ids = stringList(params[Q("files")]);
    if (ids.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.moveFiles needs files"));

    auto up = upwards(params[Q("direction")].toString());
    if (!up)
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.moveFiles needs a direction of up or down"));

    QList<Merge::SourceFile *> files;
    for (auto const &id : ids) {
      auto file = m_session.file(id);
      if (!file)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such file: %1").arg(id));
      files << file;
    }

    moveFilesUpOrDown(*m_session.config, files, *up);

    // A move destroys nothing, but it reorders the list a record holds, so it is
    // recorded like any other edit -- and `continues` folds a drag into one step,
    // as it does for tracks.
    m_session.undo.record(Q("moving a file"), before, *m_session.config, params[Q("continues")].toBool());
    m_session.refreshIds();
    return DispatchResult::ok(stateObject(m_session));
  }

  if (method == Q("merge.moveTracks")) {
    QList<Merge::Track *> tracks;

    for (auto const &id : stringList(params[Q("tracks")])) {
      auto track = m_session.track(id);
      if (!track)
        return DispatchResult::error(RpcError::UnknownObject, Q("no such track: %1").arg(id));
      tracks << track;
    }

    if (tracks.isEmpty())
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.moveTracks needs tracks"));

    auto up = upwards(params[Q("direction")].toString());
    if (!up)
      return DispatchResult::error(RpcError::InvalidParams, Q("merge.moveTracks needs a direction of up or down"));

    auto before = Snapshot::of(*m_session.config);
    moveTracksUpOrDown(*m_session.config, tracks, *up);
    m_session.undo.record(Q("reorder"), before, *m_session.config, params[Q("continues")].toBool());

    m_session.refreshIds();
    return DispatchResult::ok(stateObject(m_session));
  }

  if (method == Q("merge.run")) {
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
      return DispatchResult::error(RpcError::InvalidParams, Q("a mux is already running"));

    m_session.scanThreadStarted();

    std::thread{[this, config]() {
      at_scope_exit_c finished([this]() {
        m_session.endMuxing();
        m_session.scanThreadFinished();
      });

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
        auto outcome = runMux(*config, callbacks);

        params[Q("status")]   = describeMuxStatus(outcome.status);
        params[Q("exitCode")] = outcome.exitCode;
        params[Q("warnings")] = static_cast<int>(outcome.warnings);
        params[Q("errors")]   = static_cast<int>(outcome.errors);

      } catch (std::exception const &error) {
        // An exception here would otherwise cross a thread boundary and take
        // the process with it, which is what a detached thread does with one.
        params[Q("status")] = Q("failed");
        params[Q("error")]  = Q(error.what());
      }

      // Last, and always: a front-end that never hears this shows a progress
      // bar forever. The state says `muxing` as well, so a dropped
      // notification is a missed refresh rather than a stuck screen.
      notify(Q("merge.finished"), params);
    }}.detach();

    result[Q("started")] = true;
    return DispatchResult::ok(result);
  }

  if (method == Q("merge.abort")) {
    if (!m_session.muxing())
      return DispatchResult::error(RpcError::InvalidParams, Q("nothing is running"));

    m_session.stopMuxing();
    result[Q("stopping")] = true;
    return DispatchResult::ok(result);
  }

  if (method == Q("jobs.list")) {
    JobQueue queue;
    queue.load();

    QJsonArray jobs;
    for (auto const &job : queue.jobs())
      jobs << describeJob(*job);
    result[Q("jobs")] = jobs;
    return DispatchResult::ok(result);
  }

  if (method == Q("jobs.add")) {
    JobQueue queue;
    queue.load();

    auto job = queue.add(m_session.config,
                         params[Q("description")].toString(),
                         params[Q("startNow")].toBool());
    queue.save();

    return DispatchResult::ok(describeJob(*job));
  }

  if (method == Q("jobs.remove")) {
    JobQueue queue;
    queue.load();

    auto uuid = QUuid::fromString(params[Q("uuid")].toString());
    if (!queue.remove(uuid))
      return DispatchResult::error(RpcError::UnknownObject, Q("no such job: %1").arg(params[Q("uuid")].toString()));

    queue.save();
    result[Q("removed")] = params[Q("uuid")].toString();
    return DispatchResult::ok(result);
  }

  if (method == Q("jobs.runPending")) {
    JobQueue queue;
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
    queue.save();
    return DispatchResult::ok(result);
  }

  if (method == Q("merge.validate")) {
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

  return DispatchResult::error(RpcError::MethodNotFound, Q("unknown method: %1").arg(method));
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

  auto outcome = dispatch(method, request[Q("params")].toObject());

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
  m_session.stopScanning();

  return 0;
}

}
