CREATE VIEW IF NOT EXISTS payroll_deposits AS
  WITH pay(age_days, income_cents) AS (VALUES (120,500000), (60,600000), (10,700000))
  SELECT 'gold' AS subject, income_cents, 'employer' AS payer,
         CAST(strftime('%s','now') AS INTEGER) - age_days * 86400 AS occurred_at,
         CAST(strftime('%s','now') AS INTEGER) - age_days * 86400 + 30 AS posted_at FROM pay;
CREATE VIEW IF NOT EXISTS download_log AS
  WITH files(age_hours, size_mb, device) AS (
    VALUES (1080,50,'a'), (3,100,'a'), (2,200,'a'), (1,300,'b'))
  SELECT subject, size_mb, device,
         CAST(strftime('%s','now') AS INTEGER) - age_hours * 3600 AS occurred_at,
         CAST(strftime('%s','now') AS INTEGER) - age_hours * 3600 + 30 AS posted_at
  FROM files CROSS JOIN (SELECT 'staff' AS subject UNION ALL SELECT 'second-staff');
CREATE VIEW IF NOT EXISTS download_log_limits AS
  SELECT 'staff' AS subject, 1200 AS daily_mb UNION ALL SELECT 'second-staff', 1200;
CREATE VIEW IF NOT EXISTS inference_usage AS
  WITH calls(age_minutes, tokens, model_id) AS (
    VALUES (64800,500,'text-small'), (1440,1000,'text-small'),
           (720,2000,'text-large'), (2,3000,'text-small'))
  SELECT 'assistant' AS subject, tokens, model_id,
         CAST(strftime('%s','now') AS INTEGER) - age_minutes * 60 AS occurred_at,
         CAST(strftime('%s','now') AS INTEGER) - age_minutes * 60 + 30 AS posted_at FROM calls;
CREATE VIEW IF NOT EXISTS inference_usage_limits AS
  SELECT 'assistant' AS subject, 10000 AS weekly_tokens;
-- One ledger snapshot. Only open holds reduce the remaining budget.
CREATE VIEW IF NOT EXISTS purchase_balances AS
  WITH budgets(id, limit_cents, spent_cents) AS (VALUES
    ('project_8',500000,320000), ('project_new',150000,0)),
  holds(budget_id, cents, status) AS (VALUES
    ('project_8',30000,'pending'), ('project_8',90000,'released'),
    ('project_8',80000,'settled'), ('other',10000,'pending'))
  SELECT b.id AS budget_id, b.limit_cents - b.spent_cents -
    COALESCE((SELECT SUM(h.cents) FROM holds h
              WHERE h.budget_id = b.id AND h.status = 'pending'), 0) AS available_cents
  FROM budgets b;
CREATE VIEW IF NOT EXISTS payroll_deposits_history AS
  SELECT subject, json_group_array(json_object('subject', subject,
    'occurred_at', datetime(occurred_at, 'unixepoch'),
    'posted_at', datetime(posted_at, 'unixepoch'))) AS records
  FROM payroll_deposits GROUP BY subject;
CREATE VIEW IF NOT EXISTS download_log_history AS
  SELECT subject, json_group_array(json_object('subject', subject,
    'occurred_at', datetime(occurred_at, 'unixepoch'),
    'posted_at', datetime(posted_at, 'unixepoch'))) AS records
  FROM download_log GROUP BY subject;
CREATE VIEW IF NOT EXISTS inference_usage_history AS
  SELECT subject, json_group_array(json_object('subject', subject,
    'occurred_at', datetime(occurred_at, 'unixepoch'),
    'posted_at', datetime(posted_at, 'unixepoch'))) AS records
  FROM inference_usage GROUP BY subject;
CREATE TABLE IF NOT EXISTS profiles (
  subject TEXT, credit_points INTEGER, PRIMARY KEY(subject));
CREATE TABLE IF NOT EXISTS balances (
  account_id TEXT PRIMARY KEY, outstanding INTEGER NOT NULL) STRICT;
INSERT OR REPLACE INTO balances VALUES ('acct_4',800000);
CREATE VIEW IF NOT EXISTS reservations AS
  WITH holds(account_id, amount_cents, status) AS (VALUES
    ('acct_4',50000,'pending'), ('acct_4',600000,'released'), ('other',400000,'pending'))
  SELECT *, CAST(strftime('%s','now') AS INTEGER) - 60 AS event_timestamp FROM holds;
CREATE VIEW IF NOT EXISTS user_login_events AS
  WITH failures(minutes_ago) AS (VALUES (1),(2),(3),(4),(5))
  SELECT 'u7' AS user_id, 'failed' AS status,
         CAST(strftime('%s','now') AS INTEGER) - 60 * minutes_ago AS at
  FROM failures;
CREATE VIEW IF NOT EXISTS logins AS
  WITH devices(device) AS (VALUES ('d0'),('d1'))
  SELECT 'a9' AS account_id, device, CAST(strftime('%s','now') AS INTEGER) - 60 AS at
  FROM devices;

