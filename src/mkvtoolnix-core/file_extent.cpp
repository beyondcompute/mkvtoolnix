#include "common/common_pch.h"

#if defined(SYS_WINDOWS)
# include <windows.h>
#else
# include <fcntl.h>
# include <sys/stat.h>
# include <unistd.h>
#endif

#include <QDateTime>
#include <QFileInfo>

#include "common/mm_file_io.h"
#include "common/mm_io_x.h"
#include "common/qt.h"
#include "common/vint.h"
#include "mkvtoolnix-core/file_extent.h"

namespace mtx::gui::Core {

namespace {

// EBML ids, as they appear on disk. Spelled out rather than pulled from
// libmatroska's headers because this reads bytes rather than elements: the
// point is to look at the first few dozen of them and stop.
constexpr uint32_t s_ebmlHeadId = 0x1a45dfa3;
constexpr uint32_t s_voidId     = 0xec;
constexpr uint32_t s_segmentId  = 0x18538067;

// What counts as a hole rather than as filesystem bookkeeping.
//
// Proportional, because a fixed floor cannot serve both a 300 KB file and a
// gigabyte one: at one megabyte a 300 KB file with 4 KB behind it read as
// complete. Ninety per cent leaves room for metadata, tail packing and block
// rounding -- a finished file usually allocates slightly *more* than its length
// -- while a preallocated download sits far below.
//
// The absolute floor is there so that a small file cannot trip on rounding
// alone.
constexpr uint64_t s_holeFloor      = 64 * 1024;
constexpr uint64_t s_holeNumerator  = 9;
constexpr uint64_t s_holeDenominator = 10;

// Enough to walk past an EBML head and reach the Segment, and few enough that a
// file which is not Matroska at all costs nothing to reject.
constexpr int s_maxTopLevelElements = 8;

}

FileExtent::Completeness
FileExtent::completeness()
  const {
  if (!exists)
    return Completeness::Missing;

  // Shortness first: it is the certain one. The container states a length and
  // the file does not reach it, which no filesystem detail explains.
  if (declared && (*declared > onDisk))
    return Completeness::Short;

  // Then the hole. Only meaningful when something was allocated at all -- a
  // filesystem that reports nothing would otherwise make every file look
  // sparse.
  if (allocated
      && ((allocated * s_holeDenominator) < (onDisk * s_holeNumerator))
      && ((onDisk - allocated) >= s_holeFloor))
    return Completeness::Sparse;

  // Matroska that will not say. Live and streamed files declare an unknown
  // size legitimately, so this is a statement about what can be known rather
  // than a complaint about the file.
  if (matroska && !declared)
    return Completeness::Unknown;

  return Completeness::Complete;
}

bool
FileExtent::isIncomplete()
  const {
  auto state = completeness();
  return (state == Completeness::Short) || (state == Completeness::Sparse);
}

QString
FileExtent::completenessName()
  const {
  switch (completeness()) {
    case Completeness::Missing: return Q("missing");
    case Completeness::Short:   return Q("short");
    case Completeness::Sparse:  return Q("sparse");
    case Completeness::Unknown: return Q("unknown");
    default:                    return Q("complete");
  }
}

QString
describeIncompleteInput(QString const &path,
                        FileExtent const &extent) {
  return extent.completeness() == FileExtent::Completeness::Short
       ? QY("Input file '%1' is shorter than its Matroska header declares.").arg(path)
       : QY("Input file '%1' appears to have missing data.").arg(path);
}

FileExtent
measureExtent(QString const &fileName) {
  FileExtent extent;

  auto path = to_utf8(fileName);

#if defined(SYS_WINDOWS)
  // QFileInfo keeps the path as UTF-16 on Windows. The narrow `stat` interface
  // would both lose names outside the active code page and, with mingw-w64,
  // provide no st_blocks member at all.
  QFileInfo details{fileName};
  if (!details.exists() || !details.isFile())
    return extent;

  extent.exists   = true;
  extent.onDisk   = static_cast<uint64_t>(details.size());
  extent.modified = details.lastModified().toMSecsSinceEpoch();

  // The compressed size is the number of bytes allocated for ordinary,
  // compressed and sparse files alike. INVALID_FILE_SIZE can also be a valid
  // low word, so GetLastError is the discriminator documented for this API.
  DWORD high{};
  SetLastError(NO_ERROR);
  auto low = GetCompressedFileSizeW(reinterpret_cast<wchar_t const *>(fileName.utf16()), &high);
  if ((low != INVALID_FILE_SIZE) || (GetLastError() == NO_ERROR))
    extent.allocated = (static_cast<uint64_t>(high) << 32) | low;

#else
  // The filesystem's two numbers. st_blocks is in 512-byte units by
  // definition, whatever the filesystem's own block size is.
  struct stat details {};
  if ((::stat(path.c_str(), &details) != 0) || !S_ISREG(details.st_mode))
    return extent;

  extent.exists    = true;
  extent.onDisk    = static_cast<uint64_t>(details.st_size);
  extent.allocated = static_cast<uint64_t>(details.st_blocks) * 512;
# if defined(SEEK_HOLE) && defined(SEEK_DATA)
  if (extent.allocated
      && ((extent.allocated * s_holeDenominator) < (extent.onDisk * s_holeNumerator))
      && ((extent.onDisk - extent.allocated) >= s_holeFloor)) {
    auto fd = ::open(path.c_str(), O_RDONLY);
    if (fd >= 0) {
      auto holeOffset = ::lseek(fd, 0, SEEK_HOLE);
      ::close(fd);
      if (holeOffset == static_cast<off_t>(extent.onDisk))
        extent.allocated = extent.onDisk;
    }
  }
# endif
# if defined(SYS_APPLE)
  auto modified = details.st_mtimespec;
# else
  auto modified = details.st_mtim;
# endif
  extent.modified = static_cast<int64_t>(modified.tv_sec) * 1000 + modified.tv_nsec / 1000000;
#endif

  // And what the container claims. Anything unreadable, unrecognisable or
  // malformed simply leaves `declared` unset: this reports what is known, and
  // a file it cannot parse is one it knows nothing about rather than one to
  // complain over.
  try {
    mm_file_io_c in{path};
    auto fileSize = in.get_size();

    for (auto element = 0; element < s_maxTopLevelElements; ++element) {
      auto id = vint_c::read_ebml_id(in);
      if (!id.is_valid())
        break;

      auto size = vint_c::read(in);
      if (!size.is_valid())
        break;

      auto dataStart = in.getFilePointer();

      if (static_cast<uint32_t>(id.m_value) == s_segmentId) {
        extent.matroska = true;

        // An unknown size is a real answer -- live and streamed files give it --
        // and it is not the same answer as "ends here".
        if (!size.is_unknown()) {
          auto payloadSize = static_cast<uint64_t>(size.m_value);
          if (dataStart <= (std::numeric_limits<uint64_t>::max() - payloadSize))
            extent.declared = dataStart + payloadSize;
        }

        break;
      }

      // Anything else at the top level gets stepped over. In practice that is
      // the EBML head; in principle it is whatever a future file puts there.
      if (size.is_unknown())
        break;

      auto next = dataStart + static_cast<uint64_t>(size.m_value);
      if ((next <= dataStart) || (next >= static_cast<uint64_t>(fileSize)))
        break;

      in.setFilePointer(static_cast<int64_t>(next));

      // Not Matroska: only an EBML head or Void padding is worth walking past.
      auto rawId = static_cast<uint32_t>(id.m_value);
      if ((rawId != s_ebmlHeadId) && (rawId != s_voidId))
        break;
    }

  } catch (mtx::mm_io::exception const &) {
    // Unreadable, or shorter than its own header. Nothing is claimed.
  } catch (std::exception const &) {
  }

  return extent;
}

}
