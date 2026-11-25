#include "common/common_pch.h"

#include <matroska/KaxSemantic.h>

#include <algorithm>

#include "common/chapters/chapters.h"
#include "common/ebml.h"
#include "common/kax_analyzer.h"
#include "common/mm_io_x.h"
#include "common/qt.h"
#include "common/strings/utf8.h"
#include "common/timestamp.h"
#include "mkvtoolnix-core/chapters.h"

namespace mtx::gui::Core {

namespace {

// The simple format's timestamp, from writer.cpp:83. Kept in one expression so
// that what this answers and what mkvmerge's own writer produces cannot come to
// disagree about, say, whether the hour is padded.
QString
formatted(timestamp_c const &at) {
  return Q(fmt::format("{0:02}:{1:02}:{2:02}.{3:03}", at.to_h(), at.to_m() % 60, at.to_s() % 60, at.to_ms() % 1000));
}

struct TimedChapter {
  uint64_t startNs{};
  Chapter chapter;
};

// One atom and everything inside it.
//
// Deliberately unlike handle_atom() in writer.cpp, which returns early on a
// hidden or disabled atom and does not recurse. Both of those are why a nested
// file comes back with a chapter in it and two missing.
void
collect(libmatroska::KaxChapterAtom const &atom,
        unsigned int edition,
        QString const &parent,
        QList<TimedChapter> &into) {
  auto startNs = find_child_value<libmatroska::KaxChapterTimeStart>(atom);
  Chapter chapter;

  chapter.at          = formatted(timestamp_c::ns(startNs));
  chapter.edition     = edition;
  chapter.nestedUnder = parent;
  chapter.hidden      = find_child_value<libmatroska::KaxChapterFlagHidden>(atom) != 0;
  chapter.disabled    = find_child_value<libmatroska::KaxChapterFlagEnabled>(atom, 1llu) != 1;

  // Every name, not the first. The first is the one a flat list can hold and the
  // rest are what it costs, so both halves have to be here for a front-end to
  // say so.
  for (auto const &child : atom) {
    auto display = dynamic_cast<libmatroska::KaxChapterDisplay const *>(child);
    if (!display)
      continue;

    auto ietf     = find_child_value<libmatroska::KaxChapLanguageIETF>(*display);
    auto language = mtx::bcp47::language_c::parse(
      !ietf.empty() ? ietf : find_child_value<libmatroska::KaxChapterLanguage>(*display, "eng"s));
    auto named    = Q(to_utf8(find_child_value<libmatroska::KaxChapterString>(*display)));

    if (chapter.name.isEmpty() && !named.isEmpty())
      chapter.name = named;
    else if (!named.isEmpty())
      chapter.alsoCalled << Chapter::Named{ Q(language.format()), named };
  }

  into << TimedChapter{ startNs, chapter };

  // Inside it, named after it: "was nested under X" is the only trace the
  // structure leaves once the list is flat, so the parent has to be the name
  // rather than an index into a list the front-end is about to re-order.
  // Preserve nesting even through a nameless parent by falling back to its
  // ancestor name or formatted start time.
  auto nextParent = !chapter.name.isEmpty() ? chapter.name
                  : !parent.isEmpty()       ? parent
                  :                           chapter.at;
  for (auto const &child : atom)
    if (auto nested = dynamic_cast<libmatroska::KaxChapterAtom const *>(child); nested)
      collect(*nested, edition, nextParent, into);
}

}

std::optional<Chapters>
readChapters(QString const &fileName,
             QString &error) {
  try {
    auto analyzer = std::make_shared<kax_analyzer_c>(to_utf8(fileName));

    // The same three settings mkvextract uses (extract/mkvextract.cpp:46), with
    // the fast parse mode: chapters are in the segment's meta seek, so there is
    // no reason to walk the clusters -- and walking them would turn a keystroke
    // into a pass over gigabytes.
    auto ok = analyzer->set_parse_mode(kax_analyzer_c::parse_mode_fast)
                .set_open_mode(libebml::MODE_READ)
                .set_throw_on_error(true)
                .process();

    if (!ok) {
      error = Q("%1 could not be read").arg(fileName);
      return {};
    }

    auto element  = analyzer->read_all(EBML_INFO(libmatroska::KaxChapters));
    auto chapters = dynamic_cast<libmatroska::KaxChapters *>(element.get());

    Chapters answer;

    // No chapters is not a failure. A front-end offering to write some starts
    // from an empty list, which is exactly this.
    if (!chapters)
      return answer;

    // The country codes in older files are not valid languages, and they would
    // otherwise be carried through into what this answers. mkvextract fixes them
    // first, for the same reason (extract/chapters.cpp:41).
    mtx::chapters::fix_country_codes(*chapters);

    QList<TimedChapter> timed;
    for (auto const &child : *chapters) {
      auto edition = dynamic_cast<libmatroska::KaxEditionEntry const *>(child);
      if (!edition)
        continue;

      for (auto const &entry : *edition)
        if (auto atom = dynamic_cast<libmatroska::KaxChapterAtom const *>(entry); atom)
          collect(*atom, answer.editions, {}, timed);

      ++answer.editions;
    }

    // In numeric timestamp order (handling >= 100h cleanly), because a flat list
    // is read as a sequence: a nested chapter starts between its parent and the
    // next one, and leaving it after its parent's siblings would put it in the
    // wrong place. The same sort write_simple does.
    std::stable_sort(timed.begin(), timed.end(),
                     [](TimedChapter const &left, TimedChapter const &right) { return left.startNs < right.startNs; });

    answer.chapters.reserve(timed.size());
    for (auto &entry : timed)
      answer.chapters << std::move(entry.chapter);

    return answer;

  } catch (mtx::mm_io::exception const &ex) {
    error = Q("%1 could not be opened: %2").arg(fileName).arg(Q(ex.what()));
    return {};

  } catch (mtx::kax_analyzer_x const &ex) {
    error = Q("%1 is not a Matroska file this can read: %2").arg(fileName).arg(Q(ex.what()));
    return {};

  // Nothing may escape: this runs on the dispatch thread, and an exception
  // leaving it takes the session with it. A damaged file is exactly the input
  // most likely to throw something unexpected.
  } catch (std::exception const &ex) {
    error = Q("%1 could not be read: %2").arg(fileName).arg(Q(ex.what()));
    return {};

  } catch (...) {
    error = Q("%1 could not be read").arg(fileName);
    return {};
  }
}

}
