#include "common/common_pch.h"

#include <matroska/KaxSemantic.h>

#include <QDir>
#include <QFile>

#include "common/ebml.h"
#include "common/kax_analyzer.h"
#include "common/mm_io_x.h"
#include "common/mm_proxy_io.h"
#include "common/mm_write_buffer_io.h"
#include "common/qt.h"
#include "common/tags/tags.h"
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
         std::optional<uint64_t> wanted) {
  auto idx  = 0u;
  auto kept = 0u;

  while (idx < tags.ListSize()) {
    auto element = tags[idx];
    auto tag     = dynamic_cast<libmatroska::KaxTag *>(element);

    if (tag) {
      std::optional<uint64_t> targeted;

      if (auto targets = find_child<libmatroska::KaxTagTargets>(tag); targets)
        if (auto uid = find_child<libmatroska::KaxTagTrackUID>(targets); uid)
          targeted = uid->GetValue();

      if (targeted == wanted) {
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

}

std::optional<Tagged>
writeTagsXml(QString const &fileName,
             std::optional<uint64_t> trackUid,
             QString const &into,
             QString const &leaf,
             QString &error) {
  try {
    auto analyzer = std::make_shared<kax_analyzer_c>(to_utf8(fileName));

    // The same three settings readChapters uses, and the fast parse mode for the
    // same reason: tags are a level-1 element reached through the meta seek, so
    // there is nothing in the clusters to want and walking them would turn a
    // keystroke into a pass over gigabytes.
    auto ok = analyzer->set_parse_mode(kax_analyzer_c::parse_mode_fast)
                .set_open_mode(libebml::MODE_READ)
                .set_throw_on_error(true)
                .process();

    if (!ok) {
      error = Q("%1 could not be read").arg(fileName);
      return {};
    }

    auto element = analyzer->read_all(EBML_INFO(libmatroska::KaxTags));
    auto tags    = dynamic_cast<libmatroska::KaxTags *>(element.get());

    if (!tags) {
      error = Q("%1 has no tags").arg(fileName);
      return {};
    }

    // Old-style tags become current ones first, as mkvextract does
    // (extract/tags.cpp reaches the same converter): a file written by an older
    // muxer would otherwise come out as XML nothing reads back.
    mtx::tags::convert_old(*tags);

    auto kept = keepOnly(*tags, trackUid);
    if (kept == 0) {
      error = Q("there are no tags for that row in %1").arg(fileName);
      return {};
    }

    if (!QDir{}.mkpath(into)) {
      error = Q("could not make the directory %1").arg(into);
      return {};
    }

    auto path = QDir{into}.filePath(leaf + Q(".xml"));

    // Removed first, because what is written is read-only: looking at the same row
    // twice would otherwise fail to open it the second time.
    QFile::remove(path);

    {
      // Scoped, so the writer is flushed and closed before the permissions change
      // below -- a file still open for writing is not one to make read-only.
      auto out = mm_write_buffer_io_c::open(to_utf8(path), 128 * 1024);
      mtx::xml::ebml_tags_converter_c::write_xml(*tags, *out);
    }

    QFile::setPermissions(path, QFileDevice::ReadOwner | QFileDevice::ReadGroup | QFileDevice::ReadOther);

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

}
