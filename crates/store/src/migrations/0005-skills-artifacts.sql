
CREATE TABLE skill_versions (
  chum_id TEXT NOT NULL REFERENCES chums(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  version INTEGER NOT NULL CHECK (version > 0),
  content_hash TEXT NOT NULL,
  status TEXT NOT NULL,
  -- [{path, sha256}] for verification on read; immutable.
  files TEXT NOT NULL,
  data TEXT NOT NULL,
  PRIMARY KEY (chum_id, name, version)
) STRICT;

CREATE TABLE artifacts (
  chum_id TEXT NOT NULL REFERENCES chums(id) ON DELETE CASCADE,
  sha256 TEXT NOT NULL,
  media_type TEXT NOT NULL,
  size INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  data TEXT NOT NULL,
  PRIMARY KEY (chum_id, sha256)
) STRICT;
