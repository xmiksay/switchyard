//! m0001 — identity: `users`, `grants`, `sessions`, `service_tokens`, `meta` and the OAuth 2.1
//! authorization server's tables.
//!
//! **`users`.** Exactly one login per row (`ck_users_one_login`): an OIDC identity
//! `(oidc_issuer, oidc_subject)`, created by the first sign-in, or a local password — the
//! dev/test login behind `SY_PASSWORD_LOGIN`, created only by `switchyard user add`. An OIDC
//! user's `email` is informational (never matched on); a password user signs in with it, hence
//! the partial unique index. `permissions` is the raw claim snapshot (design §3) and
//! `permissions_updated_at` drives `SY_PERMS_TTL`; `disabled_at` is `user disable`.
//!
//! **`grants`** hold an IdP refresh token, sealed (`{kid, nonce, ct}`, `secret::keyring`). A
//! session that came from an OIDC login points at its grant; deleting the grant ends the
//! session. An `mcp` grant (2b) belongs to one OAuth client: the codes and tokens issued on it
//! point at it (`grant_id`, cascade), so revoking the grant ends them; a remembered consent keeps a
//! `SET NULL` link to reuse a live grant. `trigger` is Fáze 3. Every sealed column carries
//! `COMMENT … 'sealed'` (the `store::sealed` registry is tested against it).
//!
//! Every token (session cookie, service token, OAuth code/access/refresh) is stored as a sha256
//! hash: each is 256 bits of CSPRNG output, so a fast hash is enough.
//!
//! **`service_tokens`** are the system tokens (roadmap 2d): a user's (`owner_id`, acts with the
//! owner's current permissions) or the space's (`owner_id NULL`, issued by an `admin` —
//! `issued_by` — for an explicit list of space endpoints, always expiring, never the control
//! plane).

use sea_orm_migration::prelude::*;

use super::run_all;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0001_identity"
    }
}

