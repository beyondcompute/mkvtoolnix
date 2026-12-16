#include "common/common_pch.h"

#include <QFile>
#include <QFileInfo>

#include "common/chapters/chapters.h"
#include "common/ebml.h"
#include "common/qt.h"
#include "common/xml/ebml_chapters_converter.h"
#include "common/xml/xml.h"
#include "mkvtoolnix-core/chapters_xml.h"

namespace mtx::gui::Core {

namespace {

// Keep the first line useful on its own. The full path remains available
// to the log and distinguishes files with the same basename.
QString
fileDiagnostic(QString const &path,
               QString const &reason) {
  auto name = QFileInfo{path}.fileName();
  auto message = Q("%1 — %2").arg(reason.trimmed(), name);
  return path == name ? message : message + Q("\n") + path;
}

QString
xmlDiagnostic(QString const &path,
              mtx::xml::xml_parser_x &ex) {
  return fileDiagnostic(path, Q("Invalid XML at position %1: %2")
                              .arg(ex.result().offset)
                              .arg(QString::fromUtf8(ex.result().description())));
}

bool
chaptersLoseAttributesInWebm(libebml::EbmlMaster const &master) {
  for (auto idx = 0u, count = static_cast<unsigned>(master.ListSize()); idx < count; ++idx) {
    auto const *elt = master[idx];
    if (!elt)
      continue;

    auto const id = get_ebml_id(*elt).GetValue();

    if ((id == EBML_ID(libmatroska::KaxChapters).GetValue())
        || (id == EBML_ID(libmatroska::KaxEditionEntry).GetValue())
        || (id == EBML_ID(libmatroska::KaxChapterAtom).GetValue())
        || (id == EBML_ID(libmatroska::KaxChapterDisplay).GetValue())) {
      if (auto const *sub = dynamic_cast<libebml::EbmlMaster const *>(elt))
        if (chaptersLoseAttributesInWebm(*sub))
          return true;
      continue;
    }

    if ((id == EBML_ID(libmatroska::KaxChapterUID).GetValue())
        || (id == EBML_ID(libmatroska::KaxChapterStringUID).GetValue())
        || (id == EBML_ID(libmatroska::KaxChapterTimeStart).GetValue())
        || (id == EBML_ID(libmatroska::KaxChapterTimeEnd).GetValue())
        || (id == EBML_ID(libmatroska::KaxChapterString).GetValue())
        || (id == EBML_ID(libmatroska::KaxChapterLanguage).GetValue())
        || (id == EBML_ID(libmatroska::KaxChapterCountry).GetValue()))
      continue;

    if (id == EBML_ID(libmatroska::KaxChapterFlagEnabled).GetValue()) {
      auto const *flag = dynamic_cast<libebml::EbmlUInteger const *>(elt);
      if (!flag || (flag->GetValue() != 1))
        return true;
      continue;
    }

    if ((id == EBML_ID(libmatroska::KaxEditionFlagDefault).GetValue())
        || (id == EBML_ID(libmatroska::KaxEditionFlagHidden).GetValue())
        || (id == EBML_ID(libmatroska::KaxChapterFlagHidden).GetValue())) {
      auto const *flag = dynamic_cast<libebml::EbmlUInteger const *>(elt);
      if (!flag || (flag->GetValue() != 0))
        return true;
      continue;
    }

    return true;
  }

  return false;
}

} // namespace

bool
hasXmlExtension(QString const &path) {
  return QFileInfo{path}.suffix().compare(Q("xml"), Qt::CaseInsensitive) == 0;
}

ChaptersValidation
validateChaptersFile(QString const &path) {
  QFileInfo info{path};
  if (path.trimmed().isEmpty() || !info.exists() || !info.isFile())
    return {false, 0, false, fileDiagnostic(path, Q("Chapter file missing"))};

  QFile readable{path};
  if (!readable.open(QIODevice::ReadOnly))
    return {false, 0, false, fileDiagnostic(path, Q("Cannot read chapter file"))};
  readable.close();

  try {
    mtx::chapters::kax_cptr parsed;
    if (hasXmlExtension(path)) {
      auto doc = mtx::xml::load_file(to_utf8(path));
      auto root = doc->document_element().name();
      if (std::string_view{root} != "Chapters")
        return {false, 0, false, fileDiagnostic(path, Q("Expected <Chapters> XML root element"))};

      if (!mtx::xml::ebml_chapters_converter_c::probe_file(to_utf8(path)))
        return {false, 0, false,
                fileDiagnostic(path, Q("Missing <?xml ...?> declaration"))};

      // Use the XML converter directly once the format is known. The generic
      // parser wraps conversion errors in a sentence starting with the path.
      parsed = mtx::xml::ebml_chapters_converter_c::parse_file(to_utf8(path), true);
    } else
      parsed = mtx::chapters::parse(to_utf8(path), 0, -1, 0, {}, "", true);

    auto count = parsed ? mtx::chapters::count_atoms(*parsed) : 0;
    if (count <= 0)
      return {false, 0, false, fileDiagnostic(path, Q("No chapters found"))};

    return {true, count, chaptersLoseAttributesInWebm(*parsed), {}};

  } catch (mtx::xml::xml_parser_x &ex) {
    return {false, 0, false, xmlDiagnostic(path, ex)};
  } catch (std::exception const &ex) {
    return {false, 0, false, fileDiagnostic(path, QString::fromUtf8(ex.what()))};
  }
}

XmlClassification
classifyOpenXml(QString const &path) {
  QFileInfo info{path};
  if (!hasXmlExtension(path) || !info.exists() || !info.isFile())
    return {};

  QFile readable{path};
  if (!readable.open(QIODevice::ReadOnly))
    return {};
  readable.close();

  try {
    auto doc = mtx::xml::load_file(to_utf8(path));
    auto root = QString::fromUtf8(doc->document_element().name());

    if (root == Q("USFSubtitles"))
      return {};

    if (root == Q("Chapters")) {
      auto checked = validateChaptersFile(path);
      if (!checked.ok)
        return {XmlRole::Invalid, checked.error, 0, false};
      return {XmlRole::Chapters, {}, checked.atomCount, checked.webmLosesAttributes};
    }

    if (root == Q("Tags"))
      return {XmlRole::Unsupported,
              fileDiagnostic(path, Q("Open does not support Matroska tags XML")), 0, false};

    if (root == Q("Info"))
      return {XmlRole::Unsupported,
              fileDiagnostic(path, Q("Open does not support Matroska segment-info XML")), 0, false};

    return {};

  } catch (mtx::xml::xml_parser_x &ex) {
    return {XmlRole::Invalid, xmlDiagnostic(path, ex), 0, false};
  } catch (std::exception const &ex) {
    return {XmlRole::Invalid, fileDiagnostic(path, QString::fromUtf8(ex.what())), 0, false};
  }
}

} // namespace mtx::gui::Core
