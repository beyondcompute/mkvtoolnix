/*
   model-harness — differential test harness for the Qt item models

   A stand-in for mtx::gui::MainWindow.

   SourceFileModel and TrackModel reach into MainWindow for two things: the
   yes/no icons they display, and the preferencesChanged signal they subscribe
   to. Linking the real MainWindow would pull in essentially the whole GUI, so
   the harness supplies these symbols itself.

   The mangled names match because the namespace and class name match. get()
   returns a real instance -- returning nullptr is not enough, because the
   models dereference it for the palette when greying out disabled rows.
*/

#pragma once

#include "common/common_pch.h"

#include <QIcon>
#include <QMainWindow>

namespace mtx::gui {

// Must be widget-shaped, not merely QObject-shaped: the models reach
// MainWindow::get()->palette() through Util::setItemForegroundColorDisabled(),
// and the calling code was compiled against the real QMainWindow-derived
// declaration, so the QWidget subobject has to be where it expects.
class MainWindow: public QMainWindow {
  Q_OBJECT

public:
  static MainWindow *get();
  static QIcon yesIcon();
  static QIcon noIcon();

Q_SIGNALS:
  void preferencesChanged();
};

}
