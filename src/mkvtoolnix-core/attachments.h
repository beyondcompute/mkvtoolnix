/*
   mkvtoolnix-core — headless front-end support

   Writing one of a file's attachments out, so a front-end can hand it to the
   desktop to look at.

   Identification reports an attachment's name, declared type and size, which is
   all the merge side needs -- mkvmerge either copies it or does not. Looking at
   one means getting its bytes, and they are only in the file. kax_analyzer_c
   finds the KaxAttachments element the same way extract/attachments.cpp does.

   ## Nothing about an attachment is trustworthy

   Its name and its declared MIME type are both arbitrary bytes written by
   whoever built the file, which is not the person running this. Two consequences,
   and they are the whole reason this is not four lines of code:

   - The name cannot be used to build a path. `../../../.ssh/authorized_keys` is
     a legal KaxFileName, and we would be *writing* to it. So the name we write
     is ours, assembled from characters we chose, and the only thing taken from
     theirs is a run of `[A-Za-z0-9_-]` -- no separator, no dot, nothing that
     could compose into a traversal or a second extension.

   - The declared type cannot be believed either, so it is not consulted. A
     `.command` file that calls itself `font/ttf` would pass any check that
     trusted the container. The bytes are sniffed instead, and the extension is
     derived from what they *are*.

   That second point is the one worth keeping hold of: on every desktop the
   handler is chosen by the extension, so writing the extension ourselves is what
   makes the allowlist real. It stops being a filter that something might slip
   through and becomes a construction -- we can only ever produce a kind we
   decided to produce. `kindOf` refusing something is the same statement as
   `extensionFor` having nothing to return for it.

   ## Read-only, deliberately

   The file written here is a copy nothing will read back. Someone who marks up
   an attached PDF and saves would otherwise be writing to a temporary file that
   is going to be reaped, with no error at any point and the work simply gone.
   Written 0444 so the application refuses the save and says why.

   That is also the line between the two verbs a front-end offers: an editor
   handover is a round trip and its file is writable, and this is one way and its
   file is not.
*/

#pragma once

#include "common/common_pch.h"

#include <QString>
#include <QByteArray>

namespace mtx::gui::Merge {
class Track;
}

namespace mtx::gui::Core {

/// An attachment written out: where it went, and what it turned out to be.
struct Viewable {
  /// The full path written, under a name of our making.
  QString path;

  /// What the bytes actually are -- one of the kinds `kindOf` names, never the
  /// type the file declared.
  QString kind;

  uint64_t bytes{};
};

/// What these bytes are, or empty for anything we will not hand to a desktop.
///
/// An allowlist by recognition: fonts, the common still images, PDF, and plain
/// text. Everything else answers empty, including the many things that would be
/// perfectly safe -- being unable to name a kind is not a claim that it is
/// dangerous, only that we have nothing to say about it.
///
/// Text is the one kind with no signature, so it is the one decided rather than
/// recognised: valid UTF-8, and no NUL or stray control byte. HTML and shell
/// scripts are also valid UTF-8, which is exactly why this returns `text/plain`
/// and the extension written is `.txt` -- the desktop then shows the source
/// instead of running it.
QString kindOf(unsigned char const *data, std::size_t size);

/// The extension to write for a kind, with its dot. Empty for an empty kind, so
/// that "we do not name this" and "we will not write this" are one answer.
QString extensionFor(QString const &kind);

/// The part of an attachment's own name that is safe to build a path from.
///
/// A run of `[A-Za-z0-9_-]`, at most 40 of them, or empty. Kept only so the
/// window title says something recognisable; nothing depends on it, and a name
/// that filters away entirely is not an error.
QString safeStem(QString const &name);

/// Writes one attachment into `into` and says what it wrote.
///
/// `uid` is the KaxFileUID, which is the identity to prefer: it does not depend
/// on iteration order or on which attachments a reader thought valid. Files
/// without one exist -- see tests/test-0420matroska_attachment_no_fileuid.rb --
/// so `ordinal` is the 1-based position identification counted, used when `uid`
/// is zero.
///
/// `namePrefix` is a safe filename prefix supplied by the caller. A sanitized
/// display name and the detected extension are appended to it.
///
/// Answers nothing and sets `error` when the file cannot be read, the attachment
/// is not there, or its bytes are not a kind we hand over. The last of those is
/// a refusal rather than a failure, and the message says so, because a front-end
/// has to tell the user which of the two happened.
std::optional<Viewable> extractAttachment(QString const &fileName,
                                          uint64_t uid,
                                          uint64_t ordinal,
                                          QString const &into,
                                          QString const &namePrefix,
                                          QString &error,
                                          bool *notFoundInContainer = nullptr);

/// Extracts an embedded attachment track from Matroska directly, falling back
/// to `mkvmerge` remuxing for non-Matroska containers (MP4/FLAC/OGG/ASS) and
/// Matroska Vorbis-comment `METADATA_BLOCK_PICTURE` attachments.
std::optional<Viewable> extractEmbeddedAttachment(Merge::Track const &track,
                                                  QString const &into,
                                                  QString const &namePrefix,
                                                  QString &error);

/// Returns true only when `track` is an image attachment on a Matroska file
/// that carries a Vorbis stream (which may expose cover art without KaxAttachments).
bool mayBeVorbisPictureAttachment(Merge::Track const &track);

/// Extracts raw bytes of an embedded Matroska attachment directly to `destPath`
/// with normal user-writable permissions (without MIME sniffing or rewriting).
bool extractRawAttachment(QString const &fileName,
                          uint64_t uid,
                          uint64_t ordinal,
                          QString const &destPath,
                          QString &error,
                          bool *notFoundInContainer = nullptr);

std::optional<Viewable> viewAttachmentFile(QString const &fileName, QString const &into, QString &error);
std::optional<Viewable> viewAttachmentData(QByteArray const &bytes, QString const &into, QString &error);

}
