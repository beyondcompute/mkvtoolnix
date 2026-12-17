/*
   mkvtoolnix-core — headless front-end support

   Verify that saved Matroska track bindings (`track_id`, TrackType, CodecID,
   and TrackUID) still match the file currently on disk.
*/

#pragma once

#include "common/common_pch.h"

#include <QList>
#include <QString>

#include "mkvtoolnix-core/file_extent.h"
#include "mkvtoolnix-gui/merge/enums.h"

namespace mtx::gui::Merge {
class MuxConfig;
}

namespace mtx::gui::Core {

struct ExpectedMatroskaTrack {
  int64_t          trackId{};
  Merge::TrackType type{};
  QString          codecId;
  uint64_t         uid{};
};

struct ExpectedMatroskaSource {
  QString                      path;
  QList<ExpectedMatroskaTrack> tracks;
};

struct TrackedMatroskaSource {
  ExpectedMatroskaSource source;
  FileExtent             extent;
};

QList<ExpectedMatroskaSource> collectMatroskaConfigBindings(Merge::MuxConfig const &config,
                                                            QString const &workingDirectory = {});

bool verifyMatroskaSources(QList<ExpectedMatroskaSource> const &sources,
                           QString &error);

bool captureAndVerifyMatroskaConfigBindings(Merge::MuxConfig const &config,
                                            QString const &workingDirectory,
                                            QList<TrackedMatroskaSource> &captured,
                                            QString &error);

bool verifyMatroskaTrackBinding(QString const &fileName,
                                int64_t trackId,
                                Merge::TrackType expectedType,
                                QString const &expectedCodecId,
                                uint64_t expectedUid,
                                QString &error,
                                QString *actualCodecId = nullptr);

bool verifyMatroskaConfigBindings(Merge::MuxConfig const &config,
                                  QString const &workingDirectory,
                                  QString &error);

}
