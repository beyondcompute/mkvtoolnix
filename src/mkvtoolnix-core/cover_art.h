#pragma once

#include <optional>
#include <QJsonArray>
#include <QJsonObject>
#include <QString>

namespace mtx::gui::Merge {
class MuxConfig;
}

namespace mtx::gui::Core {

class Session;

std::optional<size_t> coverSlot(QString const &name);

/// Clears generated `m_smallCoverData` on parent cover slots (`cover.*`, `cover_land.*`)
/// whenever an actively copied attachment already occupies the corresponding `small_*` slot.
void clearCollidingSmallCoverData(Merge::MuxConfig &config);

QJsonObject coverArtContext(Session const &session);

// Passing a preview back on Apply makes the names the user saw a precondition.
std::optional<QJsonObject> coverArtPlan(Session &session, QJsonArray const &choices,
                                       QJsonObject const *approved, QString &error);

}
