/*
   mkvtoolnix-core — termination signal handling
*/

#pragma once

#include "common/common_pch.h"

namespace mtx::gui::Core {

// Installs a POSIX SIGTERM handler without SA_RESTART so blocking stdin reads
// wake with EINTR and unwind through normal child-process cleanup.
void installTerminationSignalHandler();

bool terminationRequested();

}
