CREATE TEMP VIEW scoped_facts AS SELECT * FROM main.facts WHERE layer=(SELECT name FROM memory_layer);
CREATE TEMP VIEW scoped_active_facts AS SELECT * FROM main.active_facts WHERE layer=(SELECT name FROM memory_layer);
CREATE TEMP VIEW scoped_durable_facts AS SELECT * FROM main.durable_facts WHERE layer=(SELECT name FROM memory_layer);
CREATE TEMP VIEW scoped_episodes AS SELECT * FROM main.episodes WHERE layer=(SELECT name FROM memory_layer);
