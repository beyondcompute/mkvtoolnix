/*
   mkvtoolnix-core — headless front-end support

   The automatic destination file name policy.

   This is the first piece of logic taken from Merge::Tab rather than from the
   item models — the ~800 lines of rules the GUI keeps inside a QWidget. It is
   worth getting right rather than reimplementing per front-end: it decides
   which file gets written, and two front-ends disagreeing here means somebody
   loses data.

   Two things had to change on the way out of the widget:

     * It returns a decision instead of performing one. Tab::setOutputFileNameMaybe()
       ends by calling p.ui->output->setText(); here the caller does that.
     * Its environment is injected. generateUniqueOutputFileName() reaches into
       MainWindow::jobTool()->model() to avoid colliding with queued jobs;
       that becomes a callback, which also makes it testable.

   See doc/frontend-decoupling/README.md finding 7 and "How the split was built" step 5.
*/

#pragma once

#include "common/common_pch.h"

#include <functional>

#include "mkvtoolnix-gui/merge/mux_config.h"

namespace mtx::gui::Core {

struct PendingJobOutput {
  QString destination;
  bool    splitting{};
};

struct DestinationEnv {
  // Defaults are the headless ones: the real filesystem and the on-disk job queue.
  std::function<bool(QString const &)>    fileExists;
  std::function<QVector<PendingJobOutput>()> pendingJobOutputs;

  static DestinationEnv defaults();
};

struct DestinationResult {
  QString destination;
  QString uniquenessSuffix;
  bool    changed{};
};

// The container extension implied by the tracks that will actually be muxed:
// webm > mk3d (any stereoscopic video) > mkv > mka > mks.
QString suggestOutputFileNameExtension(Merge::MuxConfig const &config);

// True when explicit WebM mode is enabled or the destination filename selects
// WebM compliance mode (matching mkvmerge's `.webm`/`.webma`/`.webmv` rule).
bool effectiveWebmMode(Merge::MuxConfig const &config);

// Computes the automatic destination path, anchoring on the top file in
// config.m_files (falling back to config.m_firstInputFileName when m_files is
// empty) rather than sticking to the raw first-added file. currentDestination
// is what the front-end is currently showing, used for the "don't override a
// manual edit" rule; pass an empty string when there is no such concept.
DestinationResult computeDestination(Merge::MuxConfig const &config,
                                     QString const &currentDestination,
                                     bool force,
                                     DestinationEnv const &env);

// Applies the result to the configuration, as the GUI does after setting the
// text field.
void applyDestination(Merge::MuxConfig &config, DestinationResult const &result);

}
