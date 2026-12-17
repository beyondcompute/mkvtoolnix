#pragma once

#include <optional>
#include <variant>

#include <QJsonObject>
#include <QJsonArray>
#include <QStringList>
#include <QUuid>

namespace mtx::gui::Core::Rpc {

enum class Direction { Up, Down };
enum class BusyPolicy { AllowWhileBusy, RefuseWhileBusy };

struct Hello {
  static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy;
  bool checkMkvmerge;
};
struct Shutdown { static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy; };
struct State { static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy; };
struct Measure { static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy; };
struct BuildOptions { static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy; };
struct Validate { static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy; };
struct VerifyTrack {
  static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy;
  QString track;
};
struct Abort { static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy; };
struct GlobalSchema { static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy; };
struct TrackSchema { static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy; };
struct FileTypes { static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy; };
struct ListJobs { static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy; };
struct RunPending { static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy; };

struct New {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QStringList paths;
};

struct Open {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QString path;
};

struct Save {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QString path;
  bool persistMetadata;
};
struct Run {
  static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy;
  bool overwrite;
  bool allowIncomplete;
};
struct Extract {
  static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy;
  QString track;
  QString path;
  bool overwrite;
};
struct ExtractSubtitle {
  static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy;
  QString track;
  QString path;
  bool overwrite;
};
struct AbortExtract { static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy; };
struct Identify {
  static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy;
  QString path;
};

struct AddFiles {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QStringList paths;
  bool select{true};
  QStringList attachments;
};

struct InstallEncodedTrack {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QString track, path;
};

struct AppendFiles {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  struct Paths { QStringList paths; };
  struct OpenFiles { QStringList files; };
  QString target;
  std::variant<Paths, OpenFiles> sources;
  bool continues;
};

struct UnappendFiles {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QStringList files;
};

struct RemoveFiles {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QStringList files;
  bool continues;
};

struct MoveFiles {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QStringList files;
  Direction direction;
  bool continues;
  QString afterMove;
};

struct MoveTracks {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QStringList tracks;
  Direction direction;
  bool continues;
  QString afterMove;
};

struct CanDrop {
  static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy;
  QStringList tracks;
  QString target;
};
struct ChaptersOf {
  static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy;
  QString file;
};
struct ViewAttachment {
  static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy;
  QString track, into;
};
struct CoverArtContext { static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy; };
struct AddAttachments {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QStringList paths;
};
struct RemoveAttachments {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QStringList attachments;
  bool continues;
};
struct PreviewCoverArt {
  static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy;
  QJsonArray choices;
};
struct ApplyCoverArt {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QJsonArray choices;
  QJsonObject preview;
};
struct EditTags {
  static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy;
  QString track, into;
};

struct ReplaceMetadata {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QString track, path;
};

struct SetCopy {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QStringList tracks;
  bool copy, continues;
};

// Property names select their value types through the merge property tables.
// Those validators also check applicability before applying edits.
struct SetTrack {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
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
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QList<TrackEdit> edits;
};

struct SetGlobal {
  static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy;
  QString key;
  QJsonValue value;
  bool continues;
};

struct Undo { static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy; };
struct Redo { static constexpr auto busyPolicy = BusyPolicy::RefuseWhileBusy; };

struct Languages {
  static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy;
  QString query;
  int limit;
};
struct AddJob {
  static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy;
  QString description;
  bool startNow;
};
struct RemoveJob {
  static constexpr auto busyPolicy = BusyPolicy::AllowWhileBusy;
  QUuid uuid;
  QString uuidText;
};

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
BusyPolicy busyPolicy(Request const &request);

}
