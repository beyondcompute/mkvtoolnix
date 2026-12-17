#pragma once

#include <optional>
#include <variant>

#include <QJsonObject>
#include <QJsonArray>
#include <QStringList>
#include <QUuid>

namespace mtx::gui::Core::Rpc {

enum class Direction { Up, Down };

struct Hello { bool checkMkvmerge; };
struct Shutdown {};
struct State {};
struct Measure {};
struct BuildOptions {};
struct Validate {};
struct VerifyTrack { QString track; };
struct Abort {};
struct GlobalSchema {};
struct TrackSchema {};
struct FileTypes {};
struct ListJobs {};
struct RunPending {};

struct New {
  static constexpr bool changesConfiguration = true;
  QStringList paths;
};

struct Open {
  static constexpr bool changesConfiguration = true;
  QString path;
};

struct Save { QString path; bool persistMetadata; };
struct Run { bool overwrite; bool allowIncomplete; };
struct Extract { QString track; QString path; bool overwrite; };
struct ExtractSubtitle { QString track; QString path; bool overwrite; };
struct AbortExtract {};
struct Identify { QString path; };

struct AddFiles {
  static constexpr bool changesConfiguration = true;
  QStringList paths;
  bool select{true};
  QStringList attachments;
};

struct InstallEncodedTrack {
  static constexpr bool changesConfiguration = true;
  QString track, path;
};

struct AppendFiles {
  static constexpr bool changesConfiguration = true;
  struct Paths { QStringList paths; };
  struct OpenFiles { QStringList files; };
  QString target;
  std::variant<Paths, OpenFiles> sources;
  bool continues;
};

struct UnappendFiles {
  static constexpr bool changesConfiguration = true;
  QStringList files;
};

struct RemoveFiles {
  static constexpr bool changesConfiguration = true;
  QStringList files;
  bool continues;
};

struct MoveFiles {
  static constexpr bool changesConfiguration = true;
  QStringList files;
  Direction direction;
  bool continues;
  QString afterMove;
};

struct MoveTracks {
  static constexpr bool changesConfiguration = true;
  QStringList tracks;
  Direction direction;
  bool continues;
  QString afterMove;
};

struct CanDrop { QStringList tracks; QString target; };
struct ChaptersOf { QString file; };
struct ViewAttachment { QString track, into; };
struct CoverArtContext {};
struct AddAttachments {
  static constexpr bool changesConfiguration = true;
  QStringList paths;
};
struct RemoveAttachments {
  static constexpr bool changesConfiguration = true;
  QStringList attachments;
  bool continues;
};
struct PreviewCoverArt { QJsonArray choices; };
struct ApplyCoverArt {
  static constexpr bool changesConfiguration = true;
  QJsonArray choices;
  QJsonObject preview;
};
struct EditTags { QString track, into; };

struct ReplaceMetadata {
  static constexpr bool changesConfiguration = true;
  QString track, path;
};

struct SetCopy {
  static constexpr bool changesConfiguration = true;
  QStringList tracks;
  bool copy, continues;
};

// Property names select their value types through the merge property tables.
// Those validators also check applicability before applying edits.
struct SetTrack {
  static constexpr bool changesConfiguration = true;
  QStringList tracks;
  QJsonObject props;
  bool continues;
};

struct TrackEdit {
  struct Copy { bool copy; };
  struct Property { QString key; QJsonValue value; };
  QString track;
  std::variant<Copy, Property> change;
};

struct EditTracks {
  static constexpr bool changesConfiguration = true;
  QList<TrackEdit> edits;
};

struct SetGlobal {
  static constexpr bool changesConfiguration = true;
  QString key;
  QJsonValue value;
  bool continues;
};

struct Undo { static constexpr bool changesConfiguration = true; };
struct Redo { static constexpr bool changesConfiguration = true; };

struct Languages { QString query; int limit; };
struct AddJob { QString description; bool startNow; };
struct RemoveJob { QUuid uuid; QString uuidText; };

using Request = std::variant<Hello, Shutdown, State, Measure, BuildOptions, Validate, VerifyTrack, Abort,
                             GlobalSchema, TrackSchema, FileTypes, ListJobs, RunPending,
                             New, Open, Save, Run, Extract, ExtractSubtitle, AbortExtract, Identify, AddFiles, InstallEncodedTrack, AppendFiles, UnappendFiles,
                             RemoveFiles, MoveFiles, MoveTracks, CanDrop, ChaptersOf, ViewAttachment,
                             AddAttachments, RemoveAttachments, CoverArtContext, PreviewCoverArt, ApplyCoverArt,
                             EditTags, ReplaceMetadata, SetCopy, SetTrack, EditTracks, SetGlobal, Undo, Redo,
                             Languages, AddJob, RemoveJob>;

struct InvalidParameters { QString message; };

// An empty result means the method is unknown. Invalid parameters throw before
// the decoded request reaches the session.
std::optional<Request> decodeRequest(QString const &method, QJsonValue const &params);
bool changesConfiguration(Request const &request);

}
