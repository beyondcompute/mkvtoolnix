#include "common/common_pch.h"

#include <matroska/KaxAttached.h>
#include <matroska/KaxAttachments.h>
#include <matroska/KaxSemantic.h>

#include <QDir>
#include <QBuffer>
#include <QFile>
#include <QFileInfo>
#include <QProcess>
#include <QTemporaryDir>
#include <QTemporaryFile>

#include "common/ebml.h"
#include "common/kax_analyzer.h"
#include "common/mm_io_x.h"
#include "common/qt.h"
#include "mkvtoolnix-core/attachments.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/settings.h"

namespace mtx::gui::Core {

namespace {

bool
starts(unsigned char const *data,
       std::size_t size,
       std::initializer_list<unsigned char> const &magic) {
  if (size < magic.size())
    return false;

  return std::equal(magic.begin(), magic.end(), data);
}

// Whether every byte is part of a well-formed UTF-8 sequence, and none of them
// is a control byte a text file has no business carrying.
//
// Hand-written rather than handed to Qt: `QStringDecoder` is Qt 6 only and this
// source builds against both, and a validator that exists on one of the two is
// the kind of thing that compiles here and refuses every attachment somewhere
// else. Twenty lines is cheaper than that.
//
// Overlong forms and surrogates are rejected along with the obviously malformed,
// because "it decodes to something" is not the question -- the question is
// whether this is a text file, and a text file does not contain those.
bool
utf8Text(unsigned char const *data,
         std::size_t size) {
  for (std::size_t at = 0; at < size; ) {
    auto byte = data[at];

    if (byte < 0x80) {
      // NUL is the one byte no text file has, and it is the cheapest tell that
      // something binary has been declared as text. The other C0 controls go
      // too, minus the three that appear in real text.
      if ((byte == 0x00) || ((byte < 0x20) && (byte != '\t') && (byte != '\n') && (byte != '\r')))
        return false;

      ++at;
      continue;
    }

    auto length     = 0u;
    auto codepoint  = 0u;

    if ((byte & 0xe0) == 0xc0) {
      length    = 2;
      codepoint = byte & 0x1f;
    } else if ((byte & 0xf0) == 0xe0) {
      length    = 3;
      codepoint = byte & 0x0f;
    } else if ((byte & 0xf8) == 0xf0) {
      length    = 4;
      codepoint = byte & 0x07;
    } else
      return false;

    if ((at + length) > size)
      return false;

    for (auto further = 1u; further < length; ++further) {
      auto next = data[at + further];
      if ((next & 0xc0) != 0x80)
        return false;

      codepoint = (codepoint << 6) | (next & 0x3f);
    }

    // Overlong, a surrogate half, or past the last code point there is.
    if (   ((length == 2) && (codepoint < 0x80))
        || ((length == 3) && (codepoint < 0x800))
        || ((length == 4) && (codepoint < 0x10000))
        || ((codepoint >= 0xd800) && (codepoint <= 0xdfff))
        || (codepoint > 0x10ffff))
      return false;

    at += length;
  }

  return true;
}

// The attachment matching a uid, or the one at an ordinal when the uid is zero.
//
// The ordinal counts the same attachments identification counted: mkvmerge
// reports every KaxAttached it finds, in document order, from one. Counted here
// rather than trusting the list index so that the two cannot disagree if one of
// them ever starts skipping something.
libmatroska::KaxAttached *
attachmentIn(libmatroska::KaxAttachments &attachments,
             uint64_t uid,
             uint64_t ordinal) {
  uint64_t counted = 0;
  libmatroska::KaxAttached *ordinalFallback{};

  for (auto const &element : attachments) {
    auto attached = dynamic_cast<libmatroska::KaxAttached *>(element);
    if (!attached)
      continue;

    ++counted;

    auto storedUid = find_child_value<libmatroska::KaxFileUID>(*attached);

    if ((uid != 0) && (storedUid == uid))
      return attached;

    if ((counted == ordinal) && ((uid == 0) || (storedUid == 0)))
      ordinalFallback = attached;
  }

  return ordinalFallback;
}

bool
brandAt(unsigned char const *data,
        std::size_t offset,
        char const (&brand)[5]) {
  return std::equal(data + offset, data + offset + 4, brand);
}

// ISO BMFF still-image brands (ISO/IEC 23008-12 HEIF/HEIC and AVIF).
//
// Only still-image major brands are accepted so container-generic MP4/MOV video
// files (isom, mp42, qt  , ...) are never misclassified even if a compatible
// brand lists mif1 or heic. For structural brands (mif1, miaf), compatible
// brands disambiguate HEIC vs AVIF vs generic HEIF.
QString
isoBmffImageKind(unsigned char const *data,
                 std::size_t size) {
  if ((size < 16) || !brandAt(data, 4, "ftyp"))
    return {};

  auto boxSize = (static_cast<uint32_t>(data[0]) << 24)
               | (static_cast<uint32_t>(data[1]) << 16)
               | (static_cast<uint32_t>(data[2]) << 8)
               |  static_cast<uint32_t>(data[3]);
  if ((boxSize < 16) || (boxSize > size) || ((boxSize % 4) != 0))
    return {};

  if (brandAt(data, 8, "heic") || brandAt(data, 8, "heix"))
    return Q("image/heic");
  if (brandAt(data, 8, "avif") || brandAt(data, 8, "avis"))
    return Q("image/avif");
  if (brandAt(data, 8, "heim") || brandAt(data, 8, "heis") || brandAt(data, 8, "avic"))
    return Q("image/heif");

  if (brandAt(data, 8, "mif1") || brandAt(data, 8, "miaf")) {
    auto sawHeic = false;
    auto sawMif1 = brandAt(data, 8, "mif1");

    for (std::size_t offset = 16; offset < boxSize; offset += 4) {
      if (brandAt(data, offset, "avif") || brandAt(data, offset, "avis"))
        return Q("image/avif");
      if (brandAt(data, offset, "heic") || brandAt(data, offset, "heix"))
        sawHeic = true;
      else if (brandAt(data, offset, "mif1"))
        sawMif1 = true;
    }

    if (sawHeic)
      return Q("image/heic");
    if (sawMif1)
      return Q("image/heif");
  }

  return {};
}

uint16_t
be16(unsigned char const *data,
     std::size_t offset) {
  return static_cast<uint16_t>((static_cast<uint16_t>(data[offset]) << 8)
                               | static_cast<uint16_t>(data[offset + 1]));
}

uint32_t
be32(unsigned char const *data,
     std::size_t offset) {
  return (static_cast<uint32_t>(data[offset]) << 24)
       | (static_cast<uint32_t>(data[offset + 1]) << 16)
       | (static_cast<uint32_t>(data[offset + 2]) << 8)
       |  static_cast<uint32_t>(data[offset + 3]);
}

// Validate SFNT / TTC / WOFF / WOFF2 headers for ASCII-spelled font signatures
// so plain UTF-8 text beginning with "true", "OTTO", "ttcf", "wOFF", or "wOF2"
// falls through to utf8Text() instead of being misclassified as a font.
bool
hasValidSfntHeader(unsigned char const *data,
                   std::size_t size) {
  if (size < 12)
    return false;

  auto numTables     = be16(data, 4);
  auto searchRange   = be16(data, 6);
  auto entrySelector = be16(data, 8);
  auto rangeShift    = be16(data, 10);

  return (numTables > 0)
      && (size >= 12 + static_cast<std::size_t>(numTables) * 16)
      && (entrySelector < 16)
      && ((16u << entrySelector) == searchRange)
      && ((static_cast<uint32_t>(numTables) * 16u) == (static_cast<uint32_t>(searchRange) + rangeShift));
}

bool
hasValidTtcHeader(unsigned char const *data,
                  std::size_t size) {
  if (size < 12)
    return false;

  auto majorVersion = be16(data, 4);
  auto minorVersion = be16(data, 6);
  auto numFonts     = be32(data, 8);

  return ((majorVersion == 1) || (majorVersion == 2))
      && (minorVersion == 0)
      && (numFonts > 0)
      && (static_cast<uint64_t>(numFonts) <= (size - 12) / 4);
}

bool
hasValidWoffHeader(unsigned char const *data,
                   std::size_t size,
                   std::size_t minSize,
                   std::size_t tableEntrySize) {
  if (size < minSize)
    return false;

  auto numTables = be16(data, 12);
  auto reserved  = be16(data, 14);

  return (numTables > 0)
      && (reserved == 0)
      && ((tableEntrySize == 0) || (size >= minSize + static_cast<std::size_t>(numTables) * tableEntrySize));
}

}

QString
kindOf(unsigned char const *data,
       std::size_t size) {
  if (!data || (size == 0))
    return {};

  // Fonts, which are what an MKV attachment nearly always is.
  if (starts(data, size, {0x00, 0x01, 0x00, 0x00}))
    return Q("font/ttf");
  if (starts(data, size, {'t', 'r', 'u', 'e'}) && hasValidSfntHeader(data, size))
    return Q("font/ttf");
  if (starts(data, size, {'t', 't', 'c', 'f'}) && hasValidTtcHeader(data, size))
    return Q("font/collection");
  if (starts(data, size, {'O', 'T', 'T', 'O'}) && hasValidSfntHeader(data, size))
    return Q("font/otf");
  if (starts(data, size, {'w', 'O', 'F', 'F'}) && hasValidWoffHeader(data, size, 44, 20))
    return Q("font/woff");
  if (starts(data, size, {'w', 'O', 'F', '2'}) && hasValidWoffHeader(data, size, 48, 0))
    return Q("font/woff2");

  // Stills. No BMP: two bytes is not a signature, and nothing attaches one.
  if (starts(data, size, {0x89, 'P', 'N', 'G', 0x0d, 0x0a, 0x1a, 0x0a}))
    return Q("image/png");
  if (starts(data, size, {0xff, 0xd8, 0xff}))
    return Q("image/jpeg");
  if (starts(data, size, {'G', 'I', 'F', '8', '7', 'a'}) || starts(data, size, {'G', 'I', 'F', '8', '9', 'a'}))
    return Q("image/gif");
  if ((size >= 12) && starts(data, size, {'R', 'I', 'F', 'F'}) && std::equal(data + 8, data + 12, "WEBP"))
    return Q("image/webp");
  if (auto isoImage = isoBmffImageKind(data, size); !isoImage.isEmpty())
    return isoImage;

  if (starts(data, size, {'%', 'P', 'D', 'F', '-'}))
    return Q("application/pdf");

  // Last, because it is the one decided rather than recognised: anything that
  // got this far and reads as text is text.
  if (utf8Text(data, size))
    return Q("text/plain");

  return {};
}

QString
extensionFor(QString const &kind) {
  static QHash<QString, QString> const s_extensions{
    { Q("font/ttf"),        Q(".ttf")   },
    { Q("font/collection"), Q(".ttc")   },
    { Q("font/otf"),        Q(".otf")   },
    { Q("font/woff"),       Q(".woff")  },
    { Q("font/woff2"),      Q(".woff2") },
    { Q("image/png"),       Q(".png")   },
    { Q("image/jpeg"),      Q(".jpg")   },
    { Q("image/gif"),       Q(".gif")   },
    { Q("image/webp"),      Q(".webp")  },
    { Q("image/heic"),      Q(".heic")  },
    { Q("image/heif"),      Q(".heif")  },
    { Q("image/avif"),      Q(".avif")  },
    { Q("application/pdf"), Q(".pdf")   },
    { Q("text/plain"),      Q(".txt")   },
  };

  return s_extensions.value(kind, {});
}

QString
safeStem(QString const &name) {
  QString stem;

  for (auto const &character : name) {
    if (stem.size() >= 40)
      break;

    // An allowlist of characters, not a list of ones to strip: a strip list is a
    // list of the separators someone has thought of, and there is always one
    // more. No dot either, so the extension we append is the only one there is.
    if (character.isDigit() || ((character >= QChar{'a'}) && (character <= QChar{'z'}))
        || ((character >= QChar{'A'}) && (character <= QChar{'Z'})) || (character == QChar{'_'})
        || (character == QChar{'-'}))
      stem += character;
  }

  return stem;
}

static std::optional<Viewable>
copyForViewing(QIODevice &source, QString const &into, QString &error) {
  constexpr qint64 kPeekLimit = 65536;
  auto sample = source.peek(kPeekLimit + 1);
  auto sampleLen = static_cast<std::size_t>(std::min<qint64>(sample.size(), kPeekLimit));
  // If the attachment extends past the peek window, a valid multi-byte UTF-8
  // code point can straddle the cut; trim only that trailing partial sequence.
  if (sample.size() > kPeekLimit) {
    auto const *bytes = reinterpret_cast<unsigned char const *>(sample.constData());
    std::size_t continuations = 0;
    while ((continuations < 3) && (sampleLen > continuations) && ((bytes[sampleLen - 1 - continuations] & 0xc0) == 0x80))
      ++continuations;

    if (sampleLen > continuations) {
      auto leadPos = sampleLen - 1 - continuations;
      auto lead    = bytes[leadPos];
      std::size_t expected = 0;
      if      ((lead & 0xe0) == 0xc0) expected = 2;
      else if ((lead & 0xf0) == 0xe0) expected = 3;
      else if ((lead & 0xf8) == 0xf0) expected = 4;

      if ((expected > 0) && ((continuations + 1) < expected))
        sampleLen = leadPos;
    }
  }

  auto kind = kindOf(reinterpret_cast<unsigned char const *>(sample.constData()), sampleLen);
  auto extension = extensionFor(kind);
  if (extension.isEmpty()) {
    error = Q("not a kind of file this offers to open");
    return {};
  }

  QDir dir{into};
  QTemporaryFile destination{dir.filePath(Q("attachment-XXXXXX") + extension)};
  if (!dir.mkpath(Q(".")) || !destination.open()) {
    error = Q("could not create an attachment preview in %1").arg(into);
    return {};
  }

  QByteArray buffer(65536, '\0');
  uint64_t size = 0;
  for (;;) {
    auto bytes = source.read(buffer.data(), buffer.size());
    if ((bytes < 0) || (destination.write(buffer.constData(), bytes) != bytes)) {
      error = Q("could not copy the attachment for viewing");
      return {};
    }
    if (!bytes)
      break;
    size += bytes;
  }

  auto path = destination.fileName();
  if (!destination.flush()) {
    error = Q("could not finish writing the attachment preview");
    return {};
  }
  destination.close();
  QFile::setPermissions(path, QFileDevice::ReadOwner | QFileDevice::ReadGroup | QFileDevice::ReadOther);
  destination.setAutoRemove(false);
  return Viewable{path, kind, size};
}

std::optional<Viewable>
viewAttachmentFile(QString const &fileName, QString const &into, QString &error) {
  QFile source{fileName};
  if (!QFileInfo{fileName}.isFile() || !source.open(QIODevice::ReadOnly)) {
    error = Q("could not read %1").arg(fileName);
    return {};
  }
  return copyForViewing(source, into, error);
}

std::optional<Viewable>
viewAttachmentData(QByteArray const &bytes, QString const &into, QString &error) {
  QBuffer source;
  source.setData(bytes);
  source.open(QIODevice::ReadOnly);
  return copyForViewing(source, into, error);
}

bool
writeBytesAtomicallyToFile(QString const &path,
                           unsigned char const *bytes,
                           std::size_t size,
                           QString &error) {
  QFile out{path};
  if (!out.open(QIODevice::WriteOnly | QIODevice::Truncate)) {
    error = Q("could not write %1").arg(path);
    return false;
  }

  auto wanted  = static_cast<qint64>(size);
  auto written = out.write(reinterpret_cast<char const *>(bytes), wanted);
  auto flushed = (written == wanted) && out.flush();
  auto preCloseError = out.error();
  auto preCloseString = out.errorString();
  out.close();

  auto postCloseError  = out.error();
  auto postCloseString = out.errorString();
  QFileInfo writtenInfo{path};
  writtenInfo.refresh();

  if (   (written != wanted)
      || !flushed
      || (preCloseError != QFileDevice::NoError)
      || (postCloseError != QFileDevice::NoError)
      || !writtenInfo.isFile()
      || (writtenInfo.size() != wanted)) {
    auto actualSize = writtenInfo.exists() ? writtenInfo.size() : written;
    QFile::remove(path);
    if (preCloseError != QFileDevice::NoError)
      error = Q("could not write %1: %2").arg(path, preCloseString);
    else if (postCloseError != QFileDevice::NoError)
      error = Q("could not close %1: %2").arg(path, postCloseString);
    else
      error = Q("only %1 of %2 bytes could be written").arg(actualSize).arg(wanted);
    return false;
  }

  return true;
}

template<typename Fn>
bool
withAttachedData(QString const &fileName,
                 uint64_t uid,
                 uint64_t ordinal,
                 QString &error,
                 bool *notFoundInContainer,
                 Fn &&fn) {
  if (notFoundInContainer)
    *notFoundInContainer = false;

  try {
    auto analyzer = std::make_shared<kax_analyzer_c>(to_utf8(fileName));

    // The same settings readChapters uses, and the fast parse mode for the same
    // reason: attachments are a level-1 element reached through the segment's
    // meta seek, so there is nothing in the clusters to want -- and walking them
    // would turn a keystroke into a pass over gigabytes.
    auto ok = analyzer->set_parse_mode(kax_analyzer_c::parse_mode_fast)
                .set_open_mode(libebml::MODE_READ)
                .set_throw_on_error(true)
                .process();

    if (!ok) {
      error = Q("%1 could not be read").arg(fileName);
      return false;
    }

    auto element = analyzer->read_all(EBML_INFO(libmatroska::KaxAttachments));
    auto holder  = dynamic_cast<libmatroska::KaxAttachments *>(element.get());

    if (!holder) {
      if (notFoundInContainer)
        *notFoundInContainer = true;
      error = Q("%1 has no attachments").arg(fileName);
      return false;
    }

    auto attached = attachmentIn(*holder, uid, ordinal);
    if (!attached) {
      uint64_t physicalCount = 0;
      for (auto const &child : *holder)
        if (dynamic_cast<libmatroska::KaxAttached *>(child))
          ++physicalCount;

      if ((ordinal > 0) && (physicalCount >= ordinal)) {
        error = Q("that attachment is no longer in %1 (source file changed)").arg(fileName);
      } else {
        if (notFoundInContainer)
          *notFoundInContainer = true;
        error = Q("that attachment is not in %1").arg(fileName);
      }
      return false;
    }

    auto data = find_child<libmatroska::KaxFileData>(attached);
    if (!data || (data->GetSize() == 0)) {
      error = Q("that attachment holds no data");
      return false;
    }

    return fn(*attached, *data);

  } catch (mtx::mm_io::exception const &ex) {
    error = Q("%1 could not be opened: %2").arg(fileName).arg(Q(ex.what()));
    return false;

  } catch (mtx::kax_analyzer_x const &ex) {
    error = Q("%1 is not a Matroska file this can read: %2").arg(fileName).arg(Q(ex.what()));
    return false;

  // Nothing may escape: this runs on the dispatch thread, and an exception
  // leaving it takes the session with it. A damaged file is exactly the input
  // that reaches here, so the catch-all is the point rather than a formality.
  } catch (std::exception const &ex) {
    error = Q("%1 could not be read: %2").arg(fileName).arg(Q(ex.what()));
    return false;

  } catch (...) {
    error = Q("%1 could not be read").arg(fileName);
    return false;
  }
}

std::optional<Viewable>
extractAttachment(QString const &fileName,
                  uint64_t uid,
                  uint64_t ordinal,
                  QString const &into,
                  QString const &namePrefix,
                  QString &error,
                  bool *notFoundInContainer) {
  std::optional<Viewable> result;
  withAttachedData(fileName, uid, ordinal, error, notFoundInContainer,
                   [&](libmatroska::KaxAttached &attached, libmatroska::KaxFileData const &data) {
    auto kind   = kindOf(data.GetBuffer(), data.GetSize());
    auto suffix = extensionFor(kind);

    // Refused rather than failed, and worded so a front-end can tell the two
    // apart. The declared type is deliberately left out of the message:
    // repeating it would present the file's own claim about itself as though we
    // had checked it.
    if (kind.isEmpty() || suffix.isEmpty()) {
      error = Q("not a kind of file this offers to open");
      return false;
    }

    if (!QDir{}.mkpath(into)) {
      error = Q("could not make the directory %1").arg(into);
      return false;
    }

    auto declared = find_child_value<libmatroska::KaxFileName>(&attached);
    auto stem     = safeStem(QFileInfo{Q(declared)}.completeBaseName());

    auto leaf = stem.isEmpty() ? namePrefix : namePrefix + Q("-") + stem;
    auto path = QDir{into}.filePath(leaf + suffix);

    // Removed first, because what is written is read-only: viewing the same
    // attachment twice would otherwise fail to open it the second time.
    // Restore write permission first so Windows QFile::remove does not fail with ERROR_ACCESS_DENIED.
    if (QFile::exists(path)) {
      QFile::setPermissions(path, QFileDevice::ReadOwner | QFileDevice::WriteOwner);
      QFile::remove(path);
    }

    if (!writeBytesAtomicallyToFile(path, data.GetBuffer(), data.GetSize(), error))
      return false;

    // After the writing rather than before, or the write would need the
    // permission this takes away.
    QFile::setPermissions(path, QFileDevice::ReadOwner | QFileDevice::ReadGroup | QFileDevice::ReadOther);

    result = Viewable{path, kind, data.GetSize()};
    return true;
  });
  return result;
}

bool
mayBeVorbisPictureAttachment(Merge::Track const &track) {
  if (!track.isAttachment() || !track.m_file || (track.m_file->m_type != mtx::file_type_e::matroska))
    return false;
  if (!track.m_codec.startsWith(Q("image/"), Qt::CaseInsensitive))
    return false;

  return std::any_of(track.m_file->m_tracks.cbegin(),
                     track.m_file->m_tracks.cend(),
                     [](auto const &candidate) {
    if (!candidate->isAudio())
      return false;
    auto codecId = candidate->m_properties.value(Q("codec_id")).toString();
    return (codecId.compare(Q("A_VORBIS"), Qt::CaseInsensitive) == 0)
        || (candidate->m_codec.compare(Q("Vorbis"), Qt::CaseInsensitive) == 0);
  });
}

bool
extractRawAttachment(QString const &fileName,
                     uint64_t uid,
                     uint64_t ordinal,
                     QString const &destPath,
                     QString &error,
                     bool *notFoundInContainer) {
  return withAttachedData(fileName, uid, ordinal, error, notFoundInContainer,
                          [&](libmatroska::KaxAttached &, libmatroska::KaxFileData const &data) {
    return writeBytesAtomicallyToFile(destPath, data.GetBuffer(), data.GetSize(), error);
  });
}

std::optional<Viewable>
extractEmbeddedAttachment(Merge::Track const &track,
                          QString const &into,
                          QString const &namePrefix,
                          QString &error) {
  if (!track.m_file) {
    error = Q("that attachment belongs to no file");
    return {};
  }

  auto source  = track.m_file->m_fileName;
  auto uid     = track.m_properties.value(Q("uid")).toULongLong();
  auto ordinal = static_cast<uint64_t>(std::max<int64_t>(track.m_id, 0));

  if (track.m_file->m_type == mtx::file_type_e::matroska) {
    bool notFound{};
    if (auto direct = extractAttachment(source, uid, ordinal, into, namePrefix, error, &notFound); direct)
      return direct;
    if (!notFound || !mayBeVorbisPictureAttachment(track))
      return {};
    // Matroska files with Vorbis-comment METADATA_BLOCK_PICTURE cover art expose
    // the attachment during identification without storing it in KaxAttachments;
    // fall through to mkvmerge extraction below.
  }

  QTemporaryDir scratch;
  if (!scratch.isValid()) {
    error = Q("Could not create temporary directory to extract attachment: %1").arg(scratch.errorString());
    return {};
  }

  auto target    = scratch.filePath(Q("attachment.mkv"));
  auto absSource = QFileInfo{source}.absoluteFilePath();
  QProcess process;
  process.setStandardOutputFile(QProcess::nullDevice());
  process.setStandardErrorFile(QProcess::nullDevice());
  process.start(Util::Settings::get().actualMkvmergeExe(),
                {Q("--quiet"), Q("-o"), target, Q("--no-video"), Q("--no-audio"), Q("--no-subtitles"),
                 Q("--no-buttons"), Q("--no-chapters"), Q("--no-global-tags"), Q("--no-track-tags"),
                 Q("--attachments"), QString::number(track.m_id), Q("("), absSource, Q(")")});
  if (!process.waitForFinished(15000) || (process.exitStatus() != QProcess::NormalExit) || (process.exitCode() > 1)) {
    error = Q("Could not extract attachment from %1").arg(source);
    return {};
  }

  error.clear();
  return extractAttachment(target, 0, 1, into, namePrefix, error);
}

}
