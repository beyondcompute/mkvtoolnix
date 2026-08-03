/*
   mkvtoolnix-core — the language vocabulary, searched

   A front-end offering a language cannot invent the list: there are 8,783 of
   them (common/iso639_language_list.cpp, auto-generated), and which of those are
   worth showing first is a preference the GUI already keeps
   (Util::Settings::m_oftenUsedLanguages).

   Searched here rather than sent whole and filtered there. The list is half a
   megabyte of JSON, which is a startup cost paid by every session to serve the
   one that opens the picker -- and the ordering rule, "the ones you use first",
   is the kind of thing that belongs on this side anyway.

   The tag returned is the tag that would be stored: each is round-tripped
   through language_c so the picker cannot offer "ger" and have the
   configuration come back saying "de".
*/

#pragma once

#include "common/common_pch.h"

#include <QJsonArray>
#include <QString>

namespace mtx::gui::Core {

/// Languages whose tag or English name contains `query`, case-insensitively.
///
/// An empty query is the shortlist -- what the GUI calls the often-used ones --
/// so a picker has something to show before anything is typed.
QJsonArray languagesMatching(QString const &query, int limit);

}
