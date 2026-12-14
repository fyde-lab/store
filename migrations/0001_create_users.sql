-- The store's own accounts, unrelated to fyde-server's users.
CREATE TABLE IF NOT EXISTS users (
    id UUID PRIMARY KEY,
    -- Lowercased by `users::service` before it gets here, so uniqueness is
    -- case-insensitive.
    username TEXT NOT NULL UNIQUE,
    -- An Argon2id PHC string (`tools::password`), never the password.
    password_hash TEXT NOT NULL,
    -- 'admin' or 'user'. The first user to register is made an admin.
    role TEXT NOT NULL CHECK (role IN ('admin', 'user')),
    created_at BIGINT NOT NULL
);
