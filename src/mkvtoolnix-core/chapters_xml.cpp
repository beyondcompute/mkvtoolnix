#include "common/common_pch.h"

#include <unordered_map>
#include <unordered_set>

#include <QFile>
#include <QFileInfo>

#include <matroska/KaxChapters.h>
#include <matroska/KaxSemantic.h>

#include "common/chapters/chapters.h"
#include "common/ebml.h"
#include "common/kax_analyzer.h"
#include "common/list_utils.h"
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

// Match remove_elements_unsupported_by_webm, but inspect the authored XML.
// EBML conversion synthesizes EditionUID and language tags even for a simple
// chapter. Fields can be written as either elements or XML attributes.
bool
lostInWebm(std::string_view name,
           auto const &value) {
  if (name == "ChapterFlagEnabled")
    return value.as_uint() != 1;
  if (mtx::included_in(name, "EditionFlagDefault", "EditionFlagHidden", "EditionFlagOrdered", "ChapterFlagHidden"))
    return value.as_uint() != 0;

  return !mtx::included_in(name, "EditionEntry", "ChapterAtom", "ChapterUID", "ChapterStringUID", "ChapterTimeStart",
                           "ChapterTimeEnd", "ChapterDisplay", "ChapterString", "ChapterLanguage", "ChapterCountry", "EBMLVoid");
}

char const *
firstLostField(pugi::xml_node const &node) {
  for (auto attr : node.attributes())
    if (lostInWebm(attr.name(), attr))
      return attr.name();

  for (auto child : node.children()) {
    if (child.type() != pugi::node_element)
      continue;
    if (lostInWebm(child.name(), child.text()))
      return child.name();
    if (auto field = firstLostField(child))
      return field;
  }

  return nullptr;
}

QString
webmChapterWarning(pugi::xml_node const &root) {
  if (auto field = firstLostField(root))
    return Q("WebM drops chapter attributes including %1").arg(QString::fromUtf8(field));

  return {};
}

ChaptersValidation
validateChaptersXml(QString const &path,
                    pugi::xml_node const &root) {
  if (!mtx::xml::ebml_chapters_converter_c::probe_file(to_utf8(path)))
    return {false, 0, {}, fileDiagnostic(path, Q("Missing <?xml ...?> declaration"))};

  // The generic parser wraps conversion errors in a sentence starting with the path.
  ScopedChapterUidReset uidReset;
  auto parsed = mtx::xml::ebml_chapters_converter_c::parse_file(to_utf8(path), true);
  auto count = parsed ? mtx::chapters::count_atoms(*parsed) : 0;
  if (count <= 0)
    return {false, 0, {}, fileDiagnostic(path, Q("No chapters found"))};

  return {true, count, webmChapterWarning(root), {}};
}

uint64_t
xmlUid(pugi::xml_node const &node,
       char const *name) {
  if (auto child = node.child(name))
    return child.text().as_ullong(0);
  if (auto attr = node.attribute(name))
    return attr.as_ullong(0);
  return 0;
}

void
collectXmlChapterUids(pugi::xml_node const &node,
                      std::unordered_set<uint64_t> &chapterUids) {
  for (auto atom : node.children("ChapterAtom")) {
    if (auto uid = xmlUid(atom, "ChapterUID"); uid != 0)
      chapterUids.insert(uid);
    collectXmlChapterUids(atom, chapterUids);
  }
}

bool
hasMatchingChapterUid(libebml::EbmlMaster const &master,
                      std::unordered_set<uint64_t> const &chapterUids) {
  for (auto const *child : master) {
    auto atom = dynamic_cast<libmatroska::KaxChapterAtom const *>(child);
    if (!atom)
      continue;
    if (auto uid = find_child<libmatroska::KaxChapterUID>(*atom); uid && (uid->GetValue() != 0) && chapterUids.contains(uid->GetValue()))
      return true;
    if (hasMatchingChapterUid(*atom, chapterUids))
      return true;
  }
  return false;
}

} // namespace

bool
hasXmlExtension(QString const &path) {
  return QFileInfo{path}.suffix().compare(Q("xml"), Qt::CaseInsensitive) == 0;
}

// Queued and command-line muxes also need the warning. Only read the XML
// here, keeping the converter's UID allocation off the mux worker.
QString
webmChapterWarning(QString const &path) {
  if (!hasXmlExtension(path))
    return {};

  try {
    auto doc = mtx::xml::load_file(to_utf8(path));
    return webmChapterWarning(doc->child("Chapters"));
  } catch (std::exception const &) {
    // mkvmerge reports unreadable or malformed inputs.
    return {};
  }
}

