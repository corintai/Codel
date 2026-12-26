CREATE TABLE refund_requests (subject String, occurred_at Int64) ENGINE = Memory;
INSERT INTO refund_requests
SELECT subject, toInt64(toUnixTimestamp(now())) - age_seconds
FROM values('subject String, age_seconds Int64',
    ('CUST-70431', 1200), ('CUST-70431', 300), ('CUST-70431', 4200),
    ('CUST-92816', 120), ('CUST-92816', 600), ('CUST-92816', 1800),
    ('CUST-65297', 7200));
