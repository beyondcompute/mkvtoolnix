/*
   mkvtoolnix-core — headless front-end support

   Reading the chapters out of a Matroska file.

   Identification reports how many chapters a file has and nothing else -- a
   count is all the merge side ever needed, because mkvmerge either copies them
   or does not. A front-end that wants to *edit* them needs the chapters
   themselves, and the only way to get them is to open the file, which is what
   mkvextract does (extract/chapters.cpp).

   kax_analyzer_c finds the element; everything under it is in mtxcommon, which
   this binary already links. Writing them back needs nothing at all: mkvmerge
   reads seven chapter formats, so an edited file is handed over through the
   existing `chapters` global as `--chapters <path>`.

   ## Flattened, not filtered

   mtx::chapters::write_simple() is what mkvextract uses and it is not what a
   front-end offering to edit wants. It skips a chapter that is hidden or
   disabled, never descends into a nested one, and keeps one name per chapter --
   so a file with three chapters comes back with one, and the other two are gone
   with nothing said. Measured on a nested file: entries=1 against held=3.

   This walks all of them and says what each one is, so a front-end can present
   every chapter as an editable line and record beside it what saving would cost.
   Flat is still flat -- the structure cannot survive a format that has no way to
   express it -- but a chapter is not silently dropped.

   Facts rather than prose: what to *say* about a nested chapter is the
   front-end's, in its own words. See "Screen vocabulary" in tui-rust/ARCHITECTURE.md.
*/

#pragma once

#include "common/common_pch.h"

#include <QList>
#include <QString>

namespace mtx::gui::Core {

/// One chapter, as a flat list can hold it.
struct Chapter {
  /// The start, formatted the way the simple format writes it --
  /// `00:00:00.000`. Formatted here rather than as a number, so that what a
  /// front-end writes into a file is what mkvmerge's own writer would have
  /// written, down to the truncation: the format carries milliseconds and a
  /// chapter timestamp is nanoseconds.
  QString at;

  /// The first name it has, or empty. mkvextract substitutes an en dash for a
  /// nameless chapter; that is a presentation decision and is left to whoever
  /// is presenting.
  QString name;

  /// The other names it carries, one per language, which a flat list cannot
  /// hold. `language` is a BCP-47 tag.
  struct Named {
    QString language, name;
  };
  QList<Named> alsoCalled;

  /// The name of the chapter this one sits inside, when it sits inside one.
  /// Empty at the top level.
  QString nestedUnder;

  /// Which edition it came from, counted from zero. A file with more than one
  /// edition cannot be flattened without losing which was which.
  unsigned int edition{};

  bool hidden{}, disabled{};
};

/// Every chapter in a file, in timestamp order.
///
/// Ordered rather than in document order, because a flat list is read as a
/// sequence and a nested chapter's timestamp falls between its parent's and the
/// next one's. The same sort write_simple does.
struct Chapters {
  QList<Chapter> chapters;

  /// How many editions the file holds. More than one means the flattening lost
  /// something no comment can put back.
  unsigned int editions{};
};

/// Reads them, or says why not.
///
/// `error` is set only when the file could not be read. A file with no chapters
/// answers successfully with an empty list: "there are none" is an answer, and
/// making it an error would leave a front-end unable to tell it from a failure --
/// and starting a new set of chapters begins exactly there.
std::optional<Chapters> readChapters(QString const &fileName, QString &error);

}
