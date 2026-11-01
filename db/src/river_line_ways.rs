/// Copies the bundled OSM ways into `river_line_ways` when it is empty.
/// Returns the imported row count, or `None` when nothing was imported.
pub async fn seed_from_file(
    pool: &sqlx::SqlitePool,
    seed_path: &std::path::Path,
) -> Result<Option<i64>, anyhow::Error> {
    use sqlx::Connection;

    let (existing,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM river_line_ways")
        .fetch_one(pool)
        .await?;
    if existing > 0 {
        return Ok(None);
    }
    if !seed_path.is_file() {
        // ATTACH would silently create an empty file here instead of failing.
        tracing::warn!(path = %seed_path.display(), "river line seed file not found");
        return Ok(None);
    }

    let mut conn = pool.acquire().await?;
    // ATTACH is per connection; don't return a connection with `seed` attached to the pool.
    conn.close_on_drop();
    sqlx::query("ATTACH DATABASE ?1 AS seed")
        .bind(seed_path.to_string_lossy())
        .execute(&mut *conn)
        .await?;
    let mut tx = conn.begin().await?;
    sqlx::query(
        "INSERT INTO river_line_ways (id, name, min_lon, min_lat, max_lon, max_lat, geom_lo, geom_hi)
        SELECT id, name, min_lon, min_lat, max_lon, max_lat, geom_lo, geom_hi FROM seed.ways",
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO river_line_ways_rtree (id, min_lon, max_lon, min_lat, max_lat)
        SELECT id, min_lon, max_lon, min_lat, max_lat FROM river_line_ways",
    )
    .execute(&mut *tx)
    .await?;
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM river_line_ways")
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(count))
}

/// `(name, LineString coordinates as JSON text)` for every way whose bbox meets the given one.
pub async fn list_in_bbox(
    pool: &sqlx::SqlitePool,
    west: f64,
    south: f64,
    east: f64,
    north: f64,
    detailed: bool,
) -> Result<Vec<(Option<String>, String)>, anyhow::Error> {
    let ways = sqlx::query_as(
        "SELECT w.name, CASE WHEN ?5 THEN w.geom_hi ELSE w.geom_lo END
        FROM river_line_ways_rtree r JOIN river_line_ways w ON w.id = r.id
        WHERE r.max_lon >= ?1 AND r.min_lat <= ?4 AND r.min_lon <= ?3 AND r.max_lat >= ?2",
    )
    .bind(west)
    .bind(south)
    .bind(east)
    .bind(north)
    .bind(detailed)
    .fetch_all(pool)
    .await?;
    Ok(ways)
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn seeds_once_and_queries_bbox() -> Result<(), anyhow::Error> {
        let dir = std::env::temp_dir().join(format!(
            "river-line-ways-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir)?;
        let seed_path = dir.join("seed.db");
        let seed = sqlx::SqlitePool::connect(&format!("sqlite://{}?mode=rwc", seed_path.display()))
            .await?;
        sqlx::query(
            "CREATE TABLE ways(id INTEGER PRIMARY KEY, name TEXT, min_lon REAL, min_lat REAL, max_lon REAL, max_lat REAL, geom_lo TEXT, geom_hi TEXT);
            INSERT INTO ways VALUES
                (1, '多摩川', 139.6, 35.6, 139.7, 35.7, '[[139.6,35.6],[139.7,35.7]]', '[[139.6,35.6],[139.65,35.66],[139.7,35.7]]'),
                (2, NULL, 135.0, 34.0, 135.1, 34.1, '[[135.0,34.0],[135.1,34.1]]', '[[135.0,34.0],[135.1,34.1]]');",
        )
        .execute(&seed)
        .await?;
        seed.close().await;

        let pool = crate::connect(&format!(
            "sqlite://{}?mode=rwc",
            dir.join("main.db").display()
        ))
        .await?;
        assert_eq!(
            super::seed_from_file(&pool, &dir.join("missing.db")).await?,
            None
        );
        assert!(!dir.join("missing.db").exists());
        assert_eq!(super::seed_from_file(&pool, &seed_path).await?, Some(2));
        assert_eq!(super::seed_from_file(&pool, &seed_path).await?, None);

        let lo = super::list_in_bbox(&pool, 139.55, 35.55, 139.95, 35.85, false).await?;
        assert_eq!(
            lo,
            vec![(
                Some("多摩川".to_string()),
                "[[139.6,35.6],[139.7,35.7]]".to_string()
            )]
        );
        let hi = super::list_in_bbox(&pool, 139.55, 35.55, 139.95, 35.85, true).await?;
        assert_eq!(hi[0].1, "[[139.6,35.6],[139.65,35.66],[139.7,35.7]]");
        assert!(
            super::list_in_bbox(&pool, 0.0, 0.0, 1.0, 1.0, true)
                .await?
                .is_empty()
        );

        pool.close().await;
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
