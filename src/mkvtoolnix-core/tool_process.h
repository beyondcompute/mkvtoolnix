/*
   mkvtoolnix-core — headless front-end support

   Shared QProcess runner for mkvmerge/mkvextract invocations using --gui-mode.
*/

#pragma once

#include "common/common_pch.h"

#include <QString>
#include <QStringList>

#include "mkvtoolnix-core/mux_runner.h"

namespace mtx::gui::Core {

struct ToolProcessOptions {
  QString     toolName;
  QString     executable;
  QStringList arguments;
  QString     workingDirectory{};
  unsigned    progressBase{0};
  unsigned    progressSpan{100};
  bool        parsePlainWarningError{false};
  bool        errorLineFailsOutcome{false};
};

void reportToolLine(MuxOutcome &outcome,
                    MuxCallbacks const &callbacks,
                    QString const &text,
                    char kind,
                    bool errorLineFailsOutcome = true);

MuxOutcome::Status runToolProcess(ToolProcessOptions const &options,
                                  MuxOutcome &outcome,
                                  MuxCallbacks const &callbacks);

}
