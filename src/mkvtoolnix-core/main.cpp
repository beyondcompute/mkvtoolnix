/*
   mkvtoolnix-core — headless front-end support

   Phase 0 spike: prove that the merge domain layer can be driven from a
   QCoreApplication process with no QApplication and no widgets.

   Usage:
     mkvtoolnix-core build   <out.mtxcfg> <input>...   identify + defaults + save
     mkvtoolnix-core argv    <file.mtxcfg>             print the mkvmerge command line
     mkvtoolnix-core roundtrip <in.mtxcfg> <out1.mtxcfg> <out2.mtxcfg>
                                                      load -> save -> load -> save
     mkvtoolnix-core remove  <in.mtxcfg> <out.mtxcfg> <index>...
                                                      remove top-level files by index
     mkvtoolnix-core serve                            JSON-RPC over stdin/stdout

   "argv" output must match what the Qt GUI shows under "Show command line"
   (merge/tool.cpp:663) for the same configuration.
*/

#include "common/common_pch.h"

#include <QCoreApplication>
#include <QStandardPaths>
#include <QJsonValue>
#include <QStringList>

#include <cstdio>
#include <stdexcept>
#if defined(SYS_WINDOWS)
# include <fcntl.h>
# include <io.h>
#else
# include <csignal>
#endif

#include "common/list_utils.h"
#include "common/output.h"
#include "common/qt.h"
#include "mkvtoolnix-core/cover_art.h"
#include "mkvtoolnix-core/destination.h"
#include "mkvtoolnix-core/drop_rules.h"
#include "mkvtoolnix-core/file_adder.h"
#include "mkvtoolnix-core/global_props.h"
#include "mkvtoolnix-core/file_mover.h"
#include "mkvtoolnix-core/job_queue.h"
#include "mkvtoolnix-core/mux_runner.h"
#include "mkvtoolnix-core/process_guard.h"
#include "mkvtoolnix-core/rpc.h"
#include "mkvtoolnix-core/session.h"
#include "mkvtoolnix-core/tab_policy.h"
#include "mkvtoolnix-core/track_mover.h"
#include "mkvtoolnix-core/file_remover.h"
#include "mkvtoolnix-gui/merge/attachment.h"
#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/util/command_line_options.h"
#include "mkvtoolnix-gui/util/file_identifier.h"
#include "mkvtoolnix-gui/util/settings.h"
#include "mkvtoolnix-gui/util/string.h"

using namespace mtx::gui;

// These now live in session.{h,cpp} so the RPC server can reach them too. The
// CLI keeps its own thin wrappers: it reports identification failures on
// stderr and addresses objects positionally, neither of which belongs in the
// shared layer.
static Merge::SourceFilePtr
identifyFile(QString const &fileName) {
  QString error;
  auto file = Core::identifyFile(fileName, error);

  if (!file)
    std::fprintf(stderr, "error: could not identify %s: %s\n",
                 to_utf8(fileName).c_str(), to_utf8(error).c_str());

  return file;
}

static Merge::SourceFile *
resolveFile(Merge::MuxConfig &config, QString const &spec) {
  return Core::resolveFileByIndex(config, spec);
}

static Merge::Track *
resolveTrack(Merge::MuxConfig &config, QString const &spec) {
  return Core::resolveTrackByIndex(config, spec);
}

static bool
saveProjectSafely(Merge::MuxConfig &config,
                  QString const &path,
                  QStringList const &extraProtected = {}) {
  auto options = config.buildMkvmergeOptions().effectiveOptions(Util::DontEscape);
  auto inputs  = Merge::protectedInputPaths(config, options, Merge::OutputProtectionTarget::ProjectSave);
  inputs << extraProtected;
  if (Merge::isSourcePath(path, inputs)) {
    std::fprintf(stderr, "error: saving %s would overwrite a source file\n", to_utf8(path).c_str());
    return false;
  }

  config.save(path);
  return true;
}

