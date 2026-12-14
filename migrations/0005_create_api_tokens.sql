-- Tokens a user creates to call the store's write API from a program (the
-- fyde-scripts `publish` command), acting as that user. Only each token's
-- SHA-256 is stored, like sessions'.
CREATE TABLE IF NOT EXISTS api_tokens (
    id UUID PRIMARY KEY,
    user_id UUID NOT NULL REFERENCES users (id),
    -- What the user named it, to tell its tokens apart.
    name TEXT NOT NULL,
    -- Hex-encoded SHA-256 of the token.
    token_digest TEXT NOT NULL UNIQUE,
    created_at BIGINT NOT NULL,
    -- When it last authenticated a request, NULL if never.
    last_used_at BIGINT
);

CREATE INDEX IF NOT EXISTS idx_api_tokens_user_id ON api_tokens (user_id);
