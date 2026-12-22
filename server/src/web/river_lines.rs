#[derive(serde::Deserialize)]
pub struct Bbox {
    west: f64,
    south: f64,
    east: f64,
    north: f64,
    zoom: f64,
}

/// GeoJSON of the OSM river ways in the bbox shown at `zoom`. Lookup failures answer an empty collection.
/// Login is required (H-1): the row cap in `list_in_bbox` bounds the response size, and this route stays behind auth like the rest of the app.
pub async fn bbox(
    auth_session: axum_login::AuthSession<crate::web::login::Backend>,
    axum::extract::State(st): axum::extract::State<crate::web::State>,
    axum::extract::Query(q): axum::extract::Query<Bbox>,
) -> Result<axum::Json<serde_json::Value>, (axum::http::StatusCode, &'static str)> {
    if auth_session.user.is_none() {
        return Err((axum::http::StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    if ![q.west, q.south, q.east, q.north, q.zoom]
        .iter()
        .all(|v| v.is_finite())
        || q.west > q.east
        || q.south > q.north
    {
        return Err((axum::http::StatusCode::BAD_REQUEST, "invalid bbox"));
    }
    let ways = db::river_line_ways::list_in_bbox(&st.db, q.west, q.south, q.east, q.north, q.zoom)
        .await
        .unwrap_or_else(|e| {
            tracing::error!(error = ?e, "river line bbox lookup failed");
            Vec::new()
        });
    let features: Vec<_> = ways
        .into_iter()
        .filter_map(|(name, coordinates)| {
            let coordinates: serde_json::Value = serde_json::from_str(&coordinates).ok()?;
            let properties = match name {
                Some(name) if !name.is_empty() => serde_json::json!({ "name": name }),
                _ => serde_json::json!({}),
            };
            Some(serde_json::json!({
                "type": "Feature",
                "geometry": { "type": "LineString", "coordinates": coordinates },
                "properties": properties,
            }))
        })
        .collect();
    Ok(axum::Json(
        serde_json::json!({ "type": "FeatureCollection", "features": features }),
    ))
}
