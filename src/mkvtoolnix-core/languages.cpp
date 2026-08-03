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

QJsonArray
languagesMatching(QString const &query,
                  int limit) {
  auto const &common = Util::Settings::get().m_oftenUsedLanguages;
  auto needle        = query.trimmed().toLower();

  QJsonArray shortlist, rest;

  for (auto const &language : mtx::iso639::g_languages) {
    // Deprecated codes are still readable in a file that has one, and still
    // wrong to offer for a new one.
    if (language.is_deprecated)
      continue;

    auto tag  = tagFor(language);
    auto name = Q(language.english_name);

    // Matched against the code as well as the name: someone who knows "jpn"
    // should not have to remember that it is spelled Japanese.
    if (!needle.isEmpty()
        && !tag.toLower().contains(needle)
        && !name.toLower().contains(needle)
        && !QString::fromStdString(language.alpha_3_code).contains(needle))
      continue;

    QJsonObject object;
    object[Q("tag")]  = tag;
    object[Q("name")] = name;

    auto often = common.contains(Q(language.alpha_3_code)) || common.contains(tag);
    object[Q("common")] = often;

    (often ? shortlist : rest) << object;
  }

  // The ones you use first, then everything else. Within each the list's own
  // order, which is alphabetical by English name.
  //
  // Nothing typed means nothing but the shortlist. Padding it out to the limit
  // with the first forty entries of eight thousand offers a page of languages
  // nobody was looking for, and with a list this long typing is the interface --
  // the shortlist is there so that the common cases need no typing at all.
  if (!needle.isEmpty())
    for (auto const &entry : rest) {
      if (shortlist.size() >= limit)
        break;
      shortlist << entry;
    }

  while (shortlist.size() > limit)
    shortlist.removeLast();

  return shortlist;
}

}
