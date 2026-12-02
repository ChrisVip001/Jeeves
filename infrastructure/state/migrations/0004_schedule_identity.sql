CREATE TABLE legacy_schedule_owners (
    name TEXT PRIMARY KEY,
    source TEXT NOT NULL CHECK(source IN ('store', 'skill'))
);

INSERT INTO legacy_schedule_owners(name, source)
SELECT s.name, CASE WHEN j.name IS NULL THEN 'skill' ELSE 'store' END
FROM schedule_state s LEFT JOIN schedule_jobs j ON j.name = s.name;
