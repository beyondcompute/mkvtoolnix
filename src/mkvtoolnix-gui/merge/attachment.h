#pragma once

#include "common/common_pch.h"

#include "common/qt.h"
#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/util/command_line_options.h"

#include <QtContainerFwd>
#include <QString>
#include <QUuid>

namespace mtx::gui {

namespace Util {
class ConfigFile;
}

namespace Merge {

class Attachment;
using AttachmentPtr = std::shared_ptr<Attachment>;

class Attachment {
public:
  enum Style {
    ToAllFiles = 1,
    ToFirstFile,
    StyleMax = ToFirstFile,
    StyleMin = ToAllFiles
  };

  QString m_fileName, m_name, m_description, m_MIMEType;
  QString m_outputName, m_smallCoverData;
  QUuid m_sessionId{QUuid::createUuid()};
  bool m_copy{true};
  Style m_style;

public:
  explicit Attachment(QString const &fileName = QString{""});
  virtual ~Attachment();

  virtual void saveSettings(Util::ConfigFile &settings) const;
  virtual void loadSettings(MuxConfig::Loader &l);
  virtual void guessMIMEType();

  void buildMkvmergeOptions(Util::CommandLineOptions &options) const;
  QString outputName() const { return m_outputName.isEmpty() ? m_name : m_outputName; }
  static void buildSmallCoverOptions(Util::CommandLineOptions &options, QString const &name,
                                    QString const &mime, QString const &data, bool once = false);
};

}}