const UP: &[&str] = &[
    "CREATE TABLE users (
        id                     uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        email                  text        NULL,
        display_name           text        NULL,
        password_hash          text        NULL,
        oidc_issuer            text        NULL,
        oidc_subject           text        NULL,
        permissions            jsonb       NOT NULL DEFAULT '[]',
        permissions_updated_at timestamptz NULL,
        disabled_at            timestamptz NULL,
        created_at             timestamptz NOT NULL DEFAULT now(),
        CONSTRAINT ck_users_oidc_pair CHECK ((oidc_issuer IS NULL) = (oidc_subject IS NULL)),
        CONSTRAINT ck_users_one_login CHECK ((password_hash IS NULL) <> (oidc_issuer IS NULL)),
        CONSTRAINT ck_users_password_email CHECK (password_hash IS NULL OR email IS NOT NULL),
        CONSTRAINT ck_users_permissions_array CHECK (jsonb_typeof(permissions) = 'array')
    )",
    "CREATE UNIQUE INDEX ux_users_oidc_identity ON users (oidc_issuer, oidc_subject)
        WHERE oidc_issuer IS NOT NULL",
    "CREATE UNIQUE INDEX ux_users_password_email ON users (email) WHERE password_hash IS NOT NULL",
    "CREATE INDEX ix_users_email ON users (email)",
    "CREATE TABLE oauth_clients (
        id                         uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        client_secret_hash         text        NULL,
        client_name                text        NOT NULL,
        redirect_uris              jsonb       NOT NULL,
        grant_types                jsonb       NOT NULL
                                               DEFAULT '[\"authorization_code\", \"refresh_token\"]',
        token_endpoint_auth_method text        NOT NULL DEFAULT 'none',
        scope                      text        NULL,
        created_at                 timestamptz NOT NULL DEFAULT now()
    )",
    "CREATE TABLE grants (
        id                uuid        PRIMARY KEY,
        user_id           uuid        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        kind              text        NOT NULL CHECK (kind IN ('session', 'mcp', 'trigger')),
        oauth_client_id   uuid        NULL REFERENCES oauth_clients(id) ON DELETE CASCADE,
        refresh_token     jsonb       NOT NULL,
        access_expires_at timestamptz NOT NULL,
        last_refreshed_at timestamptz NULL,
        created_at        timestamptz NOT NULL DEFAULT now(),
        CONSTRAINT ck_grants_mcp_client CHECK ((kind = 'mcp') = (oauth_client_id IS NOT NULL))
    )",
    "CREATE INDEX ix_grants_user ON grants (user_id)",
    "CREATE INDEX ix_grants_user_client ON grants (user_id, oauth_client_id)",
    "COMMENT ON COLUMN grants.refresh_token IS 'sealed'",
    "CREATE TABLE sessions (
        token_hash text        PRIMARY KEY,
        user_id    uuid        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        grant_id   uuid        NULL REFERENCES grants(id) ON DELETE CASCADE,
        expires_at timestamptz NOT NULL,
        created_at timestamptz NOT NULL DEFAULT now()
    )",
    "CREATE TABLE service_tokens (
        id            uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        token_hash    text        NOT NULL,
        token_prefix  text        NOT NULL,
        scope_kind    text        NOT NULL DEFAULT 'user' CHECK (scope_kind IN ('space', 'user')),
        owner_id      uuid        NULL REFERENCES users(id) ON DELETE CASCADE,
        issued_by     uuid        NULL REFERENCES users(id) ON DELETE SET NULL,
        label         text        NOT NULL,
        restricted    boolean     NOT NULL DEFAULT false,
        control_plane boolean     NOT NULL DEFAULT false,
        last_used_at  timestamptz NULL,
        expires_at    timestamptz NULL,
        revoked_at    timestamptz NULL,
        created_at    timestamptz NOT NULL DEFAULT now(),
        CONSTRAINT ck_service_tokens_scope CHECK ((scope_kind = 'space') = (owner_id IS NULL)),
        CONSTRAINT ck_service_tokens_space CHECK (scope_kind = 'user'
            OR (restricted AND NOT control_plane AND expires_at IS NOT NULL))
    )",
    "CREATE UNIQUE INDEX ux_service_tokens_token_hash ON service_tokens (token_hash)",
    "CREATE TABLE meta (key text PRIMARY KEY, value text NOT NULL)",
    "CREATE TABLE oauth_codes (
        code_hash             text        PRIMARY KEY,
        client_id             uuid        NOT NULL REFERENCES oauth_clients(id) ON DELETE CASCADE,
        user_id               uuid        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        redirect_uri          text        NOT NULL,
        code_challenge        text        NOT NULL,
        code_challenge_method text        NOT NULL DEFAULT 'S256',
        resource              text        NULL,
        scope                 text        NULL,
        grant_id              uuid        NULL REFERENCES grants(id) ON DELETE CASCADE,
        used                  boolean     NOT NULL DEFAULT false,
        expires_at            timestamptz NOT NULL,
        created_at            timestamptz NOT NULL DEFAULT now()
    )",
    "CREATE TABLE oauth_consent_requests (
        id                    uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        client_id             uuid        NOT NULL REFERENCES oauth_clients(id) ON DELETE CASCADE,
        redirect_uri          text        NOT NULL,
        scope                 text        NULL,
        resource              text        NULL,
        code_challenge        text        NOT NULL,
        code_challenge_method text        NOT NULL DEFAULT 'S256',
        state                 text        NULL,
        expires_at            timestamptz NOT NULL,
        created_at            timestamptz NOT NULL DEFAULT now()
    )",
    "CREATE TABLE oauth_consents (
        id         uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
        user_id    uuid        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        client_id  uuid        NOT NULL REFERENCES oauth_clients(id) ON DELETE CASCADE,
        scope      text        NOT NULL,
        grant_id   uuid        NULL REFERENCES grants(id) ON DELETE SET NULL,
        created_at timestamptz NOT NULL DEFAULT now()
    )",
    "CREATE UNIQUE INDEX ux_oauth_consents_user_client ON oauth_consents (user_id, client_id)",
    "CREATE TABLE oauth_tokens (
        id                 bigserial   PRIMARY KEY,
        access_token_hash  text        NOT NULL,
        refresh_token_hash text        NULL,
        client_id          uuid        NOT NULL REFERENCES oauth_clients(id) ON DELETE CASCADE,
        user_id            uuid        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        family_id          uuid        NOT NULL,
        grant_id           uuid        NULL REFERENCES grants(id) ON DELETE CASCADE,
        scope              text        NULL,
        resource           text        NULL,
        revoked            boolean     NOT NULL DEFAULT false,
        access_expires_at  timestamptz NOT NULL,
        refresh_expires_at timestamptz NULL,
        created_at         timestamptz NOT NULL DEFAULT now()
    )",
    "CREATE UNIQUE INDEX ux_oauth_tokens_access_hash ON oauth_tokens (access_token_hash)",
    "CREATE UNIQUE INDEX ux_oauth_tokens_refresh_hash ON oauth_tokens (refresh_token_hash)",
];

const DOWN: &[&str] = &[
    "DROP TABLE oauth_tokens",
    "DROP TABLE oauth_consents",
    "DROP TABLE oauth_consent_requests",
    "DROP TABLE oauth_codes",
    "DROP TABLE meta",
    "DROP TABLE service_tokens",
    "DROP TABLE sessions",
    "DROP TABLE grants",
    "DROP TABLE oauth_clients",
    "DROP TABLE users",
];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, UP).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run_all(manager, DOWN).await
    }
}
