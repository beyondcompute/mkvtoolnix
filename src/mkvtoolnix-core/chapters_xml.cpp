#include "common/common_pch.h"

#include <QFile>
#include <QFileInfo>

#include "common/chapters/chapters.h"
#include "common/ebml.h"
#include "common/mm_io_x.h"
#include "common/qt.h"
#include "common/xml/ebml_chapters_converter.h"
#include "common/xml/xml.h"
#include "mkvtoolnix-core/chapters_xml.h"

namespace mtx::gui::Core {

namespace {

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
    return {false, 0, false, Q("%1 is not a file").arg(path)};

  QFile readable{path};
  if (!readable.open(QIODevice::ReadOnly))
    return {false, 0, false, Q("%1 cannot be read").arg(path)};
  readable.close();

  try {
    if (hasXmlExtension(path)) {
      auto doc = mtx::xml::load_file(to_utf8(path));
      auto root = doc->document_element().name();
      if (std::string_view{root} != "Chapters")
        return {false, 0, false, Q("%1: expected <Chapters> XML root element").arg(path)};

      if (!mtx::xml::ebml_chapters_converter_c::probe_file(to_utf8(path)))
        return {false, 0, false,
                Q("%1: XML chapters file is missing an <?xml ...?> declaration").arg(path)};
    }

    auto parsed = mtx::chapters::parse(to_utf8(path), 0, -1, 0, {}, "", true);
    if (!parsed)
      return {false, 0, false, Q("%1 contains no chapters").arg(path)};

    auto count = mtx::chapters::count_atoms(*parsed);
    if (count <= 0)
      return {false, 0, false, Q("%1 contains no chapters").arg(path)};

    return {true, count, chaptersLoseAttributesInWebm(*parsed), {}};

  } catch (mtx::xml::xml_parser_x &ex) {
    return {false, 0, false,
            Q("%1: invalid XML at position %2: %3")
              .arg(path)
              .arg(ex.result().offset)
              .arg(QString::fromUtf8(ex.result().description()))};
  } catch (mtx::chapters::parser_x const &ex) {
    return {false, 0, false, Q("%1: %2").arg(path, QString::fromUtf8(ex.what()))};
  } catch (mtx::xml::exception const &ex) {
    return {false, 0, false, Q("%1: %2").arg(path, QString::fromUtf8(ex.what()))};
  } catch (mtx::mm_io::exception const &ex) {
    return {false, 0, false, Q("%1: %2").arg(path, QString::fromUtf8(ex.what()))};
  } catch (std::exception const &ex) {
    return {false, 0, false, Q("%1: %2").arg(path, QString::fromUtf8(ex.what()))};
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
              Q("%1: Matroska tags XML is not supported in Open yet").arg(path), 0, false};

    if (root == Q("Info"))
      return {XmlRole::Unsupported,
              Q("%1: Matroska segment-info XML is not supported in Open yet").arg(path), 0, false};

    return {};

  } catch (mtx::xml::xml_parser_x &ex) {
    return {XmlRole::Invalid,
            Q("%1: invalid XML at position %2: %3")
              .arg(path)
              .arg(ex.result().offset)
              .arg(QString::fromUtf8(ex.result().description())),
            0, false};
  } catch (mtx::mm_io::exception const &ex) {
    return {XmlRole::Invalid, Q("%1: %2").arg(path, QString::fromUtf8(ex.what())), 0, false};
  } catch (std::exception const &ex) {
    return {XmlRole::Invalid, Q("%1: %2").arg(path, QString::fromUtf8(ex.what())), 0, false};
  }
}

} // namespace mtx::gui::Core