namespace {

// Everything mtx says about itself, sent to stderr.
//
// mm_stdio_c writes to stdout, which in serve mode is the protocol. Rather than
// silence the library -- a warning about a damaged file is worth having -- it is
// moved to the stream a client already treats as chatter.
class StderrIo: public mm_io_c {
public:
  virtual uint64_t getFilePointer() override {
    return 0;
  }
  virtual void setFilePointer(int64_t, libebml::seek_mode = libebml::seek_beginning) override {
  }
  virtual void close() override {
  }
  virtual bool eof() override {
    return false;
  }
  virtual std::string get_file_name() const override {
    return {};
  }
  virtual void flush() override {
    std::fflush(stderr);
  }

protected:
  virtual uint32_t _read(void *, size_t) override {
    return 0;
  }
  virtual size_t _write(void const *buffer, size_t size) override {
    return std::fwrite(buffer, 1, size, stderr);
  }
};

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

  // Verify the relocation took, rather than trusting that asking for it was
  // enough -- and after the organisation and application names are set, since
  // the cache path is built from them.
  if (!qgetenv("MTXCORE_TEST_MODE").isEmpty()) {
    auto cacheDir = QStandardPaths::writableLocation(QStandardPaths::CacheLocation);

    if (!cacheDir.contains(Q(".qttest"))) {
      std::fprintf(stderr,
                   "mkvtoolnix-core: MTXCORE_TEST_MODE is set but the cache location was not\n"
                   "relocated -- it is still %s.\n"
                   "Refusing to run rather than write into the user's real cache.\n",
                   to_utf8(cacheDir).c_str());
      return 2;
    }
  }

  auto args = QCoreApplication::arguments();

  // Skip the parts of Settings::load() that need a live QApplication. This has
  // to happen before any command runs, "serve" included: the settings drive the
  // defaults engine and the destination policy, and a server started without
  // them silently produced no destination at all.
  Util::Settings::s_headless = true;
  Util::Settings::get().load();

  // "serve" takes no configuration argument -- it is handed one over the
  // protocol -- so it has to be answered before the usage check that every
  // other command needs.
  if ((args.size() == 2) && (args[1] == Q("serve"))) {
#if defined(SYS_WINDOWS)
    _setmode(_fileno(stdin),  _O_BINARY);
    _setmode(_fileno(stdout), _O_BINARY);
#else
    std::signal(SIGPIPE, SIG_IGN);
    Core::installTerminationSignalHandler();
#endif
    // The protocol owns stdout. Everything mkvtoolnix's libraries say about
    // themselves -- kax_file_c warning about an unknown ID, a reader remarking
    // on what it found -- goes through g_mm_stdio, which is stdout too, and a
    // single line of it lands in the middle of a Content-Length frame and ends
    // the conversation.
    //
    // This never mattered while every heavy read was a subprocess whose output
    // we captured. Measuring now walks the file in this process, so the
    // isolation a subprocess gave for free has to be arranged: chatter goes to
    // stderr, where a client already expects it and where the corpus client
    // already filters it.
    g_mm_stdio = std::shared_ptr<mm_io_c>(new StderrIo);

    // Library parsers (such as cue_parser and mm_text_io on UTF-32 BOMs) can
    // call mxerror() directly even when callers ask for exception_on_error.
    // Leaving default_mxerror in place would exit(2) and drop the user's open
    // session; throwing keeps failures inside Server/metadataEntries try/catch.
    set_mxmsg_handler(MXMSG_ERROR, [](unsigned int, std::string const &error) {
      auto message = error;
      while (!message.empty() && ((message.back() == '\n') || (message.back() == '\r')))
        message.pop_back();
      throw std::runtime_error{message};
    });

    Core::Session session;
    Core::Server server{session};
    return server.serve();
  }

  if (args.size() < 3) {
    std::fprintf(stderr,
                 "usage: %s build     <out.mtxcfg> <input>...\n"
                 "       %s argv      <file.mtxcfg>\n"
                 "       %s roundtrip <in.mtxcfg> <out1.mtxcfg> <out2.mtxcfg>\n"
                 "       %s remove    <in.mtxcfg> <out.mtxcfg> <index>...\n"
                 "       %s move      <in.mtxcfg> <out.mtxcfg> up|down <index>...\n"
                 "       %s movetracks <in.mtxcfg> <out.mtxcfg> up|down <index>...\n"
                 "       %s append    <in.mtxcfg> <out.mtxcfg> <target> <input>...\n"
                 "       %s candrop   <in.mtxcfg> <target> <track>...\n"
                 "       %s muxthis   <in.mtxcfg> <out.mtxcfg> <track> yes|no\n"
                 "       %s preflight <in.mtxcfg> [<out.mtxcfg>]\n"
                 "       %s attach    <in.mtxcfg> <out.mtxcfg> <file> [force]\n"
                 "       %s run       <in.mtxcfg> [--overwrite] [--allow-incomplete]\n"
                 "       %s queue-add  <in.mtxcfg> [start]\n"
                 "       %s queue-list <any.mtxcfg>\n"
                 "       %s queue-run  <any.mtxcfg>\n"
                 "       %s add       <in.mtxcfg> <out.mtxcfg> <input>...\n"
                 "       %s set       <in.mtxcfg> <out.mtxcfg> <key> <value>\n"
                 "       %s serve\n",
                 argv[0], argv[0], argv[0], argv[0], argv[0], argv[0], argv[0], argv[0], argv[0],
                 argv[0], argv[0], argv[0], argv[0], argv[0], argv[0], argv[0], argv[0], argv[0]);
    return 2;
  }

  auto command = args[1];

