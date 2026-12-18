-- One-time demo setup. A name collision aborts without replacing existing objects.
BEGIN;
CREATE SCHEMA corint_scenarios;
CREATE VIEW corint_scenarios.card_attempts AS
SELECT subject, status, floor(extract(epoch FROM now()))::bigint - age_seconds AS occurred_at
FROM (VALUES
    ('card-regular', 'declined', 120),
    ('card-regular', 'approved', 60),
    ('card-regular', 'declined', 720),
    ('card-burst',   'declined', 480),
    ('card-burst',   'declined', 240),
    ('card-burst',   'declined', 60),
    ('card-burst',   'approved', 30),
    ('card-burst',   'declined', 900)
) AS attempts(subject, status, age_seconds);
COMMIT;
