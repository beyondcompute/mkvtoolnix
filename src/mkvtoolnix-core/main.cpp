/*
   mkvtoolnix-core — headless front-end support

   Phase 0 spike: prove that the merge domain layer can be driven from a
   QCoreApplication process with no QApplication and no widgets.

   Usage:
     mkvtoolnix-core build   <out.mtxcfg> <input>...   identify + defaults + save
     mkvtoolnix-core argv    <file.mtxcfg>             print the mkvmerge command line
     mkvtoolnix-core roundtrip <file.mtxcfg>           load -> save -> load -> save
     mkvtoolnix-core remove  <in.mtxcfg> <out.mtxcfg> <index>...
                                                      remove top-level files by index

   "argv" output must match what the Qt GUI shows under "Show command line"
   (merge/tool.cpp:663) for the same configuration.
*/

#include "common/common_pch.h"

#include <QCoreApplication>
#include <QStandardPaths>
#include <QStringList>

#include <cstdio>

#include "common/list_utils.h"
#include "common/qt.h"
#include "mkvtoolnix-core/destination.h"
#include "mkvtoolnix-core/drop_rules.h"
#include "mkvtoolnix-core/file_adder.h"
#include "mkvtoolnix-core/file_mover.h"
#include "mkvtoolnix-core/job_queue.h"
#include "mkvtoolnix-core/mux_runner.h"
#include "mkvtoolnix-core/state.h"
#include "mkvtoolnix-core/tab_policy.h"
#include "mkvtoolnix-core/file_remover.h"
#include "mkvtoolnix-gui/merge/attachment.h"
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

// Identifies one file. Placement into the configuration is deliberately not
// done here: sequence reconstruction compares files against each other, so the
// whole batch has to be identified first -- which is also how the GUI does it,
// Tab::addOrAppendIdentifiedFiles() (merge/input.cpp:1574) taking a vector.
static Merge::SourceFilePtr
identifyFile(QString const &fileName) {
  Util::FileIdentifier identifier{fileName};

  if (!identifier.identify()) {
    std::fprintf(stderr, "error: could not identify %s: %s: %s\n",
                 to_utf8(fileName).c_str(),
                 to_utf8(identifier.errorTitle()).c_str(),
                 to_utf8(identifier.errorText()).c_str());
    return {};
  }

  auto sourceFile = identifier.file();

  applyAddedFileSettings(*sourceFile);

  return sourceFile;
}


// Index syntax: "N" addresses top-level file N, "N.M" the Mth file appended to
// it. Appended files are not in MuxConfig::m_files, so they cannot be reached
// by a single index -- and without a way to name them, the cross-parent
// migration path in moveFilesUpOrDown() cannot be exercised at all.
static Merge::SourceFile *
resolveFile(Merge::MuxConfig &config,
            QString const &spec) {
  auto parts   = spec.split(Q("."));
  auto fileIdx = parts[0].toInt();

  if ((fileIdx < 0) || (fileIdx >= config.m_files.size()))
    return nullptr;

  auto file = config.m_files.at(fileIdx).get();

  if (parts.size() == 1)
    return file;

  auto appendedIdx = parts[1].toInt();

  return ((appendedIdx >= 0) && (appendedIdx < file->m_appendedFiles.size()))
       ? file->m_appendedFiles.at(appendedIdx).get()
       : nullptr;
}


