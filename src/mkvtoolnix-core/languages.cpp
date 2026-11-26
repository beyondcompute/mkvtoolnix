#include "common/common_pch.h"

#include <QJsonObject>

#include "common/bcp47.h"
#include "common/iso639.h"
#include "common/qt.h"
#include "mkvtoolnix-core/languages.h"
#include "mkvtoolnix-gui/util/settings.h"

namespace mtx::gui::Core {

namespace {

// What the configuration would store for this entry, rather than the code the
// list happens to be keyed by: language_c normalises, so the three-letter "ger"
// becomes "de" the moment it is set. Offering the un-normalised form would show
// a value that changes as soon as it is chosen.
QString
tagFor(mtx::iso639::language_t const &language) {
  auto parsed = mtx::bcp47::language_c::parse(language.alpha_3_code);

  return parsed.is_valid() ? Q(parsed.format()) : Q(language.alpha_3_code);
}

}

namespace {

// How well an entry answers the query. Lower is better.
//
// Without this a substring match is all that separates "ru" from every language
// whose English name happens to contain those two letters -- Aruba, Peru,
// Nauru -- and Russian arrives somewhere in the middle of them. Someone typing
// a code is naming a language, not searching for one, so an exact code wins
// outright and a prefix beats an appearance anywhere.
int
rankOf(QString const &tag,
       QString const &name,
       QString const &alpha3,
       QString const &term,
       QString const &needle) {
  if ((tag == needle) || (alpha3 == needle) || (!term.isEmpty() && (term == needle)))
    return 0;

  if (tag.startsWith(needle) || alpha3.startsWith(needle) || (!term.isEmpty() && term.startsWith(needle)))
    return 1;

  if (name.startsWith(needle))
    return 2;

  // A word of it: "old" should find "Old English" without ranking it beside
  // every language with "old" buried in the middle of a word.
  for (auto const &word : name.split(QChar::Space))
    if (word.startsWith(needle))
      return 3;

  if (name.contains(needle))
    return 4;

  return 5;
}

struct Scored {
  int rank{};
  bool common{};
  QString tag, name;
};

}

QJsonArray
languagesMatching(QString const &query,
                  int limit) {
  auto const &common = Util::Settings::get().m_oftenUsedLanguages;
  auto needle        = query.trimmed().toLower();

  QList<Scored> found;

  for (auto const &language : mtx::iso639::g_languages) {
    // Deprecated codes are still readable in a file that has one, and still
    // wrong to offer for a new one.
    if (language.is_deprecated)
      continue;

    auto tag    = tagFor(language);
    auto name   = Q(language.english_name);
    auto alpha3 = Q(language.alpha_3_code);
    auto term   = Q(language.terminology_abbrev);
    auto often  = common.contains(alpha3) || common.contains(tag) || (!term.isEmpty() && common.contains(term));

    // Nothing typed means the shortlist and nothing else. Padding it out with
    // the first forty of eight thousand offers a page nobody was looking for,
    // and with a list this long typing is the interface -- the shortlist exists
    // so the common cases need no typing at all.
    if (needle.isEmpty()) {
      if (often)
        found << Scored{0, true, tag, name};
      continue;
    }

    // Matched against the code as well as the name: someone who knows "jpn"
    // or ISO 639-2/T "deu" should not have to remember the English name.
    auto rank = rankOf(tag.toLower(), name.toLower(), alpha3.toLower(), term.toLower(), needle);
    if (rank == 5)
      continue;

    found << Scored{rank, often, tag, name};
  }

  // Rank first, then the ones you use, then alphabetically. Commonness is a
  // tie-break rather than the first sort: someone who typed an exact code has
  // named a language, and burying it under a shortlist it is not on would be
  // answering a different question.
  std::stable_sort(found.begin(), found.end(), [](Scored const &a, Scored const &b) {
    if (a.rank != b.rank)
      return a.rank < b.rank;
    if (a.common != b.common)
      return a.common;
    return a.name < b.name;
  });

  QJsonArray languages;

  for (auto const &entry : found) {
    if (languages.size() >= limit)
      break;

    QJsonObject object;
    object[Q("tag")]    = entry.tag;
    object[Q("name")]   = entry.name;
    object[Q("common")] = entry.common;
    languages << object;
  }

  return languages;
}

}
