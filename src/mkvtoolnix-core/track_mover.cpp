#include "common/common_pch.h"

#include <QHash>

#include "mkvtoolnix-core/track_mover.h"

namespace mtx::gui::Core {

namespace {

// Where a track sits: its index among its siblings, and its parent's index for
// an appended one. The model reads this off the tree; here it comes from the
// two lists that are the tree.
int
rowOf(Merge::MuxConfig const &config,
      Merge::Track *track) {
  return track->m_appendedTo ? track->m_appendedTo->m_appendedTracks.indexOf(track)
                             : config.m_tracks.indexOf(track);
}

// Mirrors TrackModel::sortTracks(): top-level tracks before appended ones, then
// by position, with appended tracks grouped under their parent's position.
//
// The order matters. Moving several tracks one step is a sequence of single
// moves, and doing them in the wrong order makes them collide -- moving down
// has to start from the bottom, or the first move puts a track where the second
// one was about to come from.
void
sortTracks(Merge::MuxConfig const &config,
           QList<Merge::Track *> &tracks,
           bool reverse) {
  QHash<Merge::Track *, int> rows;

  for (auto track : tracks) {
    rows[track] = rowOf(config, track);
    if (track->m_appendedTo)
      rows[track->m_appendedTo] = config.m_tracks.indexOf(track->m_appendedTo);
  }

  std::sort(tracks.begin(), tracks.end(), [&rows](Merge::Track *a, Merge::Track *b) {
    if (!a->m_appendedTo && !b->m_appendedTo)
      return rows[a] < rows[b];

    if (!a->m_appendedTo)
      return true;

    if (!b->m_appendedTo)
      return false;

    auto parentA = rows[a->m_appendedTo];
    auto parentB = rows[b->m_appendedTo];

    return (parentA < parentB) || ((parentA == parentB) && (rows[a] < rows[b]));
  });

  if (reverse) {
    std::reverse(tracks.begin(), tracks.end());
    // After reversing, top-level tracks must come first again: the reversal is
    // about position within each band, not about which band goes first.
    std::stable_partition(tracks.begin(), tracks.end(),
                          [](Merge::Track *track) { return track->isRegular() && !track->isAppended(); });
  }
}

} // anonymous namespace

void
moveTracksUpOrDown(Merge::MuxConfig &config,
                   QList<Merge::Track *> tracks,
                   bool up) {
  sortTracks(config, tracks, !up);

  QHash<Merge::Track *, bool> couldNotBeMoved, isSelected;
  auto const direction = up ? -1 : +1;

  for (auto track : tracks)
    isSelected[track] = true;

  for (auto track : tracks) {
    // Chapters, tags and attachments have no position in the track order.
    if (!track->isRegular())
      continue;

    // The parent carries its appended tracks; moving both would move it twice.
    if (track->isAppended() && isSelected[track->m_appendedTo])
      continue;

    if (!track->isAppended()) {
      auto index  = config.m_tracks.indexOf(track);
      auto target = index + direction;

      // A neighbour that could not move blocks this one too, otherwise the
      // selection would pass through itself.
      if ((target >= 0) && (target < config.m_tracks.size()) && couldNotBeMoved[config.m_tracks[target]]) {
        couldNotBeMoved[track] = true;
        continue;
      }

      if ((target < 0) || (target >= config.m_tracks.size())) {
        couldNotBeMoved[track] = true;
        continue;
      }

      config.m_tracks.move(index, target);
      continue;
    }

    auto parent = track->m_appendedTo;
    if (!parent) {
      couldNotBeMoved[track] = true;
      continue;
    }
    auto index  = parent->m_appendedTracks.indexOf(track);
    auto target = index + direction;

    if ((target >= 0) && (target < parent->m_appendedTracks.size()) && couldNotBeMoved[parent->m_appendedTracks[target]]) {
      couldNotBeMoved[track] = true;
      continue;
    }

    if ((target >= 0) && (target < parent->m_appendedTracks.size())) {
      parent->m_appendedTracks.move(index, target);
      continue;
    }

    // Off the end of this parent's list: migrate to the next parent in that
    // direction that can hold it. Only a track of the same type can, which is
    // why this searches rather than taking the immediate neighbour.
    auto parentIndex = config.m_tracks.indexOf(parent);
    auto migrated    = false;

    for (auto row = parentIndex + direction; (row >= 0) && (row < config.m_tracks.size()); row += direction) {
      auto otherParent = config.m_tracks[row];

      if (otherParent->m_type != track->m_type)
        continue;

      parent->m_appendedTracks.removeAt(index);
      // Moving up, it joins the end of the parent above; moving down, the start
      // of the one below. Either way it lands adjacent to where it came from.
      otherParent->m_appendedTracks.insert(up ? otherParent->m_appendedTracks.size() : 0, track);
      track->m_appendedTo = otherParent;
      track->m_muxThis    = otherParent->m_muxThis;
      migrated            = true;
      break;
    }

    if (!migrated)
      couldNotBeMoved[track] = true;
  }
}

}
