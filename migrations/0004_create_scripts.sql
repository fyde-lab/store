-- A script: an identity (its id, which fyde clients install by) and an
-- owner. Everything else belongs to its versions.
CREATE TABLE IF NOT EXISTS scripts (
    id UUID PRIMARY KEY,
    owner_id UUID NOT NULL REFERENCES users (id),
    created_at BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_scripts_owner_id ON scripts (owner_id);

-- Every upload of a script, numbered from 1. Only an approved version is
-- ever served to fyde: the latest approved one.
CREATE TABLE IF NOT EXISTS script_versions (
    script_id UUID NOT NULL REFERENCES scripts (id),
    version BIGINT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    short_description TEXT NOT NULL,
    -- 'scraper' or 'parser'.
    type TEXT NOT NULL,
    -- The Lua source.
    source TEXT NOT NULL,
    -- JSON array of host names.
    allowed_domains TEXT NOT NULL,
    -- JSON object of the parameters, keyed by machine name.
    parameters TEXT NOT NULL,
    uses_browser BOOLEAN NOT NULL,
    icon_id UUID NULL REFERENCES icons (id),
    uploaded_by UUID NULL REFERENCES users (id) ON DELETE SET NULL,
    uploaded_at BIGINT NOT NULL,
    -- 'pending' until an admin reviews it ('approved' or 'rejected'), or
    -- 'superseded' once a newer upload replaces it unreviewed.
    status TEXT NOT NULL CHECK (status IN ('pending', 'approved', 'rejected', 'superseded')),
    -- The reviewer's note to the author (required to reject).
    review_note TEXT NOT NULL DEFAULT '',
    reviewed_by UUID NULL REFERENCES users (id) ON DELETE SET NULL,
    reviewed_at BIGINT NULL,
    PRIMARY KEY (script_id, version)
);

CREATE INDEX IF NOT EXISTS idx_script_versions_status ON script_versions (status, uploaded_at);
