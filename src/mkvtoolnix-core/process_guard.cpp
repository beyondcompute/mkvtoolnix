/*
   mkvtoolnix-core — termination signal handling
*/

#include "common/common_pch.h"

#include "mkvtoolnix-core/process_guard.h"

#include <atomic>

#if !defined(SYS_WINDOWS)
# include <csignal>
#endif

namespace mtx::gui::Core {

namespace {

std::atomic<bool> s_terminationRequested{false};

#if !defined(SYS_WINDOWS)
void
handleTerminationSignal(int) {
  s_terminationRequested.store(true, std::memory_order_release);
}
#endif

} // anonymous namespace

void
installTerminationSignalHandler() {
#if !defined(SYS_WINDOWS)
  struct sigaction action{};
  action.sa_handler = handleTerminationSignal;
  // Leave SA_RESTART clear so blocking stdin reads wake promptly on EINTR.
  action.sa_flags   = 0;
  sigemptyset(&action.sa_mask);
  ::sigaction(SIGTERM, &action, nullptr);
#endif
}

bool
terminationRequested() {
  return s_terminationRequested.load(std::memory_order_acquire);
}

}
