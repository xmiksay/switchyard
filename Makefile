# switchyard — build/test/lint targets.
#
# IMPORTANT: the Vue SPA is embedded into the binary by rust-embed
# (`#[folder = "web/dist"]`), so web/dist must exist before any cargo build. build.rs
# guarantees that with a placeholder and then builds the real bundle, so plain `cargo build`
# works on a clean clone. Set SKIP_UI_BUILD=1 to skip the npm step — every target below that
# does not need the bundle already does.
#
# Node version is pinned in .nvmrc.

export CARGO_BUILD_JOBS ?= 4
# Select the .nvmrc node when nvm is installed, and do nothing when it is not.
#
# The file-existence test is load-bearing, not defensive noise: POSIX says `.` on a file it cannot
# find terminates a non-interactive shell, so `. missing.sh || true` does not survive it — the
# shell is already gone. Arch symlinks /bin/sh to bash, which is forgiving, while Ubuntu uses
# dash, which is not, so sourcing unguarded works locally and dies in CI. CI also sets
# NVM_DIR=/nonexistent on purpose, to fall through to the runner's own node.
NVM := if [ -s "$$NVM_DIR/nvm.sh" ]; then . "$$NVM_DIR/nvm.sh" >/dev/null 2>&1 || true; nvm use >/dev/null 2>&1 || true; fi;
NOUI := SKIP_UI_BUILD=1

.DEFAULT_GOAL := help
.PHONY: help deps ui build run runner dev check fmt lint test test-unit test-int test-ui \
        coverage test-db-clean db-create db-reset migrate migrate-status seed dev-user demo-upstream verify image image-runner test-kind clean

help: ## Show this help
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | awk 'BEGIN{FS=":.*?## "}{printf "  \033[36m%-16s\033[0m %s\n",$$1,$$2}'

deps: ## Install frontend dependencies
	cd web && $(NVM) npm ci

ui: ## Build the SPA into web/dist
	cd web && $(NVM) npm run build

build: ## Build the binary (build.rs builds the SPA first)
	cargo build --release

run: ## Run the server
	cargo run -- serve

