/*
   model-harness — differential test harness for the Qt item models

   Drives SourceFileModel and TrackModel directly and dumps the resulting
   MuxConfig, so that mkvtoolnix-core's headless reimplementation can be
   compared against the real thing.

   Why this exists: Core::addFilesAndTracks() and Core::removeFiles() are
   hand-written mirrors of operations that live inside the item models. Corpus
   seams A and B characterise behaviour that already existed, but seam C could
   not -- there was nothing headless to characterise, so its goldens record
   only what the mirror does. If the mirror misread the models, the corpus
   faithfully enshrines the misreading.

   This binary closes that gap by running the models themselves. It links the
   real merge/source_file_model.o and merge/track_model.o and supplies the
   handful of GUI symbols they reference (see main_window_stub.h and
   gui_link_stubs.cpp in mkvtoolnix-core), so it needs no changes to any file
   upstream owns -- which matters, because this fork's requirement is to keep
   receiving upstream's work cheaply.

   It also reaches operations the GUI's command line cannot: --multiplex covers
   adding files, but removal and reordering have no CLI surface at all.

   Usage:
     model-harness build  <out.mtxcfg> <input>...
     model-harness remove <in.mtxcfg> <out.mtxcfg> <index>...
     model-harness move   <in.mtxcfg> <out.mtxcfg> up|down <index>...
*/

#include "common/common_pch.h"

#include <QApplication>
#include <QCoreApplication>
#include <QStandardPaths>
#include <QItemSelectionModel>
#include <QJsonDocument>
#include <QMimeData>
#include <QVector>

#include <cstdio>
#include <iostream>
#include <memory>
#if !defined(SYS_WINDOWS)
# include <cerrno>
# include <unistd.h>
#endif

#include <QJsonArray>
#include <QJsonObject>
#include <QJsonParseError>

#include "common/list_utils.h"
#include "common/qt.h"
#include "mkvtoolnix-gui/merge/mux_output.h"
#include "mkvtoolnix-gui/merge/attached_file_model.h"
#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/source_file_model.h"
#include "mkvtoolnix-gui/merge/track.h"
#include "mkvtoolnix-gui/jobs/job.h"
#include "mkvtoolnix-gui/merge/track_model.h"
#include "mkvtoolnix-gui/util/file_identifier.h"
#include "mkvtoolnix-gui/mime_types.h"
#include "mkvtoolnix-gui/util/settings.h"
#include "mkvtoolnix-core/process_guard.h"
#include "model-harness/main_window_stub.h"

using namespace mtx::gui;

namespace mtx::gui {

namespace Jobs {
// The core writes only mux jobs; an info job is not ours to load. Declared and
// defined here so job.o links without dragging in InfoJob and the info tool.
class InfoJob {
public:
  static JobPtr loadInfoJob(Util::ConfigFile &settings);
};

JobPtr InfoJob::loadInfoJob(Util::ConfigFile &) { return {}; }
}

MainWindow *
MainWindow::get() {
  // Created on first use, after QApplication exists.
  static MainWindow *s_instance = new MainWindow{};
  return s_instance;
}

QIcon       MainWindow::yesIcon()  { return {}; }
QIcon       MainWindow::noIcon()   { return {}; }

}

namespace {

QString
identifySessionFiles(QStringList const &paths,
                     QVector<Merge::SourceFilePtr> &identified) {
  identified.clear();
  identified.reserve(paths.size());

  for (auto const &path : paths) {
    Util::FileIdentifier identifier{path};

    if (!identifier.identify())
      return QString{"could not identify %1: %2"}.arg(path, identifier.errorText());

    identified << identifier.file();
  }

  return {};
}

QStringList
jsonStringList(QJsonValue const &value) {
  QStringList out;
  auto arr = value.toArray();
  out.reserve(arr.size());
  for (auto const &item : arr)
    out << item.toString();
  return out;
}

void
writeSessionReply(QJsonObject const &obj) {
  auto bytes = QJsonDocument{obj}.toJson(QJsonDocument::Compact);
  std::fwrite(bytes.constData(), 1, static_cast<size_t>(bytes.size()), stdout);
  std::fputc('\n', stdout);
  std::fflush(stdout);
}

bool
readSessionLine(std::string &line) {
#if defined(SYS_WINDOWS)
  return static_cast<bool>(std::getline(std::cin, line));
#else
  line.clear();
  for (;;) {
    if (mtx::gui::Core::terminationRequested())
      return false;
    char ch = '\0';
    auto n = ::read(STDIN_FILENO, &ch, 1);
    if (n > 0) {
      if (ch == '\n')
        return true;
      line.push_back(ch);
      continue;
    }
    if ((n < 0) && (errno == EINTR)) {
      if (mtx::gui::Core::terminationRequested())
        return false;
      continue;
    }
    return (n == 0) && !line.empty();
  }
#endif
}

QJsonObject
sessionError(QString const &message) {
  return QJsonObject{
    { Q("ok"),    false   },
    { Q("error"), message },
  };
}

QJsonObject
sessionOk(QJsonObject extra = {}) {
  extra.insert(Q("ok"), true);
  return extra;
}

struct ModelSession {
  // Declared first so config outlives models pointing into m_files / m_tracks.
  std::shared_ptr<Merge::MuxConfig>         config;
  std::unique_ptr<Merge::AttachedFileModel> attachedFiles;
  std::unique_ptr<Merge::TrackModel>        tracks;
  std::unique_ptr<Merge::SourceFileModel>   files;

  QString reset(QStringList const &paths) {
    QVector<Merge::SourceFilePtr> identified;
    if (auto err = identifySessionFiles(paths, identified); !err.isEmpty())
      return err;

    files.reset();
    tracks.reset();
    attachedFiles.reset();

    config        = std::make_shared<Merge::MuxConfig>();
    attachedFiles = std::make_unique<Merge::AttachedFileModel>(nullptr);
    tracks        = std::make_unique<Merge::TrackModel>(nullptr);
    files         = std::make_unique<Merge::SourceFileModel>(nullptr);

    files->setOtherModels(tracks.get(), attachedFiles.get());

    QList<Merge::SourceFilePtr> noFiles;
    QList<Merge::Track *>       noTracks;

    files->setSourceFiles(noFiles);
    tracks->setTracks(noTracks);
    files->retranslateUi();
    tracks->retranslateUi();

    files->setSourceFiles(config->m_files);
    tracks->setTracks(config->m_tracks);

    if (!identified.isEmpty()) {
      files->addOrAppendFilesAndTracks(identified, QModelIndex{}, false);
      if (config->m_firstInputFileName.isEmpty())
        config->m_firstInputFileName = config->determineFirstInputFileName(identified);
    }

    return {};
  }

  ~ModelSession() {
    files.reset();
    tracks.reset();
    attachedFiles.reset();
  }
};

} // namespace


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
  mtx_common_init("model-harness", argv[0]);

  // The item models are GUI classes in the literal sense:
  // SourceFileModel::createSourceIndicatorIcon() builds a QPixmap through a
  // QPainter, which needs a platform integration. QCoreApplication is not
  // enough -- it segfaults. The offscreen platform gives one without a display.
  if (qgetenv("QT_QPA_PLATFORM").isEmpty())
    qputenv("QT_QPA_PLATFORM", "offscreen");

  QApplication app{argc, argv};

  if (!qgetenv("MTXCORE_TEST_MODE").isEmpty())
    QStandardPaths::setTestModeEnabled(true);

  QCoreApplication::setOrganizationName( Q("bunkus.org"));
  QCoreApplication::setOrganizationDomain(Q("bunkus.org"));
  QCoreApplication::setApplicationName(   Q("mkvtoolnix-gui"));

  auto args = QCoreApplication::arguments();

  if ((args.size() >= 3) && (args[1] == Q("approve-outputs"))) {
    auto approvals = QJsonDocument::fromVariant(Merge::identifyMuxOutputs(args.mid(2)));
    std::printf("%s\n", approvals.toJson(QJsonDocument::Compact).constData());
    return 0;
  }

  if ((args.size() >= 2) && (args[1] == Q("session"))) {
    Core::installTerminationSignalHandler();
    Util::Settings::s_headless = true;
    Util::Settings::get().load();

    ModelSession session;
    if (auto err = session.reset({}); !err.isEmpty()) {
      writeSessionReply(sessionError(err));
      return 1;
    }

    std::string line;
    while (!Core::terminationRequested() && readSessionLine(line)) {
      if (line.empty())
        continue;

      QJsonParseError parseErr;
      auto doc = QJsonDocument::fromJson(QByteArray::fromStdString(line), &parseErr);
      if (parseErr.error != QJsonParseError::NoError || !doc.isObject()) {
        writeSessionReply(sessionError(QString{"invalid json: %1"}.arg(parseErr.errorString())));
        continue;
      }

      auto req = doc.object();
      auto op  = req.value(Q("op")).toString();

      try {
        if (op == Q("quit")) {
          writeSessionReply(sessionOk());
          break;
        }

        if (op == Q("new")) {
          auto err = session.reset(jsonStringList(req.value(Q("paths"))));
          writeSessionReply(err.isEmpty() ? sessionOk() : sessionError(err));
          continue;
        }

        if (op == Q("add")) {
          QVector<Merge::SourceFilePtr> identified;
          if (auto err = identifySessionFiles(jsonStringList(req.value(Q("paths"))), identified); !err.isEmpty()) {
            writeSessionReply(sessionError(err));
            continue;
          }

          if (!identified.isEmpty()) {
            session.files->addOrAppendFilesAndTracks(identified, QModelIndex{}, false);
            if (session.config->m_firstInputFileName.isEmpty())
              session.config->m_firstInputFileName = session.config->determineFirstInputFileName(identified);
          }

          writeSessionReply(sessionOk());
          continue;
        }

        if (op == Q("append")) {
          auto targetSpec = req.value(Q("target")).toString();
          auto target     = resolveFile(*session.config, targetSpec);
          if (!target) {
            writeSessionReply(sessionError(QString{"cannot resolve file %1"}.arg(targetSpec)));
            continue;
          }

          QVector<Merge::SourceFilePtr> identified;
          if (auto err = identifySessionFiles(jsonStringList(req.value(Q("paths"))), identified); !err.isEmpty()) {
            writeSessionReply(sessionError(err));
            continue;
          }

          session.files->addOrAppendFilesAndTracks(identified, session.files->indexFromSourceFile(target), true);
          writeSessionReply(sessionOk());
          continue;
        }

        if (op == Q("remove")) {
          QList<Merge::SourceFile *> toRemove;
          QString badSpec;
          for (auto const &spec : jsonStringList(req.value(Q("files")))) {
            auto file = resolveFile(*session.config, spec);
            if (!file) {
              badSpec = spec;
              break;
            }
            toRemove << file;
          }
          if (!badSpec.isEmpty()) {
            writeSessionReply(sessionError(QString{"cannot resolve file %1"}.arg(badSpec)));
            continue;
          }

          session.files->removeFiles(toRemove);
          if (session.config->m_files.isEmpty())
            session.config->m_firstInputFileName.clear();

          writeSessionReply(sessionOk());
          continue;
        }

        if (op == Q("moveFiles")) {
          auto dir = req.value(Q("direction")).toString();
          if (dir != Q("up") && dir != Q("down")) {
            writeSessionReply(sessionError(QString{"invalid direction %1"}.arg(dir)));
            continue;
          }

          QList<Merge::SourceFile *> toMove;
          QString badSpec;
          for (auto const &spec : jsonStringList(req.value(Q("files")))) {
            auto file = resolveFile(*session.config, spec);
            if (!file) {
              badSpec = spec;
              break;
            }
            toMove << file;
          }
          if (!badSpec.isEmpty()) {
            writeSessionReply(sessionError(QString{"cannot resolve file %1"}.arg(badSpec)));
            continue;
          }

          session.files->moveSourceFilesUpOrDown(toMove, dir == Q("up"));
          writeSessionReply(sessionOk());
          continue;
        }

        if (op == Q("moveTracks")) {
          auto dir = req.value(Q("direction")).toString();
          if (dir != Q("up") && dir != Q("down")) {
            writeSessionReply(sessionError(QString{"invalid direction %1"}.arg(dir)));
            continue;
          }

          QList<Merge::Track *> toMove;
          QString badSpec;
          for (auto const &spec : jsonStringList(req.value(Q("tracks")))) {
            auto track = resolveTrack(*session.config, spec);
            if (!track) {
              badSpec = spec;
              break;
            }
            toMove << track;
          }
          if (!badSpec.isEmpty()) {
            writeSessionReply(sessionError(QString{"cannot resolve track %1"}.arg(badSpec)));
            continue;
          }

          session.tracks->moveTracksUpOrDown(toMove, dir == Q("up"));
          writeSessionReply(sessionOk());
          continue;
        }

        if (op == Q("candrop")) {
          QItemSelectionModel selection{session.tracks.get()};
          QObject::connect(&selection, &QItemSelectionModel::selectionChanged,
                           session.tracks.get(), &Merge::TrackModel::updateSelectionStatus);

          QString badSpec;
          for (auto const &spec : jsonStringList(req.value(Q("tracks")))) {
            auto track = resolveTrack(*session.config, spec);
            if (!track) {
              badSpec = spec;
              break;
            }
            auto index = session.tracks->indexFromTrack(track);
            if (index.isValid())
              selection.select(index, QItemSelectionModel::Select | QItemSelectionModel::Rows);
          }
          if (!badSpec.isEmpty()) {
            writeSessionReply(sessionError(QString{"cannot resolve track %1"}.arg(badSpec)));
            continue;
          }

          auto targetSpec = req.value(Q("target")).toString();
          Merge::Track *target = nullptr;
          if (targetSpec != Q("root")) {
            target = resolveTrack(*session.config, targetSpec);
            if (!target) {
              writeSessionReply(sessionError(QString{"cannot resolve target track %1"}.arg(targetSpec)));
              continue;
            }
          }
          auto targetIndex = target ? session.tracks->indexFromTrack(target) : QModelIndex{};

          QMimeData data;
          data.setData(MimeTypes::MergeSourceFileModelItem, QByteArray{"x"});

          auto allowed = session.tracks->canDropMimeData(&data, Qt::MoveAction, -1, -1, targetIndex);
          writeSessionReply(sessionOk(QJsonObject{{ Q("allowed"), allowed }}));
          continue;
        }

        if (op == Q("save")) {
          auto path = req.value(Q("path")).toString();
          if (path.isEmpty()) {
            writeSessionReply(sessionError(Q("missing path")));
            continue;
          }
          session.config->save(path);
          writeSessionReply(sessionOk());
          continue;
        }

        writeSessionReply(sessionError(QString{"unknown op: %1"}.arg(op)));
      } catch (std::exception const &ex) {
        writeSessionReply(sessionError(QString::fromUtf8(ex.what())));
      }
    }

    return 0;
  }

  if (((args.size() < 4) && (args[1] != Q("loadjob"))) || !mtx::included_in(args[1], Q("build"), Q("remove"), Q("move"), Q("movetracks"), Q("append"), Q("candrop"), Q("loadjob"))) {
    std::fprintf(stderr,
                 "usage: %s build  <out.mtxcfg> <input>...\n"
                 "       %s remove <in.mtxcfg> <out.mtxcfg> <index>...\n"
                 "       %s move   <in.mtxcfg> <out.mtxcfg> up|down <index>...\n"
                 "       %s movetracks <in.mtxcfg> <out.mtxcfg> up|down <index>...\n",
                 argv[0], argv[0], argv[0], argv[0]);
    return 2;
  }

  Util::Settings::s_headless = true;
  Util::Settings::get().load();

  try {
    // Diagnostic: run the GUI's own job loader over a file and report what it
    // does with it. Model::loadJobs() swallows InvalidSettingsX silently, which
    // is why a rejected job file is invisible from the outside.
    if (args[1] == Q("loadjob")) {
      try {
        auto job = Jobs::Job::loadJob(args[2]);

        if (!job)
          std::printf("rejected: loadJob returned null\n");
        else
          std::printf("loaded: uuid=%s status=%d description=%s\n",
                      to_utf8(job->uuid().toString()).c_str(),
                      static_cast<int>(job->status()),
                      to_utf8(job->description()).c_str());

      } catch (Merge::InvalidSettingsX &) {
        std::printf("rejected: InvalidSettingsX\n");
      } catch (std::exception &ex) {
        std::printf("rejected: %s\n", ex.what());
      }

      return 0;
    }

    auto command = args[1];


    auto config  = command == Q("build") ? std::make_shared<Merge::MuxConfig>()
                                         : Merge::MuxConfig::loadSettings(args[2]);

    if (!config) {
      std::fprintf(stderr, "error: could not load %s\n", to_utf8(args[2]).c_str());
      return 1;
    }

    // The models operate on the configuration's lists in place, exactly as
    // Tab::setControlValuesFromConfig() wires them up (merge/tab.cpp:376).
    Merge::SourceFileModel   filesModel{nullptr};
    Merge::TrackModel        tracksModel{nullptr};
    Merge::AttachedFileModel attachedFilesModel{nullptr};

    filesModel.setOtherModels(&tracksModel, &attachedFilesModel);

    // Ordering here is forced from both sides. retranslateUi() establishes the
    // columns, and createRow() sizes each row by columnCount(), so rows built
    // before it come out empty and dereference null. But
    // TrackModel::retranslateUi() walks *m_tracks without the null guard
    // SourceFileModel has, so a list must already be installed. Point both at
    // empty lists, translate, then install the real ones.
    QList<Merge::SourceFilePtr> noFiles;
    QList<Merge::Track *>       noTracks;

    filesModel.setSourceFiles(noFiles);
    tracksModel.setTracks(noTracks);
    filesModel.retranslateUi();
    tracksModel.retranslateUi();

    filesModel.setSourceFiles(config->m_files);
    tracksModel.setTracks(config->m_tracks);

    if (command == Q("candrop")) {
      // canDropMimeData() decides on state that updateSelectionStatus()
      // computes, and that slot insists on a QItemSelectionModel as its
      // sender -- so the selection has to be made through a real one rather
      // than passed in.
      QItemSelectionModel selection{&tracksModel};
      QObject::connect(&selection, &QItemSelectionModel::selectionChanged,
                       &tracksModel, &Merge::TrackModel::updateSelectionStatus);

      for (auto idx = 4; idx < args.size(); ++idx) {
        auto track = resolveTrack(*config, args[idx]);
        auto index = track ? tracksModel.indexFromTrack(track) : QModelIndex{};

        if (index.isValid())
          selection.select(index, QItemSelectionModel::Select | QItemSelectionModel::Rows);
      }

      auto target      = resolveTrack(*config, args[3]);
      auto targetIndex = target ? tracksModel.indexFromTrack(target) : QModelIndex{};

      QMimeData data;
      data.setData(MimeTypes::MergeSourceFileModelItem, QByteArray{"x"});

      auto allowed = tracksModel.canDropMimeData(&data, Qt::MoveAction, -1, -1, targetIndex);

      std::printf("%s\n", allowed ? "allowed" : "denied");
      return 0;
    }

    if (command == Q("move")) {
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

      filesModel.moveSourceFilesUpOrDown(toMove, up);
      config->save(args[3]);

      std::printf("wrote %s\n", to_utf8(args[3]).c_str());
      return 0;
    }

    if (command == Q("append")) {
      auto target = resolveFile(*config, args[4]);

      if (!target) {
        std::fprintf(stderr, "error: cannot resolve file %s\n", to_utf8(args[4]).c_str());
        return 1;
      }

      QVector<Merge::SourceFilePtr> identified;

      for (auto idx = 5; idx < args.size(); ++idx) {
        Util::FileIdentifier identifier{args[idx]};

        if (!identifier.identify()) {
          std::fprintf(stderr, "error: could not identify %s: %s\n",
                       to_utf8(args[idx]).c_str(), to_utf8(identifier.errorText()).c_str());
          return 1;
        }

        identified << identifier.file();
      }

      // The model takes the target as a QModelIndex, so ask it for the one
      // naming this file rather than constructing an index by position.
      filesModel.addOrAppendFilesAndTracks(identified, filesModel.indexFromSourceFile(target), true);
      config->save(args[3]);

      std::printf("appended %d file(s)\n", static_cast<int>(identified.size()));
      return 0;
    }

    if (command == Q("movetracks")) {
      auto up = args[4] == Q("up");
      QList<Merge::Track *> toMove;

      for (auto idx = 5; idx < args.size(); ++idx) {
        auto track = resolveTrack(*config, args[idx]);

        if (!track) {
          std::fprintf(stderr, "error: cannot resolve track %s\n", to_utf8(args[idx]).c_str());
          return 1;
        }

        toMove << track;
      }

      tracksModel.moveTracksUpOrDown(toMove, up);
      config->save(args[3]);

      std::printf("wrote %s\n", to_utf8(args[3]).c_str());
      return 0;
    }

    if (command == Q("remove")) {
      QList<Merge::SourceFile *> toRemove;

      for (auto idx = 4; idx < args.size(); ++idx) {
        auto file = resolveFile(*config, args[idx]);

        if (!file) {
          std::fprintf(stderr, "error: cannot resolve file %s\n", to_utf8(args[idx]).c_str());
          return 1;
        }

        toRemove << file;
      }

      filesModel.removeFiles(toRemove);
      // Tab::onRemoveFiles() resets the naming source when the model is empty.
      if (config->m_files.isEmpty())
        config->m_firstInputFileName.clear();
      config->save(args[3]);

      std::printf("wrote %s (%d files, %d tracks)\n", to_utf8(args[3]).c_str(),
                  static_cast<int>(config->m_files.size()), static_cast<int>(config->m_tracks.size()));
      return 0;
    }

    QVector<Merge::SourceFilePtr> identified;

    for (auto idx = 3; idx < args.size(); ++idx) {
      Util::FileIdentifier identifier{args[idx]};

      if (!identifier.identify()) {
        std::fprintf(stderr, "error: could not identify %s: %s\n",
                     to_utf8(args[idx]).c_str(), to_utf8(identifier.errorText()).c_str());
        return 1;
      }

      identified << identifier.file();
    }

    // The public entry point Tab uses (merge/input.cpp:1590); an invalid index
    // and append=false mean "add as new top-level files".
    filesModel.addOrAppendFilesAndTracks(identified, QModelIndex{}, false);

    if (config->m_firstInputFileName.isEmpty())
      config->m_firstInputFileName = config->determineFirstInputFileName(identified);

    config->save(args[2]);

    std::printf("wrote %s (%d files, %d tracks)\n",
                to_utf8(args[2]).c_str(),
                static_cast<int>(config->m_files.size()),
                static_cast<int>(config->m_tracks.size()));

  } catch (std::exception const &ex) {
    std::fprintf(stderr, "error: %s\n", ex.what());
    return 1;
  }

  return 0;
}
