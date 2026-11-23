#include "common/common_pch.h"

#include <array>

#include <QBuffer>
#include <QFileInfo>
#include <QImageReader>
#include <QProcess>
#include <QSet>
#include <QTemporaryDir>

#include "common/qt.h"
#include "mkvtoolnix-core/attachments.h"
#include "mkvtoolnix-core/cover_art.h"
#include "mkvtoolnix-core/session.h"
#include "mkvtoolnix-gui/merge/attachment.h"
#include "mkvtoolnix-gui/util/settings.h"

namespace mtx::gui::Core {

namespace {

auto const s_stems = std::array{Q("cover"), Q("small_cover"), Q("cover_land"), Q("small_cover_land")};

struct Image {
  QString id, name, original, mime, small;
  bool copy;
  Merge::Track *embedded{};
  Merge::AttachmentPtr external;
};

QString
imageSuffix(QString const &mime) {
  if (mime == Q("image/png"))
    return Q(".png");
  if (mime == Q("image/jpeg"))
    return Q(".jpg");
  return {};
}

std::optional<size_t>
coverSlot(QString const &name) {
  for (size_t slot = 0; slot < s_stems.size(); ++slot)
    if ((name == s_stems[slot] + Q(".jpg")) || (name == s_stems[slot] + Q(".png")))
      return slot;
  return {};
}

QList<Image>
imagesFor(Session const &session) {
  QList<Image> images;
  auto appendFrom = [&](auto const &file) {
    for (auto const &track : file.m_attachedFiles)
      images << Image{session.idFor(track.get()), track->attachmentOutputName(), track->m_name, track->m_codec,
                       track->m_smallCoverData, track->m_muxThis, track.get(), {}};
  };

  for (auto const &file : session.config->m_files) {
    appendFrom(*file);
    for (auto const &appended : file->m_appendedFiles)
      appendFrom(*appended);
  }

  for (auto const &attachment : session.config->m_attachments)
    images << Image{attachment->m_sessionId.toString(QUuid::WithoutBraces), attachment->outputName(), attachment->m_name,
                     attachment->m_MIMEType, attachment->m_smallCoverData, attachment->m_copy, nullptr, attachment};

  return images;
}

bool
eligible(Image const &image) {
  return image.copy && !imageSuffix(image.mime).isEmpty();
}

QString
previousName(Image const &image, QSet<QString> &used) {
  auto reserve = [&used](auto const &name) {
    if (used.contains(name.toCaseFolded()))
      return false;
    used.insert(name.toCaseFolded());
    return true;
  };

  if ((image.original != image.name) && !coverSlot(image.original) && reserve(image.original))
    return image.original;

  QFileInfo file{image.name};
  for (size_t number = 1;; ++number) {
    auto name = Q("%1_prev_%2.%3").arg(file.completeBaseName(), QString::number(number), file.suffix());
    if (reserve(name))
      return name;
  }
}

std::optional<Image>
imageFromPath(QString const &path, QString &error) {
  QFileInfo info{path};
  if (!info.isFile() || !info.isReadable() || (info.size() <= 0) || (info.size() > 0x7fffffff)) {
    error = Q("Cannot attach image %1").arg(path);
    return {};
  }

  QImageReader reader{info.absoluteFilePath()};
  reader.setDecideFormatFromContent(true);
  auto format = reader.format();
  if ((format != "png") && (format != "jpeg")) {
    error = Q("%1 is not a JPEG or PNG image").arg(path);
    return {};
  }

  auto attachment = std::make_shared<Merge::Attachment>(info.canonicalFilePath());
  attachment->m_name = info.fileName();
  attachment->m_MIMEType = format == "png" ? Q("image/png") : Q("image/jpeg");
  return Image{{}, attachment->m_name, attachment->m_name, attachment->m_MIMEType, {}, true, nullptr, attachment};
}

QString
embeddedImage(Merge::Track const &track, QTemporaryDir const &scratch, QString &error) {
  auto source = track.m_file->m_fileName;
  auto uid = track.m_properties.value(Q("uid")).toULongLong();
  auto ordinal = static_cast<uint64_t>(std::max<int64_t>(track.m_id, 0));
  if (track.m_file->m_type != mtx::file_type_e::matroska) {
    // The input reader already knows how to get e.g. MP4 cover art. Remux only
    // that attachment into a scratch container, without reading media packets.
    auto target = scratch.filePath(Q("cover.mkv"));
    QProcess process;
    process.start(Util::Settings::get().actualMkvmergeExe(),
                  {Q("-o"), target, Q("--no-video"), Q("--no-audio"), Q("--no-subtitles"), Q("--no-buttons"),
                   Q("--no-chapters"), Q("--no-global-tags"), Q("--no-track-tags"), Q("--attachments"),
                   QString::number(track.m_id), source});
    if (!process.waitForFinished(15000) || (process.exitStatus() != QProcess::NormalExit) || (process.exitCode() > 1)) {
      error = Q("Could not read cover art from %1").arg(source);
      return {};
    }
    source = target;
    uid = 0;
    ordinal = 1;
  }

  auto data = extractAttachment(source, uid, ordinal, scratch.path(), Q("cover-attachment"), error);
  return data ? data->path : QString{};
}

QImage
readCoverImage(Image const &image, QString &error) {
  QTemporaryDir scratch;
  auto path = image.embedded ? embeddedImage(*image.embedded, scratch, error) : image.external->m_fileName;
  if (path.isEmpty())
    return {};

  QImageReader reader{path};
  reader.setDecideFormatFromContent(true);
  reader.setAutoTransform(true);
  auto format = image.mime == Q("image/png") ? QByteArray{"png"} : QByteArray{"jpeg"};
  if (reader.format() != format) {
    error = Q("%1 is not a valid %2 image").arg(image.name, image.mime);
    return {};
  }
  auto picture = reader.read();
  if (picture.isNull())
    error = Q("Could not decode %1: %2").arg(image.name, reader.errorString());

  return picture;
}

std::optional<QString>
generateSmall(QImage picture, Image const &image, QString &error) {
  auto shorter = std::min(picture.width(), picture.height());
  if (shorter > 120) {
    auto size = picture.width() < picture.height()
      ? QSize{120, int(int64_t(picture.height()) * 120 / shorter)}
      : QSize{int(int64_t(picture.width()) * 120 / shorter), 120};
    picture = picture.scaled(size, Qt::IgnoreAspectRatio, Qt::SmoothTransformation);
  }

  QByteArray bytes;
  QBuffer buffer{&bytes};
  auto format = image.mime == Q("image/png") ? "png" : "jpeg";
  if (!buffer.open(QIODevice::WriteOnly) || !picture.save(&buffer, format)) {
    error = Q("Could not make a small cover from %1").arg(image.name);
    return {};
  }
  return QString::fromLatin1(bytes.toBase64());
}

}

QJsonObject
coverArtContext(Session const &session) {
  QJsonArray catalog;
  std::array<QJsonValue, 4> slots{};
  for (auto const &image : imagesFor(session)) {
    if (!eligible(image))
      continue;

    QJsonObject listed{{Q("id"), image.id}, {Q("name"), image.name}};
    if (image.external)
      listed[Q("path")] = QFileInfo{image.external->m_fileName}.canonicalFilePath();
    catalog << listed;
    auto slot = coverSlot(image.name);
    if (!slot || !slots[*slot].isNull())
      continue;

    slots[*slot] = QJsonObject{{Q("image"), image.id}};
    if (((*slot % 2) == 0) && !image.small.isEmpty())
      slots[*slot + 1] = QJsonObject{{Q("generate"), true}};
  }
  QJsonArray choices;
  for (auto const &slot : slots)
    choices << slot;

  return {{Q("images"), catalog}, {Q("slots"), choices}};
}

std::optional<QJsonObject>
coverArtPlan(Session &session, QJsonArray const &choices, QJsonObject const *approved, QString &error) {
  if (session.config->m_webmMode || (choices.size() != 4)) {
    error = Q("Cover art requires a Matroska project and four cover slots");
    return {};
  }

  auto images = imagesFor(session);
  auto originalCount = images.size();
  std::array<std::optional<qsizetype>, 4> selected{};
  std::array<bool, 4> generated{};
  QSet<qsizetype> usedImages;
  QJsonArray names;

  for (size_t slot = 0; slot < selected.size(); ++slot) {
    auto choice = choices.at(static_cast<int>(slot));
    if (choice.isNull()) {
      names << QJsonValue{};
      continue;
    }

    auto object = choice.toObject();
    if ((object.size() == 1) && (object.value(Q("generate")) == QJsonValue{true})
        && ((slot % 2) == 1) && selected[slot - 1]) {
      generated[slot] = true;
      names << (s_stems[slot] + imageSuffix(images[*selected[slot - 1]].mime));
      continue;
    }

    auto id = object.value(Q("image")).toString();
    auto path = object.value(Q("path")).toString();
    qsizetype at = -1;
    if ((object.size() == 1) && !id.isEmpty()) {
      for (qsizetype i = 0; i < images.size(); ++i)
        if ((images[i].id == id) && eligible(images[i])) {
          at = i;
          break;
        }
    } else if ((object.size() == 1) && !path.isEmpty()) {
      auto image = imageFromPath(path, error);
      if (!image)
        return {};
      for (qsizetype i = 0; i < images.size(); ++i)
        if (eligible(images[i]) && images[i].external && (QFileInfo{images[i].external->m_fileName}.canonicalFilePath() == image->external->m_fileName)) {
          at = i;
          break;
        }
      if (at < 0) {
        at = images.size();
        images << *image;
      }
    }

    if ((at < 0) || usedImages.contains(at)) {
      error = Q("Choose a different available image for each cover slot");
      return {};
    }
    usedImages.insert(at);
    selected[slot] = at;
    names << (s_stems[slot] + imageSuffix(images[at].mime));
  }

  QSet<QString> reserved;
  for (auto const &stem : s_stems)
    for (auto const &extension : {Q(".jpg"), Q(".png")})
      reserved.insert(stem + extension);
  for (auto const &image : images)
    if (image.copy)
      reserved.insert(image.name.toCaseFolded());

  QHash<qsizetype, QString> renamed;
  QJsonArray renames;
  for (qsizetype at = 0; at < originalCount; ++at) {
    auto const &image = images[at];
    if (!image.copy || !coverSlot(image.name) || usedImages.contains(at))
      continue;

    auto name = previousName(image, reserved);
    renamed.insert(at, name);
    renames << QJsonObject{{Q("from"), image.name}, {Q("to"), name}};
  }

  QJsonObject preview{{Q("names"), names}, {Q("renames"), renames}};
  if (!approved)
    return preview;

  if (*approved != preview) {
    error = Q("The cover art preview changed. Review the new names before applying");
    return {};
  }

  QHash<qsizetype, QString> smallData;
  for (size_t slot = 0; slot < selected.size(); ++slot) {
    if (!selected[slot])
      continue;
    auto at = *selected[slot];
    auto const &image = images[at];
    bool newName = image.name != names.at(static_cast<int>(slot)).toString();
    bool wantsSmall = ((slot % 2) == 0) && generated[slot + 1];
    if (wantsSmall && !newName && !image.small.isEmpty()) {
      smallData.insert(at, image.small);
      continue;
    }
    if (newName || wantsSmall || (at >= originalCount)) {
      auto picture = readCoverImage(image, error);
      if (picture.isNull())
        return {};
      if (!wantsSmall)
        continue;
      auto data = generateSmall(picture, image, error);
      if (!data)
        return {};
      smallData.insert(at, *data);
    }
  }

  auto before = Snapshot::of(*session.config);
  for (size_t slot = 0; slot < selected.size(); ++slot)
    if (auto at = selected[slot]; at)
      renamed.insert(*at, names.at(static_cast<int>(slot)).toString());

  for (auto it = renamed.cbegin(); it != renamed.cend(); ++it) {
    auto at = it.key();
    auto const &image = images[at];
    auto const &name = it.value();
    auto small = smallData.value(at);
    auto override = name == image.original ? QString{} : name;
    if (image.embedded) {
      image.embedded->m_attachmentOutputName = override;
      image.embedded->m_smallCoverData = small;
    } else if (at >= originalCount) {
      image.external->m_outputName = override;
      image.external->m_smallCoverData = small;
    } else if ((name != image.name) || (small != image.small)) {
      auto updated = std::make_shared<Merge::Attachment>(*image.external);
      updated->m_outputName = override;
      updated->m_smallCoverData = small;
      auto index = session.config->m_attachments.indexOf(image.external);
      session.config->m_attachments[index] = updated;
    }
  }
  // The catalogue and plan order follow the input, even when the hash above
  // installs their edits in a different order.
  for (qsizetype at = originalCount; at < images.size(); ++at)
    session.config->m_attachments << images[at].external;

  session.undo.record(Q("editing cover art"), before, *session.config);
  return preview;
}

}
