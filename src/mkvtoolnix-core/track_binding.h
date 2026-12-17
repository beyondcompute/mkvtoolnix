/*
   mkvtoolnix-core — headless front-end support

   Verify that saved Matroska track bindings (`track_id`, TrackType, CodecID,
   and TrackUID) still match the file currently on disk.
*/

#pragma once

#include "common/common_pch.h"

#include <QString>

#include "mkvtoolnix-gui/merge/enums.h"

namespace mtx::gui::Merge {
class MuxConfig;
}

namespace mtx::gui::Core {

bool verifyMatroskaTrackBinding(QString const &fileName,
                                int64_t trackId,
                                Merge::TrackType expectedType,
                                QString const &expectedCodecId,
                                uint64_t expectedUid,
                                QString &error,
                                QString const &expectedSubtitleExtension = {});

bool verifyMatroskaConfigBindings(Merge::MuxConfig const &config,
                                  QString const &workingDirectory,
                                  QString &error);

}
