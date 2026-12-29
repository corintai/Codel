-- One-time demo setup. A name collision aborts without replacing existing objects.
BEGIN;
CREATE SCHEMA corint_scenarios;
CREATE VIEW corint_scenarios.card_attempts AS
SELECT subject, status, floor(extract(epoch FROM now()))::bigint - age_seconds AS occurred_at
FROM (VALUES
    ('CARD-6F412A', 'declined', 120),
    ('CARD-6F412A', 'declined', 330),
    ('CARD-6F412A', 'approved', 60),
    ('CARD-6F412A', 'declined', 720),
    ('CARD-9B507D',   'declined', 480),
    ('CARD-9B507D',   'declined', 240),
    ('CARD-9B507D',   'declined', 60),
    ('CARD-9B507D',   'approved', 30),
    ('CARD-9B507D',   'declined', 900)
) AS attempts(subject, status, age_seconds);
COMMIT;
