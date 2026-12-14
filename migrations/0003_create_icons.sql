-- The images shown for scripts, each under its own id. Never updated once
-- inserted, so clients may cache them by id for good.
CREATE TABLE IF NOT EXISTS icons (
    id UUID PRIMARY KEY,
    -- A PNG, JPEG or WebP image (checked by its magic bytes on upload).
    content BYTEA NOT NULL,
    -- Hex-encoded SHA-256 of `content`, so uploading the same image twice
    -- reuses the first icon.
    checksum TEXT NOT NULL UNIQUE,
    created_at BIGINT NOT NULL
);
