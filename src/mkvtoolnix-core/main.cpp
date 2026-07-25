/*
   mkvtoolnix-core — headless front-end support

   Phase 0 spike: prove that the merge domain layer can be driven from a
   QCoreApplication process with no QApplication and no widgets.

   Usage:
     mkvtoolnix-core build   <out.mtxcfg> <input>...   identify + defaults + save
     mkvtoolnix-core argv    <file.mtxcfg>             print the mkvmerge command line
     mkvtoolnix-core roundtrip <file.mtxcfg>           load -> save -> load -> save

   "argv" output must match what the Qt GUI shows under "Show command line"
   (merge/tool.cpp:663) for the same configuration.
*/

#include "common/common_pch.h"

#include <QCoreApplication>
#include <QStandardPaths>
#include <QStringList>

#include <cstdio>

#include "common/qt.h"
#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/command_line_options.h"
#include "mkvtoolnix-gui/util/file_identifier.h"
#include "mkvtoolnix-gui/util/settings.h"
#include "mkvtoolnix-gui/util/string.h"

using namespace mtx::gui;

// Mirrors Tab::setDefaultsFromSettingsForAddedFiles() (merge/input.cpp), which
// the GUI runs on freshly identified files before they reach the model.
static void
applyAddedFileSettings(Merge::SourceFile &file) {
  auto &cfg = Util::Settings::get();

  for (auto const &track : file.m_tracks) {
    if (cfg.m_disableCompressionForAllTrackTypes)
      track->m_compression = Merge::TrackCompression::None;

    if (cfg.m_disableDefaultTrackForSubtitles && track->isSubtitles())
      track->m_defaultTrackFlag = false;
  }
}

// Approximates the GUI's add-files path: Tab::addOrAppendIdentifiedFiles()
// (merge/input.cpp:1574) followed by SourceFileModel::addFilesAndTracks()
// (merge/source_file_model.cpp:342).
//
// KNOWN DIVERGENCE. Two steps of that path live in the Qt item models and are
// not reproduced here, so a configuration built by this function can differ
// from one the GUI would build for the same inputs:
//
//   * sorting files and tracks by type on insertion
//     (Settings::m_mergeSortFilesTracksByTypeWhenAdding, default true)
//   * reconstructing file.001/file.002 sequences into appended files
//     (Settings::m_mergeReconstructSequencesWhenAdding, default true)
//
// Both belong to the tree ownership that has to move out of
// SourceFileModel/TrackModel before an alternative front-end can be faithful.
// Until then, corpus seam B pins this function's behaviour, not the GUI's.
static bool
addFile(Merge::MuxConfig &config,
        QString const &fileName) {
  Util::FileIdentifier identifier{fileName};

  if (!identifier.identify()) {
    std::fprintf(stderr, "error: could not identify %s: %s: %s\n",
                 to_utf8(fileName).c_str(),
                 to_utf8(identifier.errorTitle()).c_str(),
                 to_utf8(identifier.errorText()).c_str());
    return false;
  }

  auto sourceFile = identifier.file();

  applyAddedFileSettings(*sourceFile);

  for (auto const &track : sourceFile->m_tracks)
    config.m_tracks << track.get();

  config.m_files << sourceFile;

  return true;
}

int
main(int argc,
     char **argv) {
  // Every mkvtoolnix binary does this first; the GUI at mkvtoolnix_gui.cpp:79,
  // mkvinfo at info/mkvinfo.cpp:24. Without it the translation machinery is
  // uninitialised and translatable_string_c::get_translated() segfaults.
  mtx_common_init("mkvtoolnix-core", argv[0]);

  QCoreApplication app{argc, argv};

  // MKVTOOLNIX_GUI_STATE_DIR relocates the configuration file but NOT the
  // identification cache, which Settings::cacheDirLocation() takes from
  // QStandardPaths::CacheLocation. Qt's test mode relocates every standard
  // path at once, which is what a reproducible run needs.
  if (!qgetenv("MTXCORE_TEST_MODE").isEmpty())
    QStandardPaths::setTestModeEnabled(true);

  QCoreApplication::setOrganizationName( Q("bunkus.org"));
  QCoreApplication::setOrganizationDomain(Q("bunkus.org"));
  QCoreApplication::setApplicationName(   Q("mkvtoolnix-gui"));

  auto args = QCoreApplication::arguments();

  if (args.size() < 3) {
    std::fprintf(stderr,
                 "usage: %s build     <out.mtxcfg> <input>...\n"
                 "       %s argv      <file.mtxcfg>\n"
                 "       %s roundtrip <file.mtxcfg>\n",
                 argv[0], argv[0], argv[0]);
    return 2;
  }

  auto command = args[1];

  // Skip the parts of Settings::load() that need a live QApplication.
  Util::Settings::s_headless = true;
  Util::Settings::get().load();

  try {
    if (command == Q("build")) {
      Merge::MuxConfig config;

      // Note there is no separate setDefaults() pass here: the defaults engine
      // (track.cpp:147-342) has already run inside FileIdentifier::identify()
      // (util/file_identifier.cpp:97), exactly as it does for the GUI. Calling
      // it a second time would re-run it over already-defaulted state and undo
      // applyAddedFileSettings().
      for (auto idx = 3; idx < args.size(); ++idx)
        if (!addFile(config, args[idx]))
          return 1;

      config.save(args[2]);
      std::printf("wrote %s (%d files, %d tracks)\n",
                  to_utf8(args[2]).c_str(),
                  static_cast<int>(config.m_files.size()),
                  static_cast<int>(config.m_tracks.size()));
      return 0;
    }

    auto config = Merge::MuxConfig::loadSettings(args[2]);

    if (!config) {
      std::fprintf(stderr, "error: could not load %s\n", to_utf8(args[2]).c_str());
      return 1;
    }

    if (command == Q("roundtrip")) {
      auto first = args[2] + Q(".rt1");
      config->save(first);
      auto reloaded = Merge::MuxConfig::loadSettings(first);
      auto second   = args[2] + Q(".rt2");
      reloaded->save(second);
      std::printf("%s\n%s\n", to_utf8(first).c_str(), to_utf8(second).c_str());
      return 0;
    }

    // Deliberately findErrorInStructure(), not verifyStructure(): the latter
    // pops a QMessageBox and calls mxexit(4).
    auto structureError = config->findErrorInStructure();

    if (!structureError.isEmpty()) {
      std::fprintf(stderr, "error: invalid structure: %s\n", to_utf8(structureError).c_str());
      return 1;
    }

    for (auto const &option : config->buildMkvmergeOptions().effectiveOptions(Util::EscapeShellUnix))
      std::printf("%s\n", to_utf8(option).c_str());

  } catch (std::exception const &ex) {
    std::fprintf(stderr, "error: %s\n", ex.what());
    return 1;
  }

  return 0;
}
