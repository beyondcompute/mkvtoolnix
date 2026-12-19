/*
   mkvtoolnix-core — JSON-RPC over stdio (internal shared helpers)

   Declarations shared across rpc.cpp, rpc_tracks.cpp, rpc_metadata.cpp, and
   rpc_run.cpp. Not part of the public Server interface.
*/

#pragma once

#include "common/common_pch.h"

#include <cstdint>
#include <optional>
#include <thread>
#include <utility>

#include <QJsonArray>
#include <QJsonObject>
#include <QString>
#include <QStringList>
#include <QVector>

#include "common/at_scope_exit.h"
#include "mkvtoolnix-core/rpc.h"
#include "mkvtoolnix-core/session.h"
#include "mkvtoolnix-gui/merge/attachment.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"

namespace mtx::gui::Core::RpcDetail {

QString nameForType(Merge::TrackType type);
QString attachmentId(Merge::Attachment const &attachment);
QString smallAttachmentId(QString const &parent);
std::optional<uint64_t> optionalUIntProperty(Merge::Track const &track, QString const &key);
std::optional<uint64_t> metadataEntries(Merge::Track const &row,
                                        QString const &path,
                                        QString &error,
                                        QJsonArray *values = nullptr);

QJsonObject stateObject(Session const &session,
                        bool refreshExtents = false,
                        QJsonArray notices = {});
DispatchResult committedEdit(Session const &session,
                             QJsonObject details,
                             bool refreshExtents = false);
void refreshDestination(Merge::MuxConfig &config);

enum class ChapterImport { Initial, Undoable };

struct PreparedOpenInputs {
  QStringList mediaPaths;
  QString     chapterPath;
};

std::optional<PreparedOpenInputs> classifyOpenInputs(QStringList const &paths,
                                                     bool classifyXml,
                                                     QString &error);
void applyImportedChapters(Merge::MuxConfig &config,
                           QString const &chapterPath,
                           ChapterImport mode,
                           QJsonArray &notices);
std::optional<QVector<Merge::SourceFilePtr>> identifyAll(QStringList const &paths,
                                                         QString &error);
void openFiles(Merge::MuxConfig &config,
               QVector<Merge::SourceFilePtr> const &identified);

template<typename Work, typename Cancel>
void
launchWorker(Session &session,
             Work work,
             Cancel cancelReservation) {
  session.scanThreadStarted();
  std::thread worker;
  try {
    worker = std::thread{[&session, work = std::move(work)]() {
      at_scope_exit_c finished([&session]() { session.scanThreadFinished(); });
      work();
    }};
  } catch (...) {
    cancelReservation();
    session.scanThreadFinished();
    throw;
  }
  worker.detach();
}

}
