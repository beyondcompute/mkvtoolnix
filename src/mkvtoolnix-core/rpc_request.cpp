#include "common/common_pch.h"

#include <type_traits>

#include <QJsonArray>
#include <QSet>

#include "common/qt.h"
#include "mkvtoolnix-core/rpc_request.h"

namespace mtx::gui::Core::Rpc {

namespace {

class Parameters {
public:
  Parameters(QString const &method,
             QJsonObject const &object)
    : m_method{method}
    , m_object{object}
  {
  }

  bool has(QString const &name) const {
    return m_object.contains(name);
  }

  QString text(QString const &name, bool allowEmpty = false) const {
    auto value = m_object.value(name);
    if (!value.isString() || (!allowEmpty && value.toString().isEmpty()))
      invalid(name, allowEmpty ? Q("must be a string") : Q("must be a non-empty string"));
    return value.toString();
  }

  QString optionalText(QString const &name) const {
    return has(name) ? text(name, true) : QString{};
  }

  QStringList list(QString const &name, bool allowEmpty = false) const {
    auto value = m_object.value(name);
    auto entries = value.toArray();
    if (!value.isArray() || (!allowEmpty && entries.isEmpty()))
      invalid(name, allowEmpty ? Q("must be an array of strings") : Q("must be a non-empty array of strings"));

    QStringList strings;
    for (auto const &entry : entries) {
      if (!entry.isString() || entry.toString().isEmpty())
        invalid(name, Q("must contain only non-empty strings"));
      strings << entry.toString();
    }
    return strings;
  }

  bool flag(QString const &name, bool required = false) const {
    auto value = m_object.value(name);
    if (!required && value.isUndefined())
      return false;
    if (!value.isBool())
      invalid(name, Q("must be a boolean"));
    return value.toBool();
  }

  int integer(QString const &name, int fallback) const {
    auto value = m_object.value(name);
    if (value.isUndefined())
      return fallback;
    auto number = value.toInt();
    if (!value.isDouble() || (static_cast<double>(number) != value.toDouble()))
      invalid(name, Q("must be an integer"));
    return number;
  }

  Direction direction(QString const &name) const {
    auto value = text(name);
    if (value == Q("up"))
      return Direction::Up;
    if (value == Q("down"))
      return Direction::Down;
    invalid(name, Q("must be up or down"));
  }

  QJsonValue value(QString const &name) const {
    auto value = m_object.value(name);
    if (value.isUndefined())
      invalid(name, Q("is required"));
    return value;
  }

  QJsonObject object(QString const &name) const {
    auto value = m_object.value(name);
    if (!value.isObject())
      invalid(name, Q("must be an object"));
    return value.toObject();
  }

  QJsonArray array(QString const &name) const {
    auto entries = m_object.value(name).toArray();
    if (entries.isEmpty())
      invalid(name, Q("must be a non-empty array"));
    return entries;
  }

