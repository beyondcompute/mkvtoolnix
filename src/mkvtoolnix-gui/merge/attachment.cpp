#include "common/common_pch.h"

#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/source_file.h"
#include "mkvtoolnix-gui/merge/attachment.h"
#include "mkvtoolnix-gui/util/command_line_options.h"
#include "mkvtoolnix-gui/util/config_file.h"
#include "mkvtoolnix-gui/util/file.h"
#include "mkvtoolnix-gui/util/settings.h"

#include <QFileInfo>

namespace mtx::gui::Merge {

Attachment::Attachment(QString const &fileName)
  : m_fileName(fileName)
  , m_name(QFileInfo{fileName}.fileName())
  , m_style(ToAllFiles)
{
}

Attachment::~Attachment() {
}

void
Attachment::saveSettings(Util::ConfigFile &settings)
  const {
  settings.setValue("fileName",    m_fileName);
  settings.setValue("name",        m_name);
  settings.setValue("description", m_description);
  settings.setValue("MIMEType",    m_MIMEType);
  settings.setValue("style",       static_cast<int>(m_style));
  // Keep the key used when cover art was the only way to set an output name.
  if (!m_outputName.isEmpty())     settings.setValue("coverName",     m_outputName);
  if (!m_smallCoverData.isEmpty()) settings.setValue("smallCover",     m_smallCoverData);
  if (!m_copy)                    settings.setValue("copy",          false);
}

void
Attachment::loadSettings(MuxConfig::Loader &l) {
  m_fileName    = l.settings.value("fileName").toString();
  m_name        = l.settings.value("name").toString();
  m_description = l.settings.value("description").toString();
  m_MIMEType    = l.settings.value("MIMEType").toString();
  m_style       = static_cast<Style>(l.settings.value("style").toInt());
  m_outputName  = l.settings.value("coverName").toString();
  m_smallCoverData = l.settings.value("smallCover").toString();
  m_copy        = l.settings.value("copy", true).toBool();

  if ((StyleMin > m_style) || (StyleMax < m_style))
    throw InvalidSettingsX{};
}

void
Attachment::guessMIMEType() {
  m_MIMEType = Util::detectMIMEType(m_fileName);
}

void
Attachment::buildMkvmergeOptions(Util::CommandLineOptions &opt)
  const {
  if (!m_copy)
    return;

  if (!m_description.isEmpty()) opt << u"--attachment-description"_s << m_description;
  if (!outputName().isEmpty())  opt << u"--attachment-name"_s        << outputName();
  if (!m_MIMEType.isEmpty())    opt << u"--attachment-mime-type"_s   << m_MIMEType;

  opt << (ToAllFiles == m_style ? u"--attach-file"_s : u"--attach-file-once"_s) << Util::CommandLineOption::fileName(m_fileName);
  buildSmallCoverOptions(opt, outputName(), m_MIMEType, m_smallCoverData, m_style == ToFirstFile);
}

void
Attachment::buildSmallCoverOptions(Util::CommandLineOptions &opt,
                                   QString const &name,
                                   QString const &mime,
                                   QString const &data,
                                   bool once) {
  if (!data.isEmpty())
    opt << u"--attachment-name"_s << (u"small_"_s + name)
        << u"--attachment-mime-type"_s << mime
        << (once ? u"--attach-file-base64-once"_s : u"--attach-file-base64"_s) << data;
}

}
