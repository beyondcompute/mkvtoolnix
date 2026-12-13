/*
   mkvtoolnix-core — how much of a file is actually there

   A source file can be smaller than it claims, or claim the right size while
   most of it is a hole. Both happen for the same everyday reason: it is still
   downloading. mkvmerge can recover available media from either case. The
   core reports the extent when opening and checks it again before a mux.

   What it cannot see, stated so nobody trusts it further than it goes:

   * A download preallocated by writing real zeros rather than by leaving a
     hole. Full length, fully allocated, and identical to a finished file until
     something reads it -- at which point measuring is the detector.
   * A filesystem that compresses transparently (btrfs, zfs with compression)
     allocates less than a file's length for reasons that are not absence, and
     would be called sparse here. macOS's APFS and ext4 do not compress regular
     files, so this has not been observed; it is the known way to be wrong.
   * Anything about a container that declines to state its length. That is
     reported as such rather than guessed at.
*/

#pragma once

#include "common/common_pch.h"

#include <optional>

#include <QString>

namespace mtx::gui::Core {

struct FileExtent {
  /// True when the path currently names an existing regular file.
  bool exists{};

  /// What the filesystem says the file's length is.
  uint64_t onDisk{};

  /// When it last changed, in milliseconds since the epoch. Read here rather than
  /// separately because this already stats the file, and it is half of what
  /// tells a file that has been rewritten from the one we identified.
  ///
  /// Some filesystems have coarse timestamps, so the length goes
  /// in the comparison as well.
  int64_t modified{};

  /// How much of that length has blocks behind it. A preallocated download is
  /// full length with a hole in the middle, so this is the only thing that
  /// tells it from a finished file.
  uint64_t allocated{};

  /// Where the container says its data ends. Absent when the file is not one we
  /// can ask -- not Matroska -- or when it is Matroska whose Segment declares
  /// an unknown size, which live and streamed files legitimately do.
  std::optional<uint64_t> declared;

  /// Whether a Matroska Segment was found at all. Distinguishes "this container
  /// declines to say" from "this is not that kind of file".
  bool matroska{};

  enum class Completeness {
    /// Nothing suggests otherwise. Not a promise: a file preallocated by
    /// writing real zeros is indistinguishable from a finished one until
    /// something reads it.
    Complete,
    /// The path does not currently name an existing regular file.
    Missing,
    /// Shorter than the container says it is. Truncated, or still arriving.
    Short,
    /// The right length, but most of it has no blocks behind it. The shape a
    /// preallocated download has.
    Sparse,
    /// Matroska that declines to say how long it should be. Live and streamed
    /// files do this, and there is nothing to compare against.
    Unknown,
  };

  Completeness completeness() const;
  bool isIncomplete() const;

  /// The slug the protocol sends. A word rather than a number, so a front-end
  /// says what it means rather than remembering what 2 meant.
  QString completenessName() const;
};

/// Reads the header and asks the filesystem. Two syscalls and a few dozen
/// bytes: cheap enough to redo whenever the state is built, which is what makes
/// a download that finishes stop being reported as unfinished.
FileExtent measureExtent(QString const &fileName);

/// Shared user-facing explanation for a short or sparse source file.
QString describeIncompleteInput(QString const &path, FileExtent const &extent);

}