  [[noreturn]] void invalid(QString const &name, QString const &reason) const {
    throw InvalidParameters{Q("%1 %2 %3").arg(m_method, name, reason)};
  }

private:
  QString const &m_method;
  QJsonObject const &m_object;
};

}

std::optional<Request>
decodeRequest(QString const &method,
              QJsonValue const &params) {
  if (!params.isUndefined() && !params.isObject())
    throw InvalidParameters{Q("params must be an object")};

  auto object = params.toObject();
  Parameters p{method, object};
  if (method == Q("core.hello"))
    return Hello{p.flag(Q("checkMkvmerge"))};
  if (method == Q("core.shutdown"))
    return Shutdown{};
  if (method == Q("merge.state"))
    return State{};
  if (method == Q("merge.measure"))
    return Measure{};
  if (method == Q("merge.buildOptions"))
    return BuildOptions{};
  if (method == Q("merge.validate"))
    return Validate{};
  if (method == Q("merge.verifyTrack"))
    return VerifyTrack{p.text(Q("track"))};
  if (method == Q("merge.abort"))
    return Abort{};
  if (method == Q("merge.globalSchema"))
    return GlobalSchema{};
  if (method == Q("merge.trackSchema"))
    return TrackSchema{};
  if (method == Q("prefs.fileTypes"))
    return FileTypes{};
  if (method == Q("jobs.list"))
    return ListJobs{};
  if (method == Q("jobs.runPending"))
    return RunPending{};
  if (method == Q("merge.undo"))
    return Undo{};
  if (method == Q("merge.redo"))
    return Redo{};

  if (method == Q("merge.new"))
    return New{p.has(Q("paths")) ? p.list(Q("paths"), true) : QStringList{}};
  if (method == Q("merge.open"))
    return Open{p.text(Q("path"))};
  if (method == Q("merge.save"))
    return Save{p.text(Q("path")), p.flag(Q("persistMetadata"))};
  if (method == Q("merge.run"))
    return Run{p.flag(Q("overwrite")), p.flag(Q("allowIncomplete"))};
  if (method == Q("merge.extract"))
    return Extract{p.text(Q("track")), p.text(Q("path")), p.flag(Q("overwrite"))};
  if (method == Q("merge.extractSubtitle"))
    return ExtractSubtitle{p.text(Q("track")), p.text(Q("path")), p.flag(Q("overwrite"))};
  if (method == Q("merge.abortExtract"))
    return AbortExtract{};
  if (method == Q("identify.file"))
    return Identify{p.text(Q("path"))};
  if (method == Q("merge.addFiles"))
    return AddFiles{p.list(Q("paths")),
                    p.has(Q("select")) ? p.flag(Q("select"), true) : true,
                    p.has(Q("attachments")) ? p.list(Q("attachments"), true) : QStringList{}};
  if (method == Q("merge.installEncodedTrack"))
    return InstallEncodedTrack{p.text(Q("track")), p.text(Q("path"))};
  if (method == Q("merge.appendFiles")) {
    auto target = p.text(Q("target"));
    auto hasPaths = p.has(Q("paths"));
    auto hasFiles = p.has(Q("files"));
    if (hasPaths == hasFiles)
      p.invalid(Q("paths or files"), Q("must name exactly one source list"));
    auto continues = p.flag(Q("continues"));
    if (hasPaths)
      return AppendFiles{target, AppendFiles::Paths{p.list(Q("paths"))}, continues};
    return AppendFiles{target, AppendFiles::OpenFiles{p.list(Q("files"))}, continues};
  }
  if (method == Q("merge.unappendFiles"))
    return UnappendFiles{p.list(Q("files"))};
  if (method == Q("merge.removeFiles"))
    return RemoveFiles{p.list(Q("files")), p.flag(Q("continues"))};
  if (method == Q("merge.moveFiles"))
    return MoveFiles{p.list(Q("files")), p.direction(Q("direction")), p.flag(Q("continues")),
                     p.has(Q("afterMove")) ? p.text(Q("afterMove")) : QString{}};
  if (method == Q("merge.moveTracks"))
    return MoveTracks{p.list(Q("tracks")), p.direction(Q("direction")), p.flag(Q("continues")),
                      p.has(Q("afterMove")) ? p.text(Q("afterMove")) : QString{}};
  if (method == Q("merge.canDrop"))
    return CanDrop{p.list(Q("tracks"), true), p.optionalText(Q("target"))};

  if (method == Q("merge.chaptersOf"))
    return ChaptersOf{p.text(Q("file"))};
  if (method == Q("merge.viewAttachment"))
    return ViewAttachment{p.text(Q("track")), p.text(Q("into"))};
  if (method == Q("merge.coverArt"))
    return CoverArtContext{};
  if (method == Q("merge.addAttachments"))
    return AddAttachments{p.list(Q("paths"))};
  if (method == Q("merge.removeAttachments"))
    return RemoveAttachments{p.list(Q("attachments")), p.flag(Q("continues"))};
  if (method == Q("merge.previewCoverArt"))
    return PreviewCoverArt{p.array(Q("choices"))};
  if (method == Q("merge.applyCoverArt"))
    return ApplyCoverArt{p.array(Q("choices")), p.object(Q("preview"))};
  if (method == Q("merge.editTags"))
    return EditTags{p.text(Q("track")), p.text(Q("into"))};
  if (method == Q("merge.replaceMetadata"))
    return ReplaceMetadata{p.text(Q("track")), p.text(Q("path"), true)};

  if (method == Q("merge.setCopy")) {
    auto hasTrack = p.has(Q("track"));
    auto hasTracks = p.has(Q("tracks"));
    if (hasTrack == hasTracks)
      p.invalid(Q("track or tracks"), Q("must name exactly one selection"));
    auto tracks = hasTrack ? QStringList{p.text(Q("track"))} : p.list(Q("tracks"));
    return SetCopy{std::move(tracks), p.flag(Q("copy"), true), p.flag(Q("continues"))};
  }
  if (method == Q("merge.setTrack"))
    return SetTrack{p.list(Q("tracks")), p.object(Q("props")), p.flag(Q("continues"))};
  if (method == Q("merge.editTracks")) {
    QList<TrackEdit> edits;
    QSet<std::pair<QString, QString>> seen;
    for (auto const &entry : p.array(Q("edits"))) {
      auto editObject = entry.toObject();
      Parameters edit{method, editObject};
      auto track = edit.text(Q("track"));
      auto kind  = edit.text(Q("kind"));
      QString key;
      if (kind == Q("copy")) {
        key = Q("copy");
        edits << TrackEdit{track, TrackEdit::Copy{edit.flag(Q("copy"), true)}};
      } else if (kind == Q("property")) {
        key = edit.text(Q("key"));
        edits << TrackEdit{track, TrackEdit::Property{key, edit.value(Q("value"))}};
      } else
        edit.invalid(Q("kind"), Q("must be copy or property"));
      if (seen.contains({track, key}))
        edit.invalid(Q("edits"), Q("must not repeat a property for the same track"));
      seen.insert({track, key});
    }
    return EditTracks{std::move(edits)};
  }
  if (method == Q("merge.set"))
    return SetGlobal{p.text(Q("key")), p.value(Q("value")), p.flag(Q("continues"))};

  if (method == Q("prefs.languages"))
    return Languages{p.optionalText(Q("query")), p.integer(Q("limit"), 40)};
  if (method == Q("jobs.add"))
    return AddJob{p.optionalText(Q("description")), p.flag(Q("startNow"))};
  if (method == Q("jobs.remove")) {
    auto uuidText = p.text(Q("uuid"));
    auto uuid = QUuid::fromString(uuidText);
    if (   (uuidText.compare(uuid.toString(QUuid::WithBraces), Qt::CaseInsensitive) != 0)
        && (uuidText.compare(uuid.toString(QUuid::WithoutBraces), Qt::CaseInsensitive) != 0))
      p.invalid(Q("uuid"), Q("must be a valid job UUID"));
    return RemoveJob{uuid, uuidText};
  }
  return {};
}

bool
changesConfiguration(Request const &request) {
  return std::visit([](auto const &command) {
    using Command = std::decay_t<decltype(command)>;
    if constexpr (requires { Command::changesConfiguration; })
      return Command::changesConfiguration;
    else
      return false;
  }, request);
}

}