  try {
    if (command == Q("build")) {
      if (args.size() < 4) {
        std::fprintf(stderr, "error: build needs an output file and at least one input\n");
        return 2;
      }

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

      if (!saveProjectSafely(config, args[2]))
        return 1;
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

      auto preRemovalInputs = Merge::protectedInputPaths(*config, config->buildMkvmergeOptions().effectiveOptions(Util::DontEscape), Merge::OutputProtectionTarget::ProjectSave);
      Core::removeFiles(*config, toRemove);
      if (!saveProjectSafely(*config, args[3], preRemovalInputs))
        return 1;

      std::printf("wrote %s (%d files, %d tracks)\n",
                  to_utf8(args[3]).c_str(),
                  static_cast<int>(config->m_files.size()),
                  static_cast<int>(config->m_tracks.size()));
      return 0;
    }

    if (mtx::included_in(command, Q("queue-add"), Q("queue-list"), Q("queue-run"))) {
      Core::JobQueue queue;
      if ((command != Q("queue-list")) && !queue.lockForWriting()) {
        std::fprintf(stderr, "error: the job queue could not be locked for writing\n");
        return 1;
      }
      queue.load();

      if (command == Q("queue-add")) {
        QString error;
        if (!queue.add(config, QFileInfo{config->m_destination}.fileName(), (args.size() >= 4) && (args[3] == Q("start")), {}, &error)) {
          std::fprintf(stderr, "error: %s\n", to_utf8(error).c_str());
          return 1;
        }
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

      Core::installTerminationSignalHandler();
      Core::MuxCallbacks callbacks;
      callbacks.progress = [](unsigned percent) { std::printf("progress %u\n", percent); };
      callbacks.line     = [](QString const &text, char kind) {
        std::printf("%s %s\n", 'w' == kind ? "warning" : 'e' == kind ? "error" : "info", to_utf8(text).c_str());
      };
      callbacks.stopping = []() { return Core::terminationRequested(); };

      unsigned failed = 0;
      auto ran = queue.runPending(callbacks, &failed);

      std::printf("ran %u job(s)\n", ran);

      for (auto const &job : queue.jobs())
        std::printf("%s %s\n", to_utf8(Core::describeStatus(job->status)).c_str(), to_utf8(job->description).c_str());

      return failed > 0 ? 1 : 0;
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
      Core::clearCollidingSmallCoverData(*config);
      Core::applyTitleFromFiles(*config, identified);
      Core::applyDestination(*config, Core::computeDestination(*config, config->m_destination, false, Core::DestinationEnv::defaults()));

      if (!saveProjectSafely(*config, args[3]))
        return 1;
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

      // The same table the RPC layer uses, so the two front doors cannot drift
      // apart on which fields exist or what their values mean.
      QString error;
      auto applied = Core::setGlobalProperty(*config, args[4], QJsonValue{args[5]}, error);

      if (!applied) {
        std::fprintf(stderr, "error: %s\n", to_utf8(error).c_str());
        return 2;
      }

      if (!saveProjectSafely(*config, args[3]))
        return 1;
      std::printf("%s = %s\n", to_utf8(args[4]).c_str(),
                  to_utf8(applied->isBool() ? (applied->toBool() ? Q("yes") : Q("no"))
                          : applied->isDouble() ? QString::number(applied->toInt())
                          : applied->toString()).c_str());
      return 0;
    }

    if (command == Q("run")) {
      auto structureError = config->findErrorInStructure();

      if (!structureError.isEmpty()) {
        std::fprintf(stderr, "error: invalid structure: %s\n", to_utf8(structureError).c_str());
        return 1;
      }

      Core::installTerminationSignalHandler();
      Core::MuxCallbacks callbacks;
      callbacks.progress = [](unsigned percent) { std::printf("progress %u\n", percent); };
      callbacks.line     = [](QString const &text, char kind) {
        std::printf("%s %s\n", 'w' == kind ? "warning" : 'e' == kind ? "error" : "info", to_utf8(text).c_str());
      };
      callbacks.stopping = []() { return Core::terminationRequested(); };

      auto flags = args.mid(3);
      auto outcome = Core::runMux(*config, callbacks, flags.contains(Q("--overwrite")), {}, flags.contains(Q("--allow-incomplete")));

      std::printf("status %s\nexit %d\nwarnings %u\nerrors %u\n",
                  to_utf8(outcome.describe()).c_str(), outcome.exitCode, outcome.warnings, outcome.errors);

      return outcome.status == Core::MuxOutcome::Status::Failed ? 1 : 0;
    }

    if (command == Q("attach")) {
      if (args.size() < 5) {
        std::fprintf(stderr, "error: attach needs an output file and a file to attach\n");
        return 2;
      }

      if (Core::effectiveWebmMode(*config)) {
        std::fprintf(stderr, "error: WebM does not support attachments\n");
        return 1;
      }

      QFileInfo info{args[4]};
      if (!info.isFile() || !info.isReadable() || (info.size() <= 0)) {
        std::fprintf(stderr, "error: cannot attach %s\n", to_utf8(args[4]).c_str());
        return 1;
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
      Core::clearCollidingSmallCoverData(*config);
      if (!saveProjectSafely(*config, args[3]))
        return 1;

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

      if ((args.size() >= 4) && !saveProjectSafely(*config, args[3]))
        return 1;

      return 0;
    }

    if (command == Q("muxthis")) {
      if (args.size() < 6) {
        std::fprintf(stderr, "error: muxthis needs an output file, a track and yes|no\n");
        return 2;
      }

      if ((args[5] != Q("yes")) && (args[5] != Q("no"))) {
        std::fprintf(stderr, "error: muxthis value must be yes or no\n");
        return 2;
      }

      auto track = resolveTrack(*config, args[4]);

      if (!track) {
        std::fprintf(stderr, "error: cannot resolve track %s\n", to_utf8(args[4]).c_str());
        return 1;
      }

      auto const wanted = args[5] == Q("yes");
      if (auto error = Core::validateTrackCopy(*config, *track, wanted); error) {
        std::fprintf(stderr, "error: %s\n", to_utf8(*error).c_str());
        return 1;
      }

      Core::applyTrackCopy(*config, *track, wanted);
      auto applied = Core::effectiveTrackCopy(*config, *track);

      if (!saveProjectSafely(*config, args[3]))
        return 1;
      std::printf("applied %s\n", applied ? "yes" : "no");
      return 0;
    }

    if (command == Q("candrop")) {
      if (args.size() < 5) {
        std::fprintf(stderr, "error: candrop needs a target and at least one track\n");
        return 2;
      }

      Merge::Track *target{};
      if (args[3] != Q("root")) {
        target = resolveTrack(*config, args[3]);
        if (!target) {
          std::fprintf(stderr, "error: cannot resolve target track %s\n", to_utf8(args[3]).c_str());
          return 1;
        }
      }

      QList<Merge::Track *> selected;

      for (auto idx = 4; idx < args.size(); ++idx) {
        auto track = resolveTrack(*config, args[idx]);
        if (!track) {
          std::fprintf(stderr, "error: cannot resolve track %s\n", to_utf8(args[idx]).c_str());
          return 1;
        }
        selected << track;
      }

      auto verdict = Core::canDropTracks(selected, target);

      std::printf("%s: %s\n", verdict.allowed() ? "allowed" : "denied", to_utf8(verdict.describe()).c_str());
      return 0;
    }

    if (command == Q("append")) {
      if (args.size() < 6) {
        std::fprintf(stderr, "error: append needs an output file, a target file and at least one input\n");
        return 2;
      }

      auto target = resolveFile(*config, args[4]);

      if (!target) {
        std::fprintf(stderr, "error: cannot resolve file %s\n", to_utf8(args[4]).c_str());
        return 1;
      }

      if (target->isAdditionalPart()) {
        std::fprintf(stderr, "error: %s is an additional part and cannot be appended to\n", to_utf8(args[4]).c_str());
        return 1;
      }

      auto hasRegularTrack = std::any_of(config->m_tracks.begin(), config->m_tracks.end(),
                                         [](auto const *track) { return track->isRegular(); });
      if (!hasRegularTrack) {
        std::fprintf(stderr, "error: there are no regular tracks to append to\n");
        return 1;
      }

      QVector<Merge::SourceFilePtr> identified;

      for (auto idx = 5; idx < args.size(); ++idx) {
        auto file = identifyFile(args[idx]);

        if (!file)
          return 1;

        identified << file;
      }

      Core::appendFilesTo(*config, target, identified);
      Core::clearCollidingSmallCoverData(*config);
      Core::applyTitleFromFiles(*config, identified);
      Core::applyDestination(*config, Core::computeDestination(*config, config->m_destination, false, Core::DestinationEnv::defaults()));

      if (!saveProjectSafely(*config, args[3]))
        return 1;
      std::printf("appended %d file(s)\n", static_cast<int>(identified.size()));
      return 0;
    }

    if (command == Q("movetracks")) {
      if (args.size() < 6) {
        std::fprintf(stderr, "error: movetracks needs an output file, a direction and at least one index\n");
        return 2;
      }

      if ((args[4] != Q("up")) && (args[4] != Q("down"))) {
        std::fprintf(stderr, "error: direction must be up or down, got %s\n", to_utf8(args[4]).c_str());
        return 2;
      }

      auto up = args[4] == Q("up");
      QList<Merge::Track *> toMove;

      for (auto idx = 5; idx < args.size(); ++idx) {
        auto track = resolveTrack(*config, args[idx]);

        if (!track) {
          std::fprintf(stderr, "error: cannot resolve track %s\n", to_utf8(args[idx]).c_str());
          return 1;
        }

        if (!toMove.contains(track))
          toMove << track;
      }

      Core::moveTracksUpOrDown(*config, toMove, up);
      if (!saveProjectSafely(*config, args[3]))
        return 1;

      std::printf("moved %d track(s) %s\n", static_cast<int>(toMove.size()), up ? "up" : "down");
      return 0;
    }

    if (command == Q("move")) {
      if (args.size() < 6) {
        std::fprintf(stderr, "error: move needs an output file, a direction and at least one index\n");
        return 2;
      }

      if ((args[4] != Q("up")) && (args[4] != Q("down"))) {
        std::fprintf(stderr, "error: direction must be up or down, got %s\n", to_utf8(args[4]).c_str());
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

        if (!toMove.contains(file))
          toMove << file;
      }

      Core::moveFilesUpOrDown(*config, toMove, up);
      if (!saveProjectSafely(*config, args[3]))
        return 1;

      std::printf("wrote %s\n", to_utf8(args[3]).c_str());
      return 0;
    }

    if (command == Q("roundtrip")) {
      if (args.size() < 5) {
        std::fprintf(stderr, "error: roundtrip needs an input file and two output paths\n");
        return 2;
      }

      if (!saveProjectSafely(*config, args[3]))
        return 1;
      auto reloaded = Merge::MuxConfig::loadSettings(args[3]);
      if (!saveProjectSafely(*reloaded, args[4]))
        return 1;
      std::printf("%s\n%s\n", to_utf8(args[3]).c_str(), to_utf8(args[4]).c_str());
      return 0;
    }

    if (command != Q("argv")) {
      std::fprintf(stderr, "error: unknown command: %s\n", to_utf8(command).c_str());
      return 2;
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
