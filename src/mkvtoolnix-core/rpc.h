/*
   mkvtoolnix-core — JSON-RPC over stdio

   The seam a non-C++ front-end actually talks to. The CLI proved the domain
   layer can be driven headlessly; this makes it drivable from a process that
   is not restarted for every keystroke.

   Framing is LSP-style -- a `Content-Length: N` header, a blank line, then N
   bytes of JSON -- and not newline-delimited JSON. That is not a style
   preference. Mux output is forwarded through this channel and mkvmerge emits
   arbitrary bytes, including newlines inside a single logical message; a
   line-based protocol would corrupt exactly the payload the front-end most
   needs intact. A length prefix also lets a reader in any language consume a
   message without parsing it first.

   Messages follow JSON-RPC 2.0: requests carry "method"/"params"/"id" and get
   exactly one "result" or "error" back. Notifications -- progress, job state --
   carry no id and expect no reply, which is what lets a long-running mux
   report as it goes.
*/

#pragma once

#include "common/common_pch.h"

#include <functional>
#include <QByteArray>
#include <QJsonObject>
#include <QString>

#include "mkvtoolnix-core/rpc_request.h"
#include "mkvtoolnix-core/session.h"

namespace mtx::gui::Core {

// The protocol version. Bumped only for a breaking change; anything additive
// is announced through the capability list instead, so a front-end that
// implements half the surface can say so and be told what it may call.
constexpr int PROTOCOL_VERSION = 2;

// JSON-RPC 2.0 error codes, plus the ones this server defines. The reserved
// implementation-defined range is -32000 to -32099.
enum class RpcError {
  ParseError     = -32700,
  InvalidRequest = -32600,
  MethodNotFound = -32601,
  InvalidParams  = -32602,
  InternalError  = -32603,
  NoConfig       = -32000,   // an operation needing a configuration, with none open
  UnknownObject  = -32001,   // a file or track id that names nothing
  IdentifyFailed = -32002,
  InvalidConfig  = -32003,   // the .mtxcfg was refused
  QueueUnavailable = -32004,
  IncompleteInput  = -32005,
};

// What a method produced. Errors are tagged rather than inferred: the first
// version distinguished them by looking for "code" and "message" keys in the
// result, which quietly makes those two names unusable by any future method
// and turns a legitimate result carrying them into a failure the caller never
// asked for.
struct DispatchResult {
  QJsonObject value;
  bool        isError{};

  static DispatchResult ok(QJsonObject const &value = {})  { return { value, false }; }
  static DispatchResult error(RpcError code, QString const &message);
};

class Server {
public:
  explicit Server(Session &session);

  // Reads framed requests from stdin and writes framed replies to stdout until
  // stdin closes or "core.shutdown" arrives. Returns the process exit code.
  int serve();

  // Exposed for testing: handle one already-parsed request and produce the
  // reply, or nothing when the request was a notification.
  std::optional<QJsonObject> handle(QJsonObject const &request);

  // Writes a notification: a message with a method and no id, which expects no
  // reply. Progress and output during a mux arrive this way, interleaved with
  // whatever request is in flight -- which is why a client has to read until it
  // sees a reply carrying its own id rather than assuming the next message is
  // the answer.
  void notify(QString const &method, QJsonObject const &params, std::function<void()> const &beforeWrite = {});

private:
  Session &m_session;
  bool     m_shutdown{};
  QByteArray const m_testScanPause;

  DispatchResult dispatch(Rpc::Request const &request);
  void pauseScanForTest(QByteArray const &point, QString const &id);

  // Lifecycle, project, schema, and query handlers (rpc.cpp)
  DispatchResult handleCommand(Rpc::Hello const &command);
  DispatchResult handleCommand(Rpc::Shutdown const &command);
  DispatchResult handleCommand(Rpc::New const &command);
  DispatchResult handleCommand(Rpc::Open const &command);
  DispatchResult handleCommand(Rpc::Save const &command);
  DispatchResult handleCommand(Rpc::State const &command);
  DispatchResult handleCommand(Rpc::Measure const &command);
  DispatchResult handleCommand(Rpc::BuildOptions const &command);
  DispatchResult handleCommand(Rpc::Validate const &command);
  DispatchResult handleCommand(Rpc::VerifyTrack const &command);
  DispatchResult handleCommand(Rpc::GlobalSchema const &command);
  DispatchResult handleCommand(Rpc::TrackSchema const &command);
  DispatchResult handleCommand(Rpc::FileTypes const &command);
  DispatchResult handleCommand(Rpc::Languages const &command);

  // File and track mutation handlers (rpc_tracks.cpp)
  DispatchResult handleCommand(Rpc::Identify const &command);
  DispatchResult handleCommand(Rpc::AddFiles const &command);
  DispatchResult handleCommand(Rpc::InstallEncodedTrack const &command);
  DispatchResult handleCommand(Rpc::AppendFiles const &command);
  DispatchResult handleCommand(Rpc::UnappendFiles const &command);
  DispatchResult handleCommand(Rpc::RemoveFiles const &command);
  DispatchResult handleCommand(Rpc::MoveFiles const &command);
  DispatchResult handleCommand(Rpc::MoveTracks const &command);
  DispatchResult handleCommand(Rpc::CanDrop const &command);
  DispatchResult handleCommand(Rpc::SetCopy const &command);
  DispatchResult handleCommand(Rpc::SetTrack const &command);
  DispatchResult handleCommand(Rpc::EditTracks const &command);
  DispatchResult handleCommand(Rpc::SetGlobal const &command);
  DispatchResult handleCommand(Rpc::Undo const &command);
  DispatchResult handleCommand(Rpc::Redo const &command);
  DispatchResult applyUndoRedo(bool undo);

  // Metadata, chapters, attachments, and cover art handlers (rpc_metadata.cpp)
  DispatchResult handleCommand(Rpc::ChaptersOf const &command);
  DispatchResult handleCommand(Rpc::EditTags const &command);
  DispatchResult handleCommand(Rpc::ReplaceMetadata const &command);
  DispatchResult handleCommand(Rpc::CoverArtContext const &command);
  DispatchResult handleCommand(Rpc::AddAttachments const &command);
  DispatchResult handleCommand(Rpc::RemoveAttachments const &command);
  DispatchResult handleCommand(Rpc::PreviewCoverArt const &command);
  DispatchResult handleCommand(Rpc::ApplyCoverArt const &command);
  DispatchResult handleCommand(Rpc::ViewAttachment const &command);

  // Execution and job queue handlers (rpc_run.cpp)
  DispatchResult handleCommand(Rpc::Run const &command);
  DispatchResult handleCommand(Rpc::Abort const &command);
  DispatchResult handleCommand(Rpc::Extract const &command);
  DispatchResult handleCommand(Rpc::AbortExtract const &command);
  DispatchResult handleCommand(Rpc::ListJobs const &command);
  DispatchResult handleCommand(Rpc::AddJob const &command);
  DispatchResult handleCommand(Rpc::RemoveJob const &command);
  DispatchResult handleCommand(Rpc::RunPending const &command);
};

}
