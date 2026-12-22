#[tracing::instrument(level = "trace", skip(pool))]
pub async fn list_river_lines_in_bbox(
    pool: &sqlx::sqlite::SqlitePool,
    _user: &model::user::User,
    model::api::list_river_lines_in_bbox::Request {
        west,
        south,
        east,
        north,
        zoom,
    }: model::api::list_river_lines_in_bbox::Request,
) -> Result<
    Result<model::api::list_river_lines_in_bbox::Response, model::api::ErrorKind>,
    anyhow::Error,
> {
    if ![west, south, east, north, zoom]
        .iter()
        .all(|v| v.is_finite())
        || west > east
        || south > north
    {
        return Ok(Err(model::api::ErrorKind::InvalidRequest));
    }
    // Lookup failures propagate as errors: answering an empty collection would
    // make the client erase the layer it is currently showing.
    let ways = db::river_line_ways::list_in_bbox(pool, west, south, east, north, zoom)
        .await
        .map_err(|e| {
            // Lookup details stay in the log; the client gets a generic message.
            tracing::error!(error = ?e, "river line bbox lookup failed");
            anyhow::anyhow!("river line lookup failed")
        })?;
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
    let collection = serde_json::json!({ "type": "FeatureCollection", "features": features });
    Ok(Ok(model::api::list_river_lines_in_bbox::Response {
        geo_json: collection.to_string(),
    }))
}
