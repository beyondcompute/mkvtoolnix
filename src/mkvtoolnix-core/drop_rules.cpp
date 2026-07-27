#include "common/common_pch.h"

#include "common/qt.h"
#include "mkvtoolnix-core/drop_rules.h"

namespace mtx::gui::Core {

QString
DropVerdict::describe()
  const {
  switch (reason) {
    case Reason::Allowed:                    return Q("allowed");
    case Reason::NothingSelected:            return Q("nothing selected");
    case Reason::NonRegularSelected:         return Q("chapters, tags and attachments cannot be reordered");
    case Reason::MixedAppendedAndTopLevel:   return Q("appended and top-level tracks cannot be moved together");
    case Reason::AppendedToDifferentParents: return Q("appended tracks belong to different files");
    case Reason::AppendedOfDifferentTypes:   return Q("appended tracks are of different types");
    case Reason::TargetIsAppended:           return Q("cannot drop inside an appended track");
    case Reason::TypeMismatch:               return Q("appended tracks can only go onto a track of the same type");
    case Reason::AppendedNeedsATarget:       return Q("appended tracks need a track to attach to");
    case Reason::TopLevelNeedsTheRoot:       return Q("top-level tracks can only be moved to the top level");
  }

  return Q("unknown");
}

QString
DropVerdict::slug()
  const {
  switch (reason) {
    case Reason::Allowed:                    return Q("allowed");
    case Reason::NothingSelected:            return Q("nothing-selected");
    case Reason::NonRegularSelected:         return Q("non-regular-selected");
    case Reason::MixedAppendedAndTopLevel:   return Q("mixed-appended-and-top-level");
    case Reason::AppendedToDifferentParents: return Q("appended-to-different-parents");
    case Reason::AppendedOfDifferentTypes:   return Q("appended-of-different-types");
    case Reason::TargetIsAppended:           return Q("target-is-appended");
    case Reason::TypeMismatch:               return Q("type-mismatch");
    case Reason::AppendedNeedsATarget:       return Q("appended-needs-a-target");
    case Reason::TopLevelNeedsTheRoot:       return Q("top-level-needs-the-root");
  }

  return Q("unknown");
}

DropVerdict
canDropTracks(QList<Merge::Track *> const &selected,
              Merge::Track *target) {
  using Reason = DropVerdict::Reason;

  if (selected.isEmpty())
    return { Reason::NothingSelected };

  // Mirrors TrackModel::updateSelectionStatus().
  auto nonRegular = false, topLevel = false, appended = false;
  auto multiParents = false, multiTypes = false;

  Merge::Track *appendedParent{};
  std::optional<Merge::TrackType> appendedType;

  for (auto const &track : selected) {
    if (!track->isRegular()) {
      nonRegular = true;
      continue;
    }

    if (!track->isAppended()) {
      topLevel = true;
      continue;
    }

    if (appendedParent && (appendedParent != track->m_appendedTo))
      multiParents = true;

    if (appendedType && (*appendedType != track->m_type))
      multiTypes = true;

    appendedParent = track->m_appendedTo;
    appendedType   = track->m_type;
    appended       = true;
  }

  if (nonRegular)             return { Reason::NonRegularSelected };
  if (topLevel && appended)   return { Reason::MixedAppendedAndTopLevel };
  if (multiParents)           return { Reason::AppendedToDifferentParents };
  if (multiTypes)             return { Reason::AppendedOfDifferentTypes };

  // The GUI expresses this as "the target's parent index is valid".
  if (target && target->m_appendedTo)
    return { Reason::TargetIsAppended };

  if (appended && target && appendedType && (*appendedType != target->m_type))
    return { Reason::TypeMismatch };

  if (appended && !target)
    return { Reason::AppendedNeedsATarget };

  if (topLevel && target)
    return { Reason::TopLevelNeedsTheRoot };

  return { Reason::Allowed };
}

}