runner: ## Run a runner daemon against the local server (SY_RUNNER_SERVER, SY_RUNNER_TOKEN_FILE from the env)
	$(NOUI) SY_RUNNER_SERVER=$${SY_RUNNER_SERVER:-http://127.0.0.1:8080} cargo run --bin switchyard-runner -- daemon

dev: ## Hot-reload the SPA against a locally running server on :8080
	cd web && $(NVM) npm run dev

check: ## Fast typecheck, no SPA build
	$(NOUI) cargo check --all-targets

fmt: ## Apply Rust formatting
	cargo fmt

lint: ## Rust fmt-check + clippy, then eslint + vue-tsc
	cargo fmt --check
	$(NOUI) cargo clippy --all-targets -- -D warnings
	cd web && $(NVM) npm run lint && npm run typecheck

test-unit: ## Rust unit tests (lib), no database needed
	$(NOUI) cargo test --lib

# Integration tests are one binary (tests/it), plus trybuild (compile_fail) and http_upstream,
# which sets the process-global HTTP_PROXY. `make test-int TEST=runners_e2e` runs one module.
TEST ?=
ifeq ($(TEST),)
INT_ARGS = --test it --test http_upstream --test compile_fail
else ifneq ($(filter $(TEST),http_upstream compile_fail),)
INT_ARGS = --test $(TEST)
else
INT_ARGS = --test it -- $(TEST)::
endif
test-int: ## Rust integration tests (tests/); needs TEST_DATABASE_URL; TEST=<module> for one
	@test -n "$$TEST_DATABASE_URL" || { echo "TEST_DATABASE_URL is required (make test-int)"; exit 1; }
	$(NOUI) cargo test $(INT_ARGS)

# Every scratch database is a copy of a migrated template named after the migrations' content
# (tests/it/common/template.rs); a test run drops an old one once no run uses it.
TEST_ADMIN_URL = $(shell echo "$(TEST_DATABASE_URL)" | sed 's|/[^/]*$$|/postgres|')
# The name reaches SQL only as a psql variable (`:"db"` quotes it; `-c` would not interpolate it).
# Every test run already drops its databases and sweeps dead runs' leftovers at start; this drops
# all of them, live ones too (FORCE), plus legacy names the sweep cannot prove dead. Run it only
# when no test run is active.
test-db-clean: ## Drop every test template and scratch database, legacy ones too (TEST_DATABASE_URL)
	@test -n "$$TEST_DATABASE_URL" || { echo "TEST_DATABASE_URL is required"; exit 1; }
	@psql "$(TEST_ADMIN_URL)" -tAc "SELECT datname FROM pg_database WHERE datname LIKE 'switchyard\_tpl\_%' OR datname LIKE 'switchyard\_test\_%' OR datname LIKE 'switchyard\_store\_test\_%' OR datname LIKE 'api2mcp\_test\_%' OR datname LIKE 'api2mcp\_store\_test\_%'" \
	  | while read -r db; do \
	      printf '%s\n' 'ALTER DATABASE :"db" WITH IS_TEMPLATE false;' 'DROP DATABASE IF EXISTS :"db" WITH (FORCE);' \
	        | psql "$(TEST_ADMIN_URL)" -q -v ON_ERROR_STOP=1 -v db="$$db" && echo "dropped $$db"; \
	    done

test-ui: ## Frontend unit tests
	cd web && $(NVM) npm run test

test: test-unit test-int test-ui ## All tests

coverage: ## Backend coverage summary
	$(NOUI) cargo llvm-cov --summary-only

# The database is a Postgres you already run locally — there is no container for it.
# ADMIN_URL is DATABASE_URL with the trailing database name swapped for /postgres, which is
# where CREATE/DROP DATABASE have to be issued from.
DB_NAME = $(shell basename "$(DATABASE_URL)")
ADMIN_URL = $(shell echo "$(DATABASE_URL)" | sed 's|/[^/]*$$|/postgres|')

db-create: ## Create the switchyard role and database on the local Postgres (idempotent)
	@psql "$(ADMIN_URL)" -v ON_ERROR_STOP=1 -q \
	  -c "DO \$$\$$ BEGIN IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname='switchyard') \
	      THEN CREATE ROLE switchyard LOGIN PASSWORD 'switchyard' CREATEDB; END IF; END \$$\$$;"
	@psql "$(ADMIN_URL)" -tAc "SELECT 1 FROM pg_database WHERE datname='$(DB_NAME)'" | grep -q 1 \
	  || psql "$(ADMIN_URL)" -q -c "CREATE DATABASE $(DB_NAME) OWNER switchyard"

db-reset: ## Drop and recreate the database in DATABASE_URL, then migrate
	@psql "$(ADMIN_URL)" -v ON_ERROR_STOP=1 -q \
	  -c "DROP DATABASE IF EXISTS $(DB_NAME) WITH (FORCE)" \
	  -c "CREATE DATABASE $(DB_NAME) OWNER switchyard"
	$(MAKE) migrate

migrate: ## Apply pending migrations
	$(NOUI) cargo run -- migrate up

migrate-status: ## Show migration status
	$(NOUI) cargo run -- migrate status

seed: ## Propose the bundled demo pack as space drafts (approve them in the UI: Changes)
	$(NOUI) cargo run -- import --space examples/demo.pack.yaml

# Development only: a local password admin for SY_PASSWORD_LOGIN=true (roadmap O1). Production
# signs in through OIDC; accounts and permissions then come from the IdP.
DEV_EMAIL ?= dev@example.com
DEV_PASSWORD ?= development
DEV_PERMS ?= member,admin
dev-user: ## Create a local password user (DEV_EMAIL/DEV_PASSWORD/DEV_PERMS) for SY_PASSWORD_LOGIN
	SY_CLI_PASSWORD=$(DEV_PASSWORD) $(NOUI) cargo run -- user add $(DEV_EMAIL) --perms $(DEV_PERMS)

demo-upstream: ## Run the fake upstream the demo pack curates (port 8089)
	$(NOUI) cargo run --example demo_upstream

verify: lint test ## The pre-"done" gate

# The release workflow builds the same Dockerfile with the same build args; this is the local
# twin. .git is not in the build context, so the commit is passed in for `switchyard --version`.
image: ## Build the container image as switchyard:dev
	docker build \
	  --build-arg NODE_VERSION=$$(sed 's/^v//' .nvmrc) \
	  --build-arg RUST_VERSION=$$(sed -n 's/^channel = "\(.*\)"$$/\1/p' rust-toolchain.toml) \
	  --build-arg GIT_COMMIT=$$(git rev-parse --short HEAD 2>/dev/null || echo unknown) \
	  -t switchyard:dev .

# The static runner image a k8s Job's init container copies the binary from (Fáze 9).
image-runner: ## Build the static runner image as switchyard-runner:dev
	docker build -f Dockerfile.runner \
	  --build-arg RUST_VERSION=$$(sed -n 's/^channel = "\(.*\)"$$/\1/p' rust-toolchain.toml) \
	  --build-arg GIT_COMMIT=$$(git rev-parse --short HEAD 2>/dev/null || echo unknown) \
	  -t switchyard-runner:dev .

# The k8s Job runner against a real `kind` cluster (Fáze 9; manual, not in CI): needs kind, kubectl,
# docker and TEST_DATABASE_URL; KEEP=1 keeps the cluster `sy-test`.
test-kind: ## Manual k8s test against a kind cluster (needs kind, kubectl, docker, TEST_DATABASE_URL)
	tests/kind/run.sh

clean: ## Remove build artifacts
	cargo clean
	rm -rf web/dist web/node_modules
