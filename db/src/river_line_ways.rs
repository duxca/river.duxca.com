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
        "INSERT INTO river_line_ways (id, name, min_lon, min_lat, max_lon, max_lat, geom_lo, geom_hi, cls, sys_len)
        SELECT id, name, min_lon, min_lat, max_lon, max_lat, geom_lo, geom_hi, cls, sys_len FROM seed.ways",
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

/// `(name, LineString coordinates as JSON text)` for the ways shown at `zoom` whose bbox meets
/// the given one: none below z7, major class-1 rivers (system >= 30 km) below z9, class 1/2
/// below z11 (all simplified), then every way in full detail.
/// Capped at 5,000 ways, longest river systems first, so a huge bbox cannot produce an
/// unbounded response (H-1).
pub async fn list_in_bbox(
    pool: &sqlx::SqlitePool,
    west: f64,
    south: f64,
    east: f64,
    north: f64,
    zoom: f64,
) -> Result<Vec<(Option<String>, String)>, anyhow::Error> {
    if zoom < 7.0 {
        return Ok(Vec::new());
    }
    let ways = sqlx::query_as(
        "SELECT w.name, CASE WHEN ?5 >= 11 THEN w.geom_hi ELSE w.geom_lo END
        FROM river_line_ways_rtree r JOIN river_line_ways w ON w.id = r.id
        WHERE r.max_lon >= ?1 AND r.min_lat <= ?4 AND r.min_lon <= ?3 AND r.max_lat >= ?2
            AND (?5 >= 11 OR (?5 >= 9 AND w.cls IN (1, 2)) OR (w.cls = 1 AND w.sys_len >= 30))
        ORDER BY w.sys_len DESC LIMIT 5000",
    )
    .bind(west)
    .bind(south)
    .bind(east)
    .bind(north)
    .bind(zoom)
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
            "CREATE TABLE ways(id INTEGER PRIMARY KEY, name TEXT, min_lon REAL, min_lat REAL, max_lon REAL, max_lat REAL, geom_lo TEXT, geom_hi TEXT, cls INTEGER, sys_len REAL);
            INSERT INTO ways VALUES
                (1, '多摩川', 139.6, 35.6, 139.7, 35.7, '[[139.6,35.6],[139.7,35.7]]', '[[139.6,35.6],[139.65,35.66],[139.7,35.7]]', 1, 138.0),
                (2, '境界川', 139.6, 35.6, 139.7, 35.7, '[]', '[]', 1, 30.0),
                (3, '一級小川', 139.6, 35.6, 139.7, 35.7, '[]', '[]', 1, 29.9),
                (4, '二級川', 139.6, 35.6, 139.7, 35.7, '[]', '[]', 2, 50.0),
                (5, '区間外川', 139.6, 35.6, 139.7, 35.7, '[]', '[]', 0, 80.0),
                (6, NULL, 139.6, 35.6, 139.7, 35.7, '[]', '[]', NULL, NULL),
                (7, '遠い川', 135.0, 34.0, 135.1, 34.1, '[]', '[]', 1, 100.0);",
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
        assert_eq!(super::seed_from_file(&pool, &seed_path).await?, Some(7));
        assert_eq!(super::seed_from_file(&pool, &seed_path).await?, None);
        let copied: Vec<(Option<i64>, Option<f64>)> =
            sqlx::query_as("SELECT cls, sys_len FROM river_line_ways ORDER BY id")
                .fetch_all(&pool)
                .await?;
        assert_eq!(copied[0], (Some(1), Some(138.0)));
        assert_eq!(copied[5], (None, None));

        let names = |zoom: f64| {
            let pool = pool.clone();
            async move {
                let mut names: Vec<_> =
                    super::list_in_bbox(&pool, 139.55, 35.55, 139.95, 35.85, zoom)
                        .await?
                        .into_iter()
                        .map(|(name, _)| name.unwrap_or_default())
                        .collect();
                names.sort();
                Ok::<_, anyhow::Error>(names)
            }
        };
        assert!(names(6.9).await?.is_empty());
        let major = vec!["境界川", "多摩川"];
        assert_eq!(names(7.0).await?, major);
        assert_eq!(names(8.9).await?, major);
        let classified = vec!["一級小川", "二級川", "境界川", "多摩川"];
        assert_eq!(names(9.0).await?, classified);
        assert_eq!(names(10.9).await?, classified);
        let all = vec!["", "一級小川", "二級川", "区間外川", "境界川", "多摩川"];
        assert_eq!(names(11.0).await?, all);

        let geom = |zoom: f64| {
            let pool = pool.clone();
            async move {
                let ways = super::list_in_bbox(&pool, 139.55, 35.55, 139.95, 35.85, zoom).await?;
                Ok::<_, anyhow::Error>(
                    ways.into_iter()
                        .find(|(name, _)| name.as_deref() == Some("多摩川"))
                        .map(|(_, geom)| geom),
                )
            }
        };
        assert_eq!(
            geom(10.9).await?.as_deref(),
            Some("[[139.6,35.6],[139.7,35.7]]")
        );
        assert_eq!(
            geom(11.0).await?.as_deref(),
            Some("[[139.6,35.6],[139.65,35.66],[139.7,35.7]]")
        );
        assert!(
            super::list_in_bbox(&pool, 0.0, 0.0, 1.0, 1.0, 11.0)
                .await?
                .is_empty()
        );

        pool.close().await;
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
