/*
   mkvtoolnix-core — headless front-end support

   Link-time stubs for the handful of GUI entry points referenced by the
   domain-layer objects the core links.

   The build system compiles every source file exactly once and places the .o
   next to it (Rakefile:104), so there is no way to build a "headless variant"
   of a translation unit with -D flags. The seam therefore has to be at link
   time: the core simply does not link app.o, main_window.o, program_runner.o,
   unix_font.o, command_line_dialog.o or file_dialog.o, and supplies the five
   symbols those objects would have provided.

   This is legal — the GUI and the core are separate link units, so there is no
   ODR violation. App is never constructed here.
*/

#include "common/common_pch.h"

#include <QDir>
#include <QFont>
#include <QStandardPaths>

#include "common/qt.h"

namespace mtx::gui {

namespace Jobs {
class ProgramRunner;
}

class App {
public:
  static QString settingsBaseGroupName();
  static Jobs::ProgramRunner &programRunner();
};

// Must match App::settingsBaseGroupName() in app.cpp:569-572 exactly: it names
// the group every .mtxcfg is written under, so a mismatch silently breaks
// loading of existing configuration files.
QString
App::settingsBaseGroupName() {
  return Q("MKVToolNix GUI Settings");
}

// Only reached from Settings::addDefaultRunProgramConfigurations(), which
// Settings::load() skips when Settings::s_headless is set. If this ever fires,
// the guard has been lost — fail loudly rather than return a bogus reference.
Jobs::ProgramRunner &
App::programRunner() {
  std::fprintf(stderr, "mkvtoolnix-core: App::programRunner() called in a headless process\n");
  std::abort();
}

namespace Util {

// Real implementation lives in util/unix_font.cpp / windows_font.cpp and calls
// App::font(). Nothing on the merge path uses the result.
QFont
defaultUiFont() {
  return QFont{};
}

// Verbatim copy of util/file_dialog.cpp:15-32. Pure QtCore — no widgets — but
// it currently lives in a QFileDialog translation unit, so linking it would
// drag the widget layer in. Called from settings.cpp for lastConfigDir() and
// lastOpenDir(). Phase 1 should move the original to util/file.cpp and delete
// this copy.
QString
dirPath(QString const &dir) {
  auto path = dir;

  if (path.isEmpty() || (path == Q(".")))
    path = QStandardPaths::writableLocation(QStandardPaths::MoviesLocation);

  if (path.isEmpty() || (path == Q(".")))
    path = QDir::currentPath();

  if (!QDir::toNativeSeparators(path).endsWith(QDir::separator()))
    path += Q("/");

  return QDir::fromNativeSeparators(path);
}

QString
dirPath(QDir const &dir) {
  return dirPath(dir.path());
}

}

namespace Merge {

class CommandLineDialog {
public:
  static int platformDependentDefaultMode();
};

// Mirrors the default the GUI picks per platform; see merge/command_line_dialog.cpp.
int
CommandLineDialog::platformDependentDefaultMode() {
#if defined(SYS_WINDOWS)
  return 0;
#else
  return 1;
#endif
}

}

}
