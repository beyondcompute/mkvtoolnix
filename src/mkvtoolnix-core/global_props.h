/*
   mkvtoolnix-core — the configuration-wide settings, and their schema

   The same shape as track_props.h, for the same reason. merge.set began as a
   hand-written chain of five keys, which meant the set of things a front-end
   could change was decided by whoever last edited that chain, and adding a
   field meant editing two codebases in step.

   Here the fields are a table. merge.globalSchema publishes it, merge.set
   walks it, and a front-end renders its output pane from what it is told rather
   than from a list it maintains itself. Adding a field is one row.

   These correspond to the GUI's Output tab (merge/output.cpp), which is where
   the same values are edited by hand.
*/

#pragma once

#include "common/common_pch.h"

#include <QJsonObject>
#include <QString>

#include "mkvtoolnix-gui/merge/mux_config.h"

namespace mtx::gui::Core {

enum class GlobalKind {
  Bool,
  String,
  Language,
  Unsigned,
  Enum,
  /// A path to a file that must already exist. See `PropKind::Path`.
  Path,
};

struct GlobalProperty {
  // `hint` is last, and means what `TrackProperty::hint` means: what a valid value
  // looks like, where the kind cannot say.
  QString     key;
  QString     label;
  QString     group;        // the Output tab section this belongs to
  GlobalKind  kind;
  QStringList choices;      // Enum only, in value order
  QString     hint;
};

std::vector<GlobalProperty> const &globalProperties();

GlobalProperty const *findGlobalProperty(QString const &key);

// Reads the current value, so a front-end can render an editor without knowing
// which member backs which key.
QJsonValue globalValue(Merge::MuxConfig const &config, GlobalProperty const &property);

// Returns the value actually stored, or nothing with `error` set.
std::optional<QJsonValue> setGlobalProperty(Merge::MuxConfig &config, QString const &key,
                                            QJsonValue const &value, QString &error);

}
