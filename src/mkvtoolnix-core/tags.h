/*
   mkvtoolnix-core — headless front-end support

   Writing one tags row out as XML, to be looked at.

   A tags row in the table reports a count and nothing else, because a count is all
   muxing needs: mkvmerge either copies the tags or does not. Seeing what is in them
   means reading the file, which is what mkvextract's tags mode does
   (extract/tags.cpp) -- and every piece it uses is in mtxcommon, which this binary
   already links.

   ## One row, not the whole file

   `mkvextract tags` writes every tag in one document: the file's own tags and each
   track's, together under one <Tags> root, told apart only by whether a <Targets>
   carries a <TrackUID>. That is right for extracting and wrong here, because the
   table has a row per set -- "global tags" and "tags for t0" are different rows, and
   a key pressed on one of them that showed both would be describing something the
   reader did not point at.

   So this filters, the same way `mtx::tags::remove_track_tags` filters, and against
   the same element: a track's row keeps the tags whose target names its UID, and the
   global row keeps the ones with no UID at all.

   The UID is not the row's id. A tags row is identified by the *track id* it belongs
   to -- mkvmerge's numbering within the file -- while a tag targets the track's
   KaxTrackUID. Identification reports both, so the mapping is a lookup among the
   file's own tracks rather than a second read of the file.

   ## Read-only, like an attachment

   Nothing reads this copy back. It is the one-way half of the handover -- see
   `attachments.h`, which says the same thing at more length -- so it is written 0444
   and someone who edits it in the viewer is told by the viewer rather than losing
   the work silently.

   Whether tags should be *editable* is undecided and this does not decide it. XML is
   miserable to hand-edit and there is no simple format to fall back on, unlike
   chapters; being able to look at what a file holds is what tells anybody whether
   that is worth solving. See the tags entry in tui-rust/todo.txt.
*/

#pragma once

#include "common/common_pch.h"

#include <QString>

namespace mtx::gui::Core {

/// A tags document written out.
///
/// The path and nothing else. A count was here and is not: identification already
/// reports one for the row, and it counts <Simple> elements where this counted
/// <Tag>. Two numbers for one row, both true and disagreeing -- "2 entries" in the
/// table beside "1 tag" in the message. The row's own count is the one to trust
/// because it is the one already on screen.
struct Tagged {
  QString path;
};

/// Writes the tags of one row, or says why not.
///
/// `trackUid` is the track the row is about; nothing means the file's own tags, the
/// ones no track claims. `leaf` names the file without its extension, so a front-end
/// chooses something recognisable and this chooses nothing.
///
/// Answers nothing and sets `error` when the file cannot be read or holds no tags
/// for that row. "None" is an error here and not an empty document, unlike
/// `readChapters`: a row exists because identification counted entries in it, so
/// finding none means this looked in the wrong place.
std::optional<Tagged> writeTagsXml(QString const &fileName,
                                   std::optional<uint64_t> trackUid,
                                   QString const &into,
                                   QString const &leaf,
                                   QString &error);

}