// Track addressing: "N" is top-level track N, "N.M" the Mth track appended to
// it. "root" is the drop target meaning "make these top-level".
static Merge::Track *
resolveTrack(Merge::MuxConfig &config,
             QString const &spec) {
  if (spec == Q("root"))
    return nullptr;

  auto parts    = spec.split(Q("."));
  auto trackIdx = parts[0].toInt();

  if ((trackIdx < 0) || (trackIdx >= config.m_tracks.size()))
    return nullptr;

  auto track = config.m_tracks.at(trackIdx);

  if (parts.size() == 1)
    return track;

  auto appendedIdx = parts[1].toInt();

  return ((appendedIdx >= 0) && (appendedIdx < track->m_appendedTracks.size()))
       ? track->m_appendedTracks.at(appendedIdx)
       : nullptr;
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
                 "       %s roundtrip <file.mtxcfg>\n"
                 "       %s remove    <in.mtxcfg> <out.mtxcfg> <index>...\n"
                 "       %s move      <in.mtxcfg> <out.mtxcfg> up|down <index>...\n"
                 "       %s candrop   <in.mtxcfg> <target> <track>...\n"
                 "       %s muxthis   <in.mtxcfg> <out.mtxcfg> <track> yes|no\n"
                 "       %s preflight <in.mtxcfg> [<out.mtxcfg>]\n"
                 "       %s attach    <in.mtxcfg> <out.mtxcfg> <file> [force]\n"
                 "       %s run       <in.mtxcfg>\n"
                 "       %s queue-add  <in.mtxcfg> [start]\n"
                 "       %s queue-list <any.mtxcfg>\n"
                 "       %s queue-run  <any.mtxcfg>\n"
                 "       %s state     <in.mtxcfg>\n"
                 "       %s add       <in.mtxcfg> <out.mtxcfg> <input>...\n"
                 "       %s set       <in.mtxcfg> <out.mtxcfg> <key> <value>\n",
                 argv[0], argv[0], argv[0], argv[0], argv[0], argv[0], argv[0], argv[0], argv[0],
                 argv[0], argv[0], argv[0], argv[0], argv[0], argv[0], argv[0]);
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
      QVector<Merge::SourceFilePtr> identified;

      for (auto idx = 3; idx < args.size(); ++idx) {
        auto file = identifyFile(args[idx]);

        if (!file)
          return 1;

        identified << file;
      }

      Core::addFilesAndTracks(config, identified);

      // Tab::addOrAppendIdentifiedFiles() runs this between the model update
      // and the destination, and the destination can be derived from the title,
      // so the order matters (merge/input.cpp:1603).
      Core::applyTitleFromFiles(config, identified);

      // Tab does this last, after the models have settled
      // (merge/input.cpp:1605).
      Core::applyDestination(config, Core::computeDestination(config, {}, false, Core::DestinationEnv::defaults()));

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

    if (command == Q("remove")) {
      if (args.size() < 5) {
        std::fprintf(stderr, "error: remove needs an output file and at least one index\n");
        return 2;
      }

      QList<Merge::SourceFile *> toRemove;

      for (auto idx = 4; idx < args.size(); ++idx) {
        auto file = resolveFile(*config, args[idx]);

        if (!file) {
          std::fprintf(stderr, "error: cannot resolve file %s\n", to_utf8(args[idx]).c_str());
          return 1;
        }

        toRemove << file;
      }

      Core::removeFiles(*config, toRemove);
      config->save(args[3]);

      std::printf("wrote %s (%d files, %d tracks)\n",
                  to_utf8(args[3]).c_str(),
                  static_cast<int>(config->m_files.size()),
                  static_cast<int>(config->m_tracks.size()));
      return 0;
    }

    if (mtx::included_in(command, Q("queue-add"), Q("queue-list"), Q("queue-run"))) {
      Core::JobQueue queue;
      queue.load();

      if (command == Q("queue-add")) {
        queue.add(config, QFileInfo{config->m_destination}.fileName(), (args.size() >= 4) && (args[3] == Q("start")));
        queue.save();
        std::printf("queued (%d job(s))\n", static_cast<int>(queue.jobs().size()));
        return 0;
      }

      if (command == Q("queue-list")) {
        for (auto const &job : queue.jobs())
          std::printf("%s %s %s\n",
                      to_utf8(job->uuid.toString()).c_str(),
                      to_utf8(Core::describeStatus(job->status)).c_str(),
                      to_utf8(job->description).c_str());
        return 0;
      }

      Core::MuxCallbacks callbacks;
      callbacks.progress = [](unsigned percent) { std::printf("progress %u\n", percent); };
      callbacks.line     = [](QString const &text, char kind) {
        std::printf("%s %s\n", 'w' == kind ? "warning" : 'e' == kind ? "error" : "info", to_utf8(text).c_str());
      };

      auto ran = queue.runPending(callbacks);

      std::printf("ran %u job(s)\n", ran);

      for (auto const &job : queue.jobs())
        std::printf("%s %s\n", to_utf8(Core::describeStatus(job->status)).c_str(), to_utf8(job->description).c_str());

      return 0;
    }

    if (command == Q("state")) {
      std::printf("%s", to_utf8(Core::describeState(*config)).c_str());
      return 0;
    }

    // "build" always starts from nothing, so without this a front-end cannot
    // add a second batch of files without discarding every edit made so far.
    if (command == Q("add")) {
      if (args.size() < 5) {
        std::fprintf(stderr, "error: add needs an output file and at least one input\n");
        return 2;
      }

      QVector<Merge::SourceFilePtr> identified;

      for (auto idx = 4; idx < args.size(); ++idx) {
        auto file = identifyFile(args[idx]);

        if (!file)
          return 1;

        identified << file;
      }

      Core::addFilesAndTracks(*config, identified);
      Core::applyTitleFromFiles(*config, identified);
      Core::applyDestination(*config, Core::computeDestination(*config, config->m_destination, false, Core::DestinationEnv::defaults()));

      config->save(args[3]);
      std::printf("added %d file(s)\n", static_cast<int>(identified.size()));
      return 0;
    }

    // Global settings had to be changed by editing the .mtxcfg by hand, which
    // means a front-end reimplementing the format it was meant to be shielded
    // from.
    if (command == Q("set")) {
      if (args.size() < 6) {
        std::fprintf(stderr, "error: set needs an output file, a key and a value\n");
        return 2;
      }

      auto key   = args[4];
      auto value = args[5];

      if      (key == Q("destination")) { config->m_destination = value; config->m_destinationAuto.clear(); }
      else if (key == Q("title"))         config->m_title = value;
      else if (key == Q("webm"))          config->m_webmMode = value == Q("yes");
      else if (key == Q("split-mode"))    config->m_splitMode = static_cast<Merge::MuxConfig::SplitMode>(value.toInt());
      else if (key == Q("split-options")) config->m_splitOptions = value;
      else {
        std::fprintf(stderr, "error: unknown key %s\n", to_utf8(key).c_str());
        return 2;
      }

      config->save(args[3]);
      std::printf("%s = %s\n", to_utf8(key).c_str(), to_utf8(value).c_str());
      return 0;
    }

    if (command == Q("run")) {
      auto structureError = config->findErrorInStructure();

      if (!structureError.isEmpty()) {
        std::fprintf(stderr, "error: invalid structure: %s\n", to_utf8(structureError).c_str());
        return 1;
      }

      Core::MuxCallbacks callbacks;
      callbacks.progress = [](unsigned percent) { std::printf("progress %u\n", percent); };
      callbacks.line     = [](QString const &text, char kind) {
        std::printf("%s %s\n", 'w' == kind ? "warning" : 'e' == kind ? "error" : "info", to_utf8(text).c_str());
      };

      auto outcome = Core::runMux(*config, callbacks);

      std::printf("status %s\nexit %d\nwarnings %u\nerrors %u\n",
                  to_utf8(outcome.describe()).c_str(), outcome.exitCode, outcome.warnings, outcome.errors);

      return outcome.status == Core::MuxOutcome::Status::Failed ? 1 : 0;
    }

    if (command == Q("attach")) {
      if (args.size() < 5) {
        std::fprintf(stderr, "error: attach needs an output file and a file to attach\n");
        return 2;
      }

      auto alwaysAdd  = (args.size() >= 6) && (args[5] == Q("force"));
      auto admission  = Core::prepareAttachment(*config, args[4], alwaysAdd);

      if (!admission.ok()) {
        std::printf("refused: %s (%s)\n",
                    admission.outcome == Core::AttachmentAdmission::Outcome::TooLarge ? "too large" : "duplicate name",
                    to_utf8(admission.detail).c_str());
        return 0;
      }

      config->m_attachments << admission.attachment;
      config->save(args[3]);

      std::printf("attached %s (%s)\n",
                  to_utf8(admission.attachment->m_fileName).c_str(),
                  to_utf8(admission.attachment->m_MIMEType).c_str());
      return 0;
    }

    if (command == Q("preflight")) {
      // What a front-end must ask before starting a mux.
      auto modified = Core::ensureAtLeastOneTrackEnabled(*config);
      auto question = Core::checkMissingAudioTrack(*config);
      auto existing = Core::findExistingDestination(*config);

      std::printf("enabledTrackAdjusted: %s\n", modified ? "yes" : "no");
      std::printf("question: %s\n", question ? to_utf8(*question).c_str() : "(none)");
      std::printf("wouldOverwrite: %s\n", existing ? to_utf8(*existing).c_str() : "(nothing)");

      if (args.size() >= 4)
        config->save(args[3]);

      return 0;
    }

    if (command == Q("muxthis")) {
      if (args.size() < 6) {
        std::fprintf(stderr, "error: muxthis needs an output file, a track and yes|no\n");
        return 2;
      }

      auto track = resolveTrack(*config, args[4]);

      if (!track) {
        std::fprintf(stderr, "error: cannot resolve track %s\n", to_utf8(args[4]).c_str());
        return 1;
      }

      auto applied = Core::setMuxThis(*track, args[5] == Q("yes"));

      config->save(args[3]);
      std::printf("applied %s\n", applied ? "yes" : "no");
      return 0;
    }

    if (command == Q("candrop")) {
      if (args.size() < 5) {
        std::fprintf(stderr, "error: candrop needs a target and at least one track\n");
        return 2;
      }

      QList<Merge::Track *> selected;

      for (auto idx = 4; idx < args.size(); ++idx)
        selected << resolveTrack(*config, args[idx]);

      auto verdict = Core::canDropTracks(selected, resolveTrack(*config, args[3]));

      std::printf("%s: %s\n", verdict.allowed() ? "allowed" : "denied", to_utf8(verdict.describe()).c_str());
      return 0;
    }

    if (command == Q("move")) {
      if (args.size() < 6) {
        std::fprintf(stderr, "error: move needs an output file, a direction and at least one index\n");
        return 2;
      }

      auto up = args[4] == Q("up");
      QList<Merge::SourceFile *> toMove;

      for (auto idx = 5; idx < args.size(); ++idx) {
        auto file = resolveFile(*config, args[idx]);

        if (!file) {
          std::fprintf(stderr, "error: cannot resolve file %s\n", to_utf8(args[idx]).c_str());
          return 1;
        }

        toMove << file;
      }

      Core::moveFilesUpOrDown(*config, toMove, up);
      config->save(args[3]);

      std::printf("wrote %s\n", to_utf8(args[3]).c_str());
      return 0;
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
