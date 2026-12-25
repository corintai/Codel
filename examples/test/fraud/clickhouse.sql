CREATE TABLE refund_requests (subject String, occurred_at Int64) ENGINE = Memory;
INSERT INTO refund_requests
SELECT subject, toInt64(toUnixTimestamp(now())) - age_seconds
FROM values('subject String, age_seconds Int64',
    ('occasional', 300), ('occasional', 4200),
    ('frequent', 120), ('frequent', 600), ('frequent', 1800),
    ('inactive', 7200));
