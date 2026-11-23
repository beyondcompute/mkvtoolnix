#pragma once

#include <optional>
#include <QJsonArray>
#include <QJsonObject>
#include <QString>

namespace mtx::gui::Core {

class Session;

QJsonObject coverArtContext(Session const &session);

// Passing a preview back on Apply makes the names the user saw a precondition.
std::optional<QJsonObject> coverArtPlan(Session &session, QJsonArray const &choices,
                                       QJsonObject const *approved, QString &error);

}
