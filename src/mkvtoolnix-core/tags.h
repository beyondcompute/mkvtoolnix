/*
   mkvtoolnix-core — headless front-end support

   Writing one tags row out as XML, to be looked at.

   Identification reports a tags row's count because that is all muxing needs:
   mkvmerge either copies the tags or does not. A table needs the values too. Seeing
   them means reading the file, which is what mkvextract's tags mode does
   (extract/tags.cpp) -- and every piece it uses is in mtxcommon, which this binary
   already links. This module performs that one filtered read for both state and the
   editor.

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

   ## Written to be edited

   There were two of these for a while: one read-only, for looking at a row through
   whatever the desktop opens XML with, and one writable for editing. The first is
   gone. Once a row can be *edited* in a terminal editor, a second key that only
   shows it is a second key for strictly less -- and the read-only argument
   ("nothing reads this copy back") stopped being true the moment something did.

   So this writes a plain file, and what uses it afterwards is `--global-tags` or a
   track's `tags` property, both of which are paths mkvmerge reads.
*/

#pragma once

#include "common/common_pch.h"

#include <QJsonArray>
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

/// Reads the displayable name/value pairs belonging to one tags row.
///
/// This is the read half shared by state and the editor: state keeps the result
/// in its per-file cache, while `writeTagsXml` serializes the same filtered row.
/// Statistics and the TrackUID supplied by mkvmerge are omitted in both cases.
std::optional<QJsonArray> readTagValues(QString const &fileName,
                                        std::optional<uint64_t> trackUid,
                                        QString &error,
                                        std::optional<uint64_t> trackNumber = std::nullopt);

/// Writes the tags of one row, or says why not.
///
/// `trackUid` is the track the row is about; nothing means the file's own tags, the
/// ones no track claims. `trackNumber` is an optional fallback (Matroska
/// `KaxTrackNumber`) used when looking up `A_VORBIS` `CodecPrivate` comments,
/// including when `KaxTrackUID` is omitted. `leaf` names the file without its
/// extension, so a front-end chooses something recognisable and this chooses nothing.
///
/// Answers nothing and sets `error` when the file cannot be read or holds no tags
/// for that row. "None" is an error here and not an empty document, unlike
/// `readChapters`: a row exists because identification counted entries in it, so
/// finding none means this looked in the wrong place.
enum class TagExportStatus {
  Ok,
  NoAuthoredTags,
  Error,
};

std::optional<Tagged> writeTagsXml(QString const &fileName,
                                   std::optional<uint64_t> trackUid,
                                   QString const &into,
                                   QString const &leaf,
                                   QString &error,
                                   TagExportStatus *status = nullptr,
                                   std::optional<uint64_t> trackNumber = std::nullopt);

/// Serializes identification-supplied simple tags (for non-Matroska containers
/// such as MP4, FLAC, and OGG) to an editable Matroska tags XML file.
std::optional<Tagged> writeSimpleTagsXml(QList<std::pair<QString, QString>> const &entries,
                                         QString const &into,
                                         QString const &leaf,
                                         QString &error);

}