CREATE TABLE IF NOT EXISTS customer_scores (
  customer_id TEXT PRIMARY KEY, customer_trust_score INTEGER NOT NULL) STRICT;
INSERT OR REPLACE INTO customer_scores VALUES ('customer/001',90),('trusted/001',90);
CREATE VIEW IF NOT EXISTS customers AS
  SELECT customer_id, json_array(json_object('customer_id', customer_id,
    'created_at', strftime('%Y-%m-%dT%H:%M:%SZ','now','-400 days'))) AS records
  FROM customer_scores;
-- Return one snapshot per customer so the engine can evaluate the dynamic status list.
CREATE VIEW IF NOT EXISTS payments AS
  WITH amounts(cents) AS (VALUES (60000),(80000),(100000))
  SELECT customer_id, json_group_array(json_object(
    'customer_id', customer_id, 'amount_cents', cents, 'currency', 'USD',
    'status', 'settled', 'occurred_at', strftime('%Y-%m-%dT%H:%M:%SZ','now','-10 minutes')
  )) AS records
  FROM customer_scores CROSS JOIN amounts GROUP BY customer_id;

CREATE TABLE IF NOT EXISTS blocklist (id INTEGER PRIMARY KEY, members TEXT);
CREATE TABLE IF NOT EXISTS login_events (
  subject TEXT NOT NULL, age_seconds INTEGER NOT NULL,
  status TEXT NOT NULL, PRIMARY KEY(subject, age_seconds)) STRICT;
CREATE VIEW IF NOT EXISTS attempts AS
  SELECT subject, status,
         CAST(strftime('%s','now') AS INTEGER) - age_seconds AS occurred_at
  FROM login_events;
CREATE TABLE IF NOT EXISTS transfer_events (
  subject TEXT NOT NULL, age_seconds INTEGER NOT NULL, amount INTEGER NOT NULL,
  payee TEXT NOT NULL, status TEXT NOT NULL, PRIMARY KEY(subject, age_seconds)) STRICT;
-- Decision keeps this demo database across restarts. Refresh the view
-- atomically so existing fixtures also expose the publication time.
SAVEPOINT refresh_transfers;
DROP VIEW IF EXISTS transfers;
CREATE VIEW transfers AS
  SELECT subject, amount, payee, status,
         CAST(strftime('%s','now') AS INTEGER) - age_seconds AS occurred_at,
         CAST(strftime('%s','now') AS INTEGER) - age_seconds + 60 AS recorded_at
  FROM transfer_events;
RELEASE refresh_transfers;
INSERT OR REPLACE INTO transfer_events VALUES
  ('regular',30,95000,'z','settled'), -- not yet visible
  ('regular',300,400,'a','settled'), ('regular',600,600,'a','settled'),
  ('regular',900,90000,'b','failed'), ('regular',7200,500,'c','settled'),
  ('split',120,3200,'a','settled'), ('split',240,3400,'b','settled'),
  ('split',360,2900,'c','settled'), ('split',480,500,'a','settled');
CREATE TABLE IF NOT EXISTS repayment_events (
  subject TEXT NOT NULL, age_days INTEGER NOT NULL, days_late INTEGER NOT NULL,
  PRIMARY KEY(subject, age_days)) STRICT;
CREATE VIEW IF NOT EXISTS repayments AS
  SELECT subject, days_late,
         CAST(strftime('%s','now') AS INTEGER) - age_days * 86400 AS occurred_at
  FROM repayment_events;
INSERT OR REPLACE INTO repayment_events VALUES
  ('gold',7,0), ('gold',37,0), ('gold',97,45),
  ('silver',7,3), ('silver',37,0), ('repeat',7,3), ('repeat',37,5),
  ('overdue',7,30), ('overdue',37,0), ('basic',7,0);
CREATE TABLE IF NOT EXISTS account_age (
  subject TEXT, days INTEGER, PRIMARY KEY(subject));
CREATE VIEW IF NOT EXISTS account_activity AS
  SELECT subject,
    json_array(json_object('subject', subject,
      'occurred_at', strftime('%Y-%m-%dT%H:%M:%SZ','now','-'||days||' days','-5 minutes'))) AS accounts
  FROM account_age;
INSERT OR REPLACE INTO profiles VALUES ('gold',780),('silver',705),('basic',590),('overdue',705);
INSERT OR REPLACE INTO blocklist VALUES (1,'["blocked"]');
INSERT OR REPLACE INTO account_age VALUES ('linked',60),('rapid',1),('normal',120);
INSERT OR REPLACE INTO login_events VALUES
  ('linked',60,'failed'), ('normal',60,'failed'),
  ('rapid',60,'failed'), ('rapid',120,'failed'),
  ('rapid',180,'failed'), ('rapid',240,'failed'),
  ('rapid',300,'failed'), ('rapid',360,'failed'),
  ('rapid',420,'success'), ('rapid',7200,'failed');
