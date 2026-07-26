/*
   mkvtoolnix-core — headless front-end support

   Reporting what a configuration contains.

   This exists because building a front-end against the core showed it could
   not be done without one. Every other command either produces a mkvmerge
   command line or writes a new .mtxcfg; none of them answers "what is in this
   configuration", so tools/mtx-tui had to open the .mtxcfg and interpret it —
   track type codes, the trackOrder pointer indirection, which keys are
   meaningful. That is exactly the format knowledge the seam is supposed to
   keep on this side.

   The shape here is deliberately not the .mtxcfg's. It is flat, ordered, and
   uses names rather than numeric codes, so a front-end can render it without
   knowing anything about how MuxConfig serialises. When the RPC layer arrives
   this is what merge.state should return.
*/

#pragma once

#include "common/common_pch.h"

#include "mkvtoolnix-gui/merge/mux_config.h"

namespace mtx::gui::Core {

// A front-end-facing description of the configuration, as JSON.
QString describeState(Merge::MuxConfig const &config);

}
