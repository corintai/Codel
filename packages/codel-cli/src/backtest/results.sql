-- One completed run per database. All indices are zero-based input positions.
PRAGMA user_version = 1;

CREATE TABLE payloads (
    payload_id INTEGER PRIMARY KEY,
    body TEXT NOT NULL
) STRICT;

CREATE TABLE samples (
    sample_index INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    as_of INTEGER NOT NULL,
    status TEXT NOT NULL,
    baseline_outcome TEXT,
    candidate_outcome TEXT,
    changed INTEGER,
    outcome_changed INTEGER,
    CHECK ((status = 'comparable') = (changed IS NOT NULL)),
    CHECK ((changed IS NULL) = (outcome_changed IS NULL))
) STRICT;

CREATE TABLE side_results (
    sample_index INTEGER NOT NULL REFERENCES samples,
    side TEXT NOT NULL CHECK (side IN ('baseline','candidate')),
    status TEXT NOT NULL,
    code TEXT,
    detail_id INTEGER NOT NULL REFERENCES payloads,
    path_id INTEGER NOT NULL REFERENCES payloads,
    hits_id INTEGER NOT NULL REFERENCES payloads,
    decision_id INTEGER REFERENCES payloads,
    PRIMARY KEY (sample_index,side),
    CHECK ((status = 'ok') = (decision_id IS NOT NULL)),
    CHECK ((status = 'ok') = (code IS NULL))
) STRICT, WITHOUT ROWID;

CREATE TABLE diffs (
    sample_index INTEGER PRIMARY KEY REFERENCES samples,
    payload_id INTEGER NOT NULL REFERENCES payloads
) STRICT;

CREATE TABLE errors (
    sample_index INTEGER NOT NULL,
    side TEXT NOT NULL,
    error_json TEXT NOT NULL,
    PRIMARY KEY (sample_index,side),
    FOREIGN KEY (sample_index,side) REFERENCES side_results
) STRICT, WITHOUT ROWID;

CREATE TABLE run_reports (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    summary_json TEXT NOT NULL,
    transitions_json TEXT NOT NULL,
    coverage_json TEXT NOT NULL
) STRICT;

-- Restore only top-level containers. Never coerce decision fields to SQL numbers
-- or use merge-patch semantics, which would remove explicit JSON nulls.
CREATE VIEW sides AS
SELECT r.sample_index, r.side, r.status, r.code, p.body AS path_json,
       h.body AS hits_json, d.body AS decision_json,
       CASE WHEN r.decision_id IS NULL
            THEN json_set(m.body,'$.path',json(p.body),'$.hits',json(h.body))
            ELSE json_set(m.body,'$.path',json(p.body),'$.hits',json(h.body),'$.decision',json(d.body))
       END AS side_json
FROM side_results r
JOIN payloads m ON m.payload_id=r.detail_id
JOIN payloads p ON p.payload_id=r.path_id
JOIN payloads h ON h.payload_id=r.hits_id
LEFT JOIN payloads d ON d.payload_id=r.decision_id;

-- A LEFT JOIN against the multi-table sides view can materialize an entire
-- baseline even for one ID. Probe the side primary key only for selected rows.
CREATE VIEW decisions AS
SELECT s.*,
       (SELECT side_json FROM sides WHERE sample_index=s.sample_index AND side='baseline') AS baseline_json,
       (SELECT side_json FROM sides WHERE sample_index=s.sample_index AND side='candidate') AS candidate_json,
       (SELECT p.body FROM diffs f JOIN payloads p ON p.payload_id=f.payload_id
        WHERE f.sample_index=s.sample_index) AS diff_json
FROM samples s;
