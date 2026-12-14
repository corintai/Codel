-- Synthetic history at 2026-01-01 00:00 UTC. The engine applies the time
-- window, dimension and row predicates. SQLite controls snapshot visibility.
CREATE TABLE payments (
    customer_id TEXT NOT NULL,
    occurred_at TEXT NOT NULL,
    status TEXT NOT NULL,
    currency TEXT NOT NULL,
    amount_cents INTEGER NOT NULL,
    visible_at INTEGER NOT NULL DEFAULT 0
) STRICT;
INSERT INTO payments(customer_id, occurred_at, status, currency, amount_cents) VALUES
    ('customer/001','2025-12-31T23:00:00Z','settled','USD',60000),
    ('customer/001','2025-12-31T23:30:00Z','settled','USD',80000),
    ('customer/001','2025-12-31T23:59:59Z','settled','USD',100000),
    ('customer/001','2025-12-31T22:59:59Z','settled','USD',700001),
    ('customer/001','2026-01-01T00:00:00Z','settled','USD',700002),
    ('customer/001','2025-12-31T23:30:00Z','failed','USD',700003),
    ('customer/001','2025-12-31T23:30:00Z','settled','EUR',700004),
    ('customer/002','2025-12-31T23:30:00Z','settled','USD',700005);
-- The event occurred in the window but arrived one second after the cutoff.
INSERT INTO payments VALUES ('customer/001','2025-12-31T23:20:00Z','settled','USD',700006,1767225601);

CREATE TABLE profiles (customer_id TEXT PRIMARY KEY, created_at TEXT NOT NULL, trust INTEGER) STRICT;
INSERT INTO profiles VALUES
    ('customer/001','2025-01-01T00:00:00Z',80),
    ('customer/002','2025-01-01T00:00:01Z',95),
    ('customer/003','2024-01-01T00:00:00Z',79);
CREATE TABLE members (list_id TEXT, item TEXT, PRIMARY KEY(list_id,item)) STRICT;
INSERT INTO members VALUES ('blocked_emails','blocked@example.test'),
    ('trusted_customers','customer/002'),('trusted_customers','customer/003');

-- JSON-encoded keys keep 42 and "42" distinct.
CREATE TABLE states (
    provider TEXT, resource TEXT, typed_key TEXT,
    value TEXT NOT NULL CHECK(json_valid(value)), revision INTEGER NOT NULL,
    PRIMARY KEY(provider, resource, typed_key)
) STRICT;
