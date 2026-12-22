CREATE TABLE river_line_ways (
    id INTEGER PRIMARY KEY,
    name TEXT,
    min_lon REAL NOT NULL,
    min_lat REAL NOT NULL,
    max_lon REAL NOT NULL,
    max_lat REAL NOT NULL,
    geom_lo TEXT NOT NULL,
    geom_hi TEXT NOT NULL,
    cls INTEGER,
    sys_len REAL
);

CREATE VIRTUAL TABLE river_line_ways_rtree USING rtree(id, min_lon, max_lon, min_lat, max_lat);
