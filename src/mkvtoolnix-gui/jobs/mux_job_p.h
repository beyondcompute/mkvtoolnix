#pragma once

#include "common/common_pch.h"

#include "mkvtoolnix-gui/jobs/job_p.h"
#include "mkvtoolnix-gui/merge/mux_output.h"

namespace mtx::gui::Jobs {

class MuxJobPrivate: public JobPrivate {
public:
  mtx::gui::Merge::MuxConfigPtr config;
  bool aborted{};
  QByteArray bytesRead;
  std::unique_ptr<QTemporaryFile> settingsFile;
  std::unique_ptr<Merge::MuxOutput> output;
  QString workingDirectory;
  QVariantList approvedOutputFiles;
  QProcess process;

public:
  explicit MuxJobPrivate(Job::Status pStatus, mtx::gui::Merge::MuxConfigPtr const &pConfig);
};

}
