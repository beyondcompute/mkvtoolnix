#include "common/common_pch.h"

#include <matroska/KaxSemantic.h>

#include <QDir>
#include <QFile>
#include <QJsonObject>

#include "common/codec.h"
#include "common/container.h"
#include "common/content_decoder.h"
#include "common/ebml.h"
#include "common/kax_analyzer.h"
#include "common/memory.h"
#include "common/mm_io_x.h"
#include "common/mm_proxy_io.h"
#include "common/mm_write_buffer_io.h"
#include "common/qt.h"
#include "common/tags/tags.h"
#include "common/tags/vorbis.h"
#include "common/xml/ebml_tags_converter.h"
#include "mkvtoolnix-core/tags.h"

namespace mtx::gui::Core {

namespace {

// Keeps the tags belonging to one row and deletes the rest.
//
// The mirror of `mtx::tags::remove_track_tags`, walking the same list and reading
// the same element -- written out rather than composed from it because that one
// removes a UID and this one keeps one, and there is no combination of removals
// that means "keep only this".
//
// `wanted` empty is the file's own tags: the ones whose target names no track. A
// tag with no <Targets> at all counts as one of those, which is what mkvmerge
// writes for a global tag.
unsigned int
keepOnly(libmatroska::KaxTags &tags,
         bool isTrackRow,
         std::optional<uint64_t> wanted) {
  auto idx  = 0u;
  auto kept = 0u;

  while (idx < tags.ListSize()) {
    auto element = tags[idx];
    auto tag     = dynamic_cast<libmatroska::KaxTag *>(element);

    if (tag) {
      auto uids = mtx::tags::track_uid_targets(*tag);
      auto all_tracks = mtx::includes(uids, uint64_t{0});
      auto matches = !isTrackRow ? uids.empty()
                                 : (all_tracks || (wanted && mtx::includes(uids, *wanted)));

      if (matches) {
        if (wanted && (all_tracks || (uids.size() > 1)))
          mtx::tags::set_track_uid_target(*tag, *wanted);

        ++kept;
        ++idx;
        continue;
      }
    }

    tags.Remove(idx);
    delete element;
  }

  return kept;
}

// Takes out what the editor should not be shown, and what it must not have to
// retype. Both are put back by mkvmerge rather than carried through here, which is
// what makes this a smaller document rather than a lossy one.
//
// Statistics first, because it needs the targets it is about to lose.
void
hideWhatMkvmergeSupplies(libmatroska::KaxTags &tags,
                         std::optional<uint64_t> trackUid) {
  // BPS, DURATION, NUMBER_OF_FRAMES and the _STATISTICS_ trio: mkvmerge writes
  // these into everything it produces and recomputes them for the output, so an
  // edited file that leaves them out loses nothing. Measured: a tags file with none
  // of them came back out of a mux with all of them.
  //
  // Which names count is read from the file's own `_STATISTICS_TAGS` rather than
  // listed here -- that is what `remove_track_statistics` is for, and it works on
  // <Simple> elements, so an authored tag sharing a <Tag> with them survives.
  mtx::tags::remove_track_statistics(&tags, trackUid);

  auto idx = 0u;

  while (idx < tags.ListSize()) {
    auto tag = dynamic_cast<libmatroska::KaxTag *>(tags[idx]);

    if (!tag) {
      ++idx;
      continue;
    }

    if (auto targets = find_child<libmatroska::KaxTagTargets>(tag); targets) {
      // The UID goes, because mkvmerge sets it from the option the file is handed
      // to: `--tags 0:file` attaches the tags to track 0 and writes the UID itself,
      // and `--global-tags` targets nothing by definition. Measured, with a document
      // carrying no <Targets> at all.
      //
      // Everything *else* in <Targets> stays. A TargetTypeValue, an EditionUID, a
      // ChapterUID or an AttachmentUID says something the option cannot say, and
      // dropping one would be this deciding that a file's tagging is simpler than it
      // is. So the element goes only when the UID was all it held.
      for (auto at = 0u; at < targets->ListSize();) {
        if (!dynamic_cast<libmatroska::KaxTagTrackUID *>((*targets)[at])) {
          ++at;
          continue;
        }

        delete (*targets)[at];
        targets->Remove(at);
      }

      if (targets->ListSize() == 0)
        for (auto at = 0u; at < tag->ListSize(); ++at)
          if ((*tag)[at] == targets) {
            delete targets;
            tag->Remove(at);
            break;
          }
    }

    // A <Tag> that held nothing but statistics is now an empty one. Dropped rather
    // than shown, because an empty Tag is a puzzle rather than a thing to edit.
    auto simples = 0u;
    for (auto const &child : *tag)
      if (dynamic_cast<libmatroska::KaxTagSimple *>(child))
        ++simples;

    if (simples == 0) {
      tags.Remove(idx);
      delete tag;
      continue;
    }

    ++idx;
  }
}

// Reads Vorbis comments stored in `A_VORBIS` `CodecPrivate` packet 1, which
// mkvmerge surfaces as a Matroska track tags row even when no `KaxTags`
// element exists in the container (common in `.webm` files).
std::shared_ptr<libmatroska::KaxTags>
readVorbisCodecPrivateTags(kax_analyzer_c &analyzer,
                           std::optional<uint64_t> trackUid,
                           std::optional<uint64_t> trackNumber) {
  if (!trackUid && !trackNumber)
    return {};

  auto tracksElement = analyzer.read_all(EBML_INFO(libmatroska::KaxTracks));
  auto tracks        = std::dynamic_pointer_cast<libmatroska::KaxTracks>(tracksElement);
  if (!tracks)
    return {};

  libmatroska::KaxTrackEntry *matched{};
  for (auto const &child : *tracks) {
    auto entry = dynamic_cast<libmatroska::KaxTrackEntry *>(child);
    if (!entry)
      continue;

    auto entryUid = find_child<libmatroska::KaxTrackUID>(entry);
    auto entryNum = find_child<libmatroska::KaxTrackNumber>(entry);

    if (trackUid && entryUid) {
      if ((entryUid->GetValue() == *trackUid)
          && (!trackNumber || !entryNum || (entryNum->GetValue() == *trackNumber))) {
        matched = entry;
        break;
      }
      continue;
    }

    if (trackNumber && (!trackUid || !entryUid) && entryNum && (entryNum->GetValue() == *trackNumber)) {
      matched = entry;
      break;
    }
  }

  if (!matched || (find_child_value<libmatroska::KaxCodecID>(*matched) != MKV_A_VORBIS))
    return {};

  auto codecPrivate = find_child<libmatroska::KaxCodecPrivate>(*matched);
  if (!codecPrivate || !codecPrivate->GetSize())
    return {};

  content_decoder_c decoder{*matched};
  if (!decoder.is_ok())
    return {};

  auto privateData = memory_c::clone(codecPrivate->GetBuffer(), codecPrivate->GetSize());
  decoder.reverse(privateData, CONTENT_ENCODING_SCOPE_CODECPRIVATE);
  if (!privateData)
    return {};

  std::vector<memory_cptr> headers;
  try {
    headers = unlace_memory_xiph(privateData);
  } catch (...) {
    return {};
  }

  if (headers.size() < 2)
    return {};

  auto comments = mtx::tags::parse_vorbis_comments_from_packet(*headers[1]);
  if (!comments.valid())
    return {};

  auto converted = mtx::tags::from_vorbis_comments(comments);
  if (!converted.m_track_tags && !converted.m_album_tags)
    return {};

  auto tags = mtx::tags::merge(converted.m_track_tags, converted.m_album_tags);
  if (!tags)
    return {};

  if (trackUid)
    for (auto const &child : *tags)
      if (auto tag = dynamic_cast<libmatroska::KaxTag *>(child); tag)
        mtx::tags::set_track_uid_target(*tag, *trackUid);

  return tags;
}

std::shared_ptr<libmatroska::KaxTags>
readTagsRow(QString const &fileName,
            std::optional<uint64_t> trackUid,
            QString &error,
            TagExportStatus *status = nullptr,
            std::optional<uint64_t> trackNumber = std::nullopt) {
  auto setStatus = [status](TagExportStatus value) {
    if (status)
      *status = value;
  };
  setStatus(TagExportStatus::Error);
  try {
    auto analyzer = std::make_shared<kax_analyzer_c>(to_utf8(fileName));

    // Tags are a level-1 element reached through the meta seek. Fast mode does
    // not walk clusters, so showing one row does not read the media payload.
    auto ok = analyzer->set_parse_mode(kax_analyzer_c::parse_mode_fast)
                .set_open_mode(libebml::MODE_READ)
                .set_throw_on_error(true)
                .process();

    if (!ok) {
      error = Q("%1 could not be read").arg(fileName);
      return {};
    }

    auto const isTrackRow = trackUid.has_value() || trackNumber.has_value();

    auto element    = analyzer->read_all(EBML_INFO(libmatroska::KaxTags));
    auto tags       = std::dynamic_pointer_cast<libmatroska::KaxTags>(element);
    auto vorbisTags = isTrackRow ? readVorbisCodecPrivateTags(*analyzer, trackUid, trackNumber)
                                 : std::shared_ptr<libmatroska::KaxTags>{};

    if (!tags && !vorbisTags) {
      error = Q("%1 has no tags").arg(fileName);
      setStatus(TagExportStatus::NoAuthoredTags);
      return {};
    }

    auto kept = 0u;
    if (tags) {
      mtx::tags::convert_old(*tags);
      kept = keepOnly(*tags, isTrackRow, trackUid);
    }

    if (vorbisTags) {
      for (auto const &child : *vorbisTags)
        if (dynamic_cast<libmatroska::KaxTag *>(child))
          ++kept;
      tags = mtx::tags::merge(tags, vorbisTags);
    }

    hideWhatMkvmergeSupplies(*tags, trackUid);

    auto remainingTags = 0u;
    for (auto const &child : *tags)
      if (dynamic_cast<libmatroska::KaxTag *>(child))
        ++remainingTags;

    if (kept == 0) {
      error = Q("there are no tags for that row in %1").arg(fileName);
      setStatus(TagExportStatus::NoAuthoredTags);
      return {};
    }

    if (remainingTags == 0) {
      error = Q("this row only contains auto-generated statistics tags — there are no tags for that row to edit in %1").arg(fileName);
      setStatus(TagExportStatus::NoAuthoredTags);
      return {};
    }

    setStatus(TagExportStatus::Ok);
    return tags;

  } catch (mtx::mm_io::exception const &ex) {
    error = Q("%1 could not be opened: %2").arg(fileName).arg(Q(ex.what()));

  } catch (mtx::kax_analyzer_x const &ex) {
    error = Q("%1 is not a Matroska file this can read: %2").arg(fileName).arg(Q(ex.what()));

  } catch (std::exception const &ex) {
    error = Q("%1 could not be read: %2").arg(fileName).arg(Q(ex.what()));

  } catch (...) {
    error = Q("%1 could not be read").arg(fileName);
  }

  return {};
}

}

std::optional<QJsonArray>
readTagValues(QString const &fileName,
              std::optional<uint64_t> trackUid,
              QString &error,
              std::optional<uint64_t> trackNumber) {
  auto tags = readTagsRow(fileName, trackUid, error, nullptr, trackNumber);
  if (!tags)
    return {};

  QJsonArray values;
  std::function<void(libebml::EbmlMaster &)> appendValues;
  appendValues = [&values, &appendValues](libebml::EbmlMaster &master) {
    for (auto child : master) {
      if (auto simple = dynamic_cast<libmatroska::KaxTagSimple *>(child))
        values.append(QJsonObject{
          { Q("name"),  Q(mtx::tags::get_simple_name(*simple))  },
          { Q("value"), Q(mtx::tags::get_simple_value(*simple)) },
        });

      if (auto nested = dynamic_cast<libebml::EbmlMaster *>(child))
        appendValues(*nested);
    }
  };
  appendValues(*tags);

  return values;
}

// Rewrites the file without the byte order mark and without the DOCTYPE comment.
//
// Read back and rewritten rather than filtered on the way out, because the writer
// takes an `mm_io_c` and belongs to mkvextract: bending it would change what
// `mkvextract tags` produces, and this document is the one that wanted changing.
bool
stripped(QString const &path,
         QString &error) {
  QFile file{path};

  if (!file.open(QIODevice::ReadOnly)) {
    error = Q("could not read back %1").arg(path);
    return false;
  }

  auto text = file.readAll();
  file.close();

  if (text.startsWith("\xef\xbb\xbf"))
    text.remove(0, 3);

  // The whole line, and the newline after it, so nothing is left where it was.
  static QByteArray const s_doctype{"<!-- <!DOCTYPE Tags SYSTEM \"matroskatags.dtd\"> -->\n"};
  if (auto at = text.indexOf(s_doctype); at >= 0)
    text.remove(at, s_doctype.size());

  if (!file.open(QIODevice::WriteOnly | QIODevice::Truncate)) {
    error = Q("could not rewrite %1").arg(path);
    return false;
  }

  auto written = file.write(text);
  file.close();

  if (written != text.size()) {
    error = Q("only %1 of %2 bytes could be rewritten to %3").arg(written).arg(text.size()).arg(path);
    return false;
  }

  return true;
}

std::optional<Tagged>
writeTagsXml(QString const &fileName,
             std::optional<uint64_t> trackUid,
             QString const &into,
             QString const &leaf,
             QString &error,
             TagExportStatus *status,
             std::optional<uint64_t> trackNumber) {
  auto setStatus = [status](TagExportStatus value) {
    if (status)
      *status = value;
  };
  setStatus(TagExportStatus::Error);

  try {
    TagExportStatus readStatus = TagExportStatus::Error;
    auto tags = readTagsRow(fileName, trackUid, error, &readStatus, trackNumber);
    if (!tags) {
      setStatus(readStatus);
      return {};
    }

    if (!QDir{}.mkpath(into)) {
      error = Q("could not make the directory %1").arg(into);
      return {};
    }

    auto path = QDir{into}.filePath(leaf + Q(".xml"));

    // Removed first, so editing the same row twice starts from the file rather than
    // from whatever was left in the buffer last time.
    QFile::remove(path);

    {
      // Scoped, so the writer is flushed and closed before the file is read back
      // below.
      auto out = mm_write_buffer_io_c::open(to_utf8(path), 128 * 1024);
      mtx::xml::ebml_tags_converter_c::write_xml(*tags, *out);
    }

    // Two things the shared writer adds that this document has no use for. It is
    // mkvextract's writer and mkvextract wants both, so they come off here rather
    // than out of it.
    //
    // The byte order mark, which is invisible until it is not: it shows up in a
    // diff, in a git status and in editors that do not hide it, and mkvmerge does not
    // need it (measured).
    //
    // And the commented-out DOCTYPE, which is a comment -- nothing parses it -- and
    // points at a DTD nobody has. Keeping it was once justified by this document
    // being byte-identical to `mkvextract tags`, which stopped being true the moment
    // the statistics and the UID were left out. An argument that outlives its
    // premise is worth re-checking, and this one did not survive it.
    //
    // `<?xml version="1.0"?>` stays: not needed either, and one conventional line
    // that says what the file is.
    if (!stripped(path, error))
      return {};

    setStatus(TagExportStatus::Ok);
    return Tagged{path};

  } catch (mtx::mm_io::exception const &ex) {
    error = Q("%1 could not be opened: %2").arg(fileName).arg(Q(ex.what()));
    return {};

  } catch (mtx::kax_analyzer_x const &ex) {
    error = Q("%1 is not a Matroska file this can read: %2").arg(fileName).arg(Q(ex.what()));
    return {};

  // Nothing may escape: this runs on the dispatch thread, and an exception leaving
  // it takes the session with it. A damaged file is exactly the input that reaches
  // here, so the catch-all is the point rather than a formality.
  } catch (std::exception const &ex) {
    error = Q("%1 could not be read: %2").arg(fileName).arg(Q(ex.what()));
    return {};

  } catch (...) {
    error = Q("%1 could not be read").arg(fileName);
    return {};
  }
}

std::optional<Tagged>
writeSimpleTagsXml(QList<std::pair<QString, QString>> const &entries,
                   QString const &into,
                   QString const &leaf,
                   QString &error) {
  if (entries.isEmpty()) {
    error = Q("there are no tags for that row");
    return {};
  }

  try {
    libmatroska::KaxTags tags;
    auto *tag = new libmatroska::KaxTag;
    tag->PushElement(*new libmatroska::KaxTagTargets);
    for (auto const &[name, value] : entries) {
      auto *simple = new libmatroska::KaxTagSimple;
      mtx::tags::set_simple(*simple, to_utf8(name), to_utf8(value));
      tag->PushElement(*simple);
    }
    tags.PushElement(*tag);

    if (!QDir{}.mkpath(into)) {
      error = Q("could not make the directory %1").arg(into);
      return {};
    }

    auto path = QDir{into}.filePath(leaf + Q(".xml"));
    QFile::remove(path);

    {
      auto out = mm_write_buffer_io_c::open(to_utf8(path), 128 * 1024);
      mtx::xml::ebml_tags_converter_c::write_xml(tags, *out);
    }

    if (!stripped(path, error))
      return {};

    return Tagged{path};

  } catch (std::exception const &ex) {
    error = Q("could not write tags: %1").arg(Q(ex.what()));
    return {};
  } catch (...) {
    error = Q("could not write tags");
    return {};
  }
}

}
