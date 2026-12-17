/*
   mkvtoolnix-core — headless front-end support

   Rules that live inside Merge::Tab rather than in the item models.

   These are the ~800 lines the GUI keeps in a QWidget: not layout or wiring,
   but decisions about what a configuration should contain. A front-end that
   skips them produces a configuration the GUI would not, which is how
   firstInputFileName came to be missing (see README finding 16).

   As with destination.h, each of these returns or applies a decision without
   touching a widget, and takes its inputs explicitly rather than reaching for
   MainWindow.

   Caveat on verification: the differential harness drives the item models, and
   these rules are above the models, so nothing checks them against the running
   GUI automatically. They rest on the manual comparison in finding 16 and on
   the corpus. See testing.md §8.
*/

#pragma once

#include "common/common_pch.h"

#include "mkvtoolnix-gui/merge/mux_config.h"
#include "mkvtoolnix-gui/merge/source_file.h"

namespace mtx::gui::Core {

// Mirrors Tab::setTitleMaybe(). Takes the segment title from the first
// identified file that offers one, and never overwrites a title already set.
// OGM files additionally offer the name of their first video track.
void applyTitleFromFiles(Merge::MuxConfig &config, QVector<Merge::SourceFilePtr> const &files);

// Sets a track's "copy this track" flag and repairs the invariant that the GUI
// maintains in three separate places (Tab::onTrackItemChanged,
// onMuxThisChanged, toggleMuxThisForSelectedTracks): an appended track cannot
// be muxed unless its parent is, and everything appended to a track follows
// that track.
//
// Returns the flag actually applied, which is not necessarily the one asked
// for -- requesting true on a track whose parent is excluded yields false.
bool setMuxThis(Merge::Track &track, bool muxThis);

// Shared copy validation and replacement-aware selection rules across RPC and CLI.
std::optional<QString> validateTrackCopy(Merge::MuxConfig const &config, Merge::Track const &track, bool copy);
void applyTrackCopy(Merge::MuxConfig &config, Merge::Track &track, bool copy);
bool effectiveTrackCopy(Merge::MuxConfig const &config, Merge::Track const &track);

// Mirrors Tab::ensureAtLeastOneTrackEnabledMaybe(). For each of video, audio
// and subtitles, if no track of that type has its "track enabled" flag set, set
// it on the first one. Appended files are skipped. Returns true if anything
// changed.
bool ensureAtLeastOneTrackEnabled(Merge::MuxConfig &config);

// Mirrors Tab::checkIfMissingAudioTrackIsOK(). Returns the question the GUI
// would ask, or nothing if the mux may proceed unchallenged. Returning the
// text rather than a bool keeps the decision with the front-end: the GUI shows
// a modal, a TUI might prompt inline, a batch runner might refuse outright.
std::optional<QString> checkMissingAudioTrack(Merge::MuxConfig const &config);

// Mirrors Tab::isReadyForMerging(). Returns why a mux cannot start, or nothing
// when it can. Separate from MuxConfig::findErrorInStructure(), which only
// checks that the object graph is internally consistent -- an empty
// configuration is structurally perfect and still cannot be muxed.
std::optional<QString> checkReadyToMux(Merge::MuxConfig const &config);

// True when global or per-track settings can discard part of the selected
// inputs (range cuts via parts/parts-frames, stop-after-video-ends, or raw
// --split / --stop-after-video-ends options), making whole-input size sums
// invalid as output estimates.
bool discardsFootage(Merge::MuxConfig const &config);

// Mirrors Tab::findExistingDestination(). Returns a file the mux would
// overwrite, or nothing.
//
// The subtlety is splitting: mkvmerge does not write the configured
// destination at all in that case, it writes <base>-001.<suffix> and so on, so
// checking the destination alone would miss every file actually at risk. The
// directory is scanned for names matching that shape instead.
std::optional<QString> findExistingDestination(Merge::MuxConfig const &config);

struct AttachmentAdmission {
  enum class Outcome {
    Ok,
    TooLarge,        // mkvmerge cannot carry an attachment of 2 GiB or more
    DuplicateName,   // something with the same file name is already attached
  };

  Outcome                 outcome{Outcome::Ok};
  Merge::AttachmentPtr    attachment;   // only set when Ok
  QString                 detail;       // the offending size, or the clashing name

  bool ok() const { return Outcome::Ok == outcome; }
};

// Mirrors Tab::prepareFileForAttaching(). Decides whether a file may be
// attached and, if so, builds the attachment with its MIME type guessed.
//
// DuplicateName is a question in the GUI, not a refusal — the user may add it
// anyway, or elect to skip such files from then on. That choice, and the
// preference write that follows it, belong to the front-end; pass
// alwaysAdd = true to represent "the user said yes".
AttachmentAdmission prepareAttachment(Merge::MuxConfig const &config, QString const &fileName, bool alwaysAdd);

}