QString
chaptersUidCollisionWarning(QString const &standalonePath,
                            QStringList const &embeddedMatroskaPaths) {
  if (standalonePath.isEmpty() || embeddedMatroskaPaths.isEmpty() || !hasXmlExtension(standalonePath))
    return {};

  std::unordered_map<uint64_t, std::unordered_set<uint64_t>> xmlEditions;
  try {
    auto doc  = mtx::xml::load_file(to_utf8(standalonePath));
    auto root = doc->child("Chapters");
    for (auto edition : root.children("EditionEntry")) {
      auto euid = xmlUid(edition, "EditionUID");
      if (!euid)
        continue;
      auto &cuids = xmlEditions[euid];
      collectXmlChapterUids(edition, cuids);
    }
  } catch (std::exception const &) {
    return {};
  }

  if (xmlEditions.empty())
    return {};

  QString editionOnlyFile;
  for (auto const &embeddedPath : embeddedMatroskaPaths) {
    try {
      auto analyzer = std::make_shared<kax_analyzer_c>(to_utf8(embeddedPath));
      if (!analyzer->set_parse_mode(kax_analyzer_c::parse_mode_fast)
             .set_open_mode(libebml::MODE_READ)
             .set_throw_on_error(false)
             .process())
        continue;

      auto element  = analyzer->read_all(EBML_INFO(libmatroska::KaxChapters));
      auto chapters = dynamic_cast<libmatroska::KaxChapters *>(element.get());
      if (!chapters)
        continue;

      for (auto const *child : *chapters) {
        auto edition = dynamic_cast<libmatroska::KaxEditionEntry const *>(child);
        if (!edition)
          continue;

        auto euid = find_child<libmatroska::KaxEditionUID>(*edition);
        if (!euid || !euid->GetValue())
          continue;

        auto it = xmlEditions.find(euid->GetValue());
        if (it == xmlEditions.end())
          continue;

        auto const fileName = QFileInfo{embeddedPath}.fileName();
        if (!it->second.empty() && hasMatchingChapterUid(*edition, it->second))
          return Q("Imported chapters share an EditionUID and ChapterUID with embedded chapters in %1 — mkvmerge will merge matching chapters and keep the earlier start time instead of keeping both.").arg(fileName);

        if (editionOnlyFile.isEmpty())
          editionOnlyFile = fileName;
      }
    } catch (std::exception const &) {
      continue;
    }
  }

  if (!editionOnlyFile.isEmpty())
    return Q("Imported chapters share an EditionUID with embedded chapters in %1 — mkvmerge will combine both into one edition.").arg(editionOnlyFile);

  return {};
}

ChaptersValidation
validateChaptersFile(QString const &path) {
  QFileInfo info{path};
  if (path.trimmed().isEmpty() || !info.exists() || !info.isFile())
    return {false, 0, {}, fileDiagnostic(path, Q("Chapter file missing"))};

  QFile readable{path};
  if (!readable.open(QIODevice::ReadOnly))
    return {false, 0, {}, fileDiagnostic(path, Q("Cannot read chapter file"))};
  readable.close();

  try {
    if (hasXmlExtension(path)) {
      auto doc = mtx::xml::load_file(to_utf8(path));
      auto root = doc->document_element();
      if (std::string_view{root.name()} != "Chapters")
        return {false, 0, {}, fileDiagnostic(path, Q("Expected <Chapters> XML root element"))};

      return validateChaptersXml(path, root);
    }

    ScopedChapterUidReset uidReset;
    auto parsed = mtx::chapters::parse(to_utf8(path), 0, -1, 0, {}, "", true);
    auto count = parsed ? mtx::chapters::count_atoms(*parsed) : 0;
    if (count <= 0)
      return {false, 0, {}, fileDiagnostic(path, Q("No chapters found"))};

    return {true, count, {}, {}};

  } catch (mtx::xml::xml_parser_x &ex) {
    return {false, 0, {}, xmlDiagnostic(path, ex)};
  } catch (std::exception const &ex) {
    return {false, 0, {}, fileDiagnostic(path, QString::fromUtf8(ex.what()))};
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
      auto checked = validateChaptersXml(path, doc->document_element());
      if (!checked.ok)
        return {XmlRole::Invalid, checked.error};
      return {XmlRole::Chapters, {}};
    }

    if (root == Q("Tags"))
      return {XmlRole::Unsupported,
              fileDiagnostic(path, Q("Open does not support Matroska tags XML"))};

    if (root == Q("Info"))
      return {XmlRole::Unsupported,
              fileDiagnostic(path, Q("Open does not support Matroska segment-info XML"))};

    return {};

  } catch (mtx::xml::xml_parser_x &ex) {
    return {XmlRole::Invalid, xmlDiagnostic(path, ex)};
  } catch (std::exception const &ex) {
    return {XmlRole::Invalid, fileDiagnostic(path, QString::fromUtf8(ex.what()))};
  }
}

} // namespace mtx::gui::Core
