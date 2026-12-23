-- Worker resource supply (ADR 0010): JSON object mapping resource class to
-- supply amount, e.g. {"gpu": 1}. An order's declared "resources" are
-- satisfiable on a worker when its supply covers every requested class;
-- otherwise the dispatch pass holds the order as a `resource_wait` blocker.
ALTER TABLE worker_profiles ADD COLUMN resources TEXT NOT NULL DEFAULT '{}';