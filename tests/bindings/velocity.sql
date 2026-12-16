CREATE TABLE velocity_events (
    user_id VARCHAR, event_id INT, published_at BIGINT, complete_through BIGINT, source_rev VARCHAR
);
CREATE MATERIALIZED VIEW user_counts AS
SELECT user_id, published_at, complete_through, source_rev, COUNT(event_id) AS transaction_count_5m
FROM velocity_events GROUP BY user_id, published_at, complete_through, source_rev;
INSERT INTO velocity_events
SELECT 'alice', n, 118, 115, 'v1' FROM generate_series(1, 12) AS n;
INSERT INTO velocity_events VALUES ('alice', 13, 121, 121, 'v1'), ('bob', 14, 118, 114, 'v1');
-- A completed window for a known new account, explicitly published with no events.
INSERT INTO velocity_events VALUES ('new', NULL, 118, 115, 'v1');
FLUSH;
