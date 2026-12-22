# MCP Endpoint and `kammerz-core` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Kammerz serves an MCP endpoint at `/mcp` so Claude Desktop can log rolls, shots and lab
activity by conversation, with all rules shared with the REST API through a new `kammerz-core`
crate.

**Architecture:** Phase 1 moves domain code (services, validation, lifecycle derivation, DB init)
into `core/`, and pushes the rules for rolls, shots and lab development down from the axum
handlers into core functions. Phase 2 adds `src/mcp/` to the root crate: an rmcp streamable-HTTP
service behind a bearer token, whose tools are arguments → one core call → a view.

**Tech Stack:** Rust 2024 (MSRV 1.85), axum 0.8, SeaORM 1.1, SQLite, `rmcp` (server, macros,
`transport-streamable-http-server`, schemars), argon2, SvelteKit/Svelte 5.

**Spec:** `docs/superpowers/specs/2026-12-21-mcp-endpoint-design.md`. Read it before any task.

**Reference implementation:** `../chorez/src/mcp/` and `../chorez/tests/mcp_test.rs` are the
template for every rmcp detail (service construction, `#[tool_router]` blocks, error mapping,
test harness). Copy its structure; do not write rmcp calls from memory.

## Global Constraints

- `kammerz-core` never depends on axum, rmcp, tower, tower-http, http or reqwest.
- No query and no business rule lives in `src/mcp/`. A rule a tool needs goes in core.
- REST behavior does not change in Phase 1. Existing files under `tests/` may change `use` paths
  only; no assertion, status code or message changes.
- No MCP tool deletes anything or clears a lifecycle date.
- A write tool never replaces a value that is already set to something different.
- A tool never writes when a name is ambiguous or unknown. It returns the candidates.
- Dates are `YYYY-MM-DD`. An omitted date is the server's local today.
- Aperture and shutter speed are stored bare (`2.8`, `1/125`).
- MCP input structs use `#[serde(deny_unknown_fields)]`.
- `/mcp` accepts the token only in `Authorization: Bearer`. No CORS layer is added. rmcp's
  `Host` allowlist stays on.
- Comments and docs follow the user's rules: full sentences, no history narration, no `//` block
  over 10 lines, tests use `//` comments, no issue ids in `///` docs.
- Every task ends green on `just check`. Run `just fmt` before each commit and restore
  `frontend/build/.gitkeep` if a build deleted it.

## PR boundaries

| PR | Tasks | Notes                                                  |
| -- | ----- | ------------------------------------------------------ |
| A  | 1     | Mechanical move. Merge and re-gate `main` before PR B. |
| B  | 2–4   | Rule push-down.                                        |
| C  | 5     | `date_expected` column, backend and frontend.          |
| D  | 6–13  | The MCP endpoint.                                      |

Beads: `bd` cannot open this project's database at the moment (schema v53, installed `bd` wants
v74). Do not run `bd doctor --fix`. Ask the owner before migrating; until then this plan's
checkboxes are the task record.

## Review Focus

1. **`log_shot` with a counter reading whose frame is already logged** (the owner says the same
   number twice): nothing is written, and the reply says the frame exists. `confirm_gap` does not
   override this. Pinned in Task 9.
2. **A roll whose frame numbers are not plain integers** (`12A`, `0A`): `log_shot` skips the gap
   check, still refuses a duplicate, and never panics on the parse. Pinned in Task 9.
3. **Two cameras with the same brand and model**: a tool naming "F3" returns both labels with
   their serial or copy suffix and writes nothing; it never picks the first. Pinned in Task 8.
4. **A malformed `KAMMERZ_MCP_TOKEN_HASH`** (a `$` mangled by `.env` quoting): the server refuses
   to start with an operator message naming the variable, instead of serving a `/mcp` that
   rejects every token. Pinned in Task 6.
5. **`log_shot` by camera when no roll, or more than one roll, is loaded in it**: the reply lists
   the camera's shooting-phase rolls (or says there are none) and writes nothing. Pinned in
   Task 9.

---

## Phase 1: `kammerz-core`

### Task 1: Create the crate and move domain code into it

**Files:**

- Create: `core/Cargo.toml`, `core/src/lib.rs`, `core/src/error.rs`, `core/src/friendly.rs`
- Move: `src/activity.rs`, `src/patch.rs`, `src/validate.rs`, `src/db.rs`, `src/services/*` →
  `core/src/…` (same relative names)
- Move: `src/services/import_service.rs` → `src/import_client.rs` (stays in the root crate,
  because it owns the reqwest client)
- Modify: `Cargo.toml` (workspace member `core`, dependency `kammerz-core = { path = "core" }`),
  `src/lib.rs`, `src/error.rs`, `src/routes/mod.rs`, every `src/routes/*.rs` import, `src/main.rs`,
  `tests/**/*.rs` imports, `justfile`
- Modify: `.claude/rules/architecture.md`, `.claude/rules/backend-patterns.md`

**Interfaces:**

- Produces, in `kammerz_core::error`:

```rust
pub type DomainResult<T> = Result<T, DomainError>;

#[derive(Debug)]
pub enum DomainError {
    /// A rule rejected the input. The message is shown to the user as written.
    Validation(String),
    NotFound(String),
    Database(sea_orm::DbErr),
}
impl From<sea_orm::DbErr> for DomainError; // → Database

pub trait OptionExt<T> { fn or_not_found(self, label: &str, id: i32) -> DomainResult<T>; }
pub trait DbOptionExt<T> { fn or_404_db(self, label: &str, id: i32) -> Result<T, sea_orm::DbErr>; }
```

- Produces, in `kammerz_core::friendly`: `Op`, `friendly_err`, `friendly_txn_err`,
  `friendly_delete_err` with today's signatures, except that the two returning `AppError` return
  `DomainError` (`UnprocessableEntity` → `Validation`, `NotFound` → `NotFound`).
- Produces, in the root crate: `impl From<DomainError> for AppError` mapping `Validation` →
  `UnprocessableEntity`, `NotFound` → `NotFound`, `Database(e)` → `Internal(e.to_string())`.
- The import split: the step that applies a parsed roll (`RollService::import_roll` and its
  `ImportDevRecord`/`ImportShotEntry` types) is already in `roll_service.rs` and moves to core
  with it. `ParsedRoll`, `ParsedShot` and `ModelInfo` move to core only if a core function names
  them; otherwise they stay in `src/import_client.rs` beside the HTTP client.
- `SetOutcome` (Task 10) lives in `kammerz_core::services::roll_service` and is reused by
  Task 11.
- `validate.rs` functions return `DomainResult`. The root crate keeps `AppError`, `AppResult` and
  its own `OptionExt::or_404`. It re-exports nothing from core; callers write `kammerz_core::…`.

- [ ] **Step 1:** Create `core/Cargo.toml` (package `kammerz-core`, edition 2024, same license and
      `rust-version`) with only the dependencies the moved files use: `entity`, `migration`,
      `sea-orm`, `sqlx`, `serde`, `serde_json` if needed, `chrono`, `tracing`, `tokio`.
- [ ] **Step 2:** `git mv` the files, add `DomainError` and `friendly.rs`, move the `friendly_*`
      unit tests from `src/routes/mod.rs` into `core/src/friendly.rs` (matching on `DomainError`
      variants), and fix imports until `cargo build --workspace` passes. Handler bodies change only in
      their `use` lines.
- [ ] **Step 3:** Add a unit test in `src/error.rs`:

```rust
#[test]
fn domain_errors_keep_their_http_status() {
    assert!(matches!(AppError::from(DomainError::Validation("x".into())), AppError::UnprocessableEntity(m) if m == "x"));
    assert!(matches!(AppError::from(DomainError::NotFound("y".into())), AppError::NotFound(m) if m == "y"));
}
```

- [ ] **Step 4:** Add a layering gate to the `ci-backend` recipe in `justfile`, before the build:

```bash
if cargo tree -p kammerz-core --edges normal --prefix none | rg -q '^(axum|rmcp|reqwest|tower|tower-http|http) '; then
    echo "kammerz-core must not depend on a web or MCP crate" >&2; exit 1
fi
```

- [ ] **Step 5:** Run `just check`. Expected: PASS, with `git diff main -- tests/` showing only
      `use` line changes.
- [ ] **Step 6:** Update `architecture.md` (workspace layout, `core/` contents, `import_client`)
      and `backend-patterns.md` (handlers call `kammerz_core`; `DomainError` → `AppError`; the
      layering gate).
- [ ] **Step 7:** Commit: `refactor: extract domain code into the kammerz-core crate`.

### Task 2: Push roll rules into core

**Files:**

- Create: `core/src/inputs/mod.rs`, `core/src/inputs/rolls.rs`
- Modify: `core/src/services/roll_service.rs`, `src/routes/rolls.rs`
- Test: `core/tests/rolls.rs`, `core/tests/common/mod.rs`

**Interfaces:**

- Produces `kammerz_core::inputs::{CreateRoll, UpdateRoll}`: the bodies of today's
  `CreateRollDto` and `UpdateRollDto`, unchanged field for field, still `Deserialize` with
  `double_option`. Both also derive `Default`.
- Produces:

```rust
impl RollService {
    pub async fn create_roll(db: &DatabaseConnection, input: CreateRoll) -> DomainResult<i32>;
    pub async fn update_roll(db: &DatabaseConnection, id: i32, input: UpdateRoll) -> DomainResult<()>;
}
```

They hold everything `routes::rolls::{create, update}` do today between the extractors and the
response: validation, the archive done-XOR-N/A rule, the transaction, the `RollLoaded` event,
and the `friendly_txn_err("roll", Op::Write, …)` mapping.

- Produces `core/tests/common/mod.rs`: `pub async fn test_db() -> DatabaseConnection`
  (`kammerz_core::db::init("sqlite::memory:")`).

- [ ] **Step 1: Write failing tests** in `core/tests/rolls.rs`:

```rust
// create_roll_rejects_a_blank_label: roll_id "  " → Err(DomainError::Validation(_))
// create_roll_rejects_a_bad_date: date_loaded "12/21/2026" → Validation
// create_roll_archive_date_clears_na: date_archived Some("2026-12-01") + archive_na Some(true)
//   → stored row has archive_na == false
// update_roll_setting_na_clears_archive_date: existing date_archived, update archive_na Some(true)
//   → stored date_archived == None
// update_roll_missing_id_is_not_found: update_roll(&db, 9999, default) → Err(NotFound(_))
// create_roll_records_a_roll_loaded_event: one roll_events row of type RollLoaded
```

- [ ] **Step 2:** Run `cargo test -p kammerz-core --test rolls`. Expected: FAIL to compile
      (`create_roll` not found).
- [ ] **Step 3:** Move the DTOs to `core/src/inputs/rolls.rs` and the handler logic to the two
      functions. The handlers become `Json(data): Json<CreateRoll>` →
      `RollService::create_roll(&db, data).await?`.
- [ ] **Step 4:** Run `cargo test --workspace`. Expected: PASS, `tests/rolls.rs` untouched.
- [ ] **Step 5:** Commit: `refactor(rolls): move create and update rules into kammerz-core`.

### Task 3: Push shot rules into core

**Files:**

- Create: `core/src/inputs/shots.rs`
- Modify: `core/src/services/shot_service.rs`, `src/routes/shots.rs`
- Test: `core/tests/shots.rs`

**Interfaces:**

- Produces `kammerz_core::inputs::{CreateShot, UpdateShot}` (today's DTOs, plus `Default` on
  `UpdateShot`).
- Produces:

```rust
impl ShotService {
    pub async fn create_shot(db: &DatabaseConnection, input: CreateShot) -> DomainResult<i32>;
    pub async fn update_shot(db: &DatabaseConnection, id: i32, input: UpdateShot) -> DomainResult<()>;
    pub async fn delete_shot(db: &DatabaseConnection, id: i32) -> DomainResult<()>;
}
```

- [ ] **Step 1: Write failing tests** in `core/tests/shots.rs`:

```rust
// create_shot_rejects_a_blank_frame_number → Validation
// create_shot_rejects_latitude_out_of_range: gps_lat Some(91.0) → Validation
// create_shot_links_lenses_and_records_an_event: lens_ids Some(vec![lens]) →
//   get_lenses_for_shot == [lens], one ShotLogged event with summary "Frame 5 logged"
// create_shot_for_a_missing_roll_reads_as_a_missing_reference →
//   Validation("This shot references a record that no longer exists.")
// update_shot_missing_id_is_not_found
// delete_shot_missing_id_is_not_found
```

- [ ] **Step 2:** Run `cargo test -p kammerz-core --test shots`. Expected: FAIL to compile.
- [ ] **Step 3:** Move the DTOs and the three handler bodies into core. Handlers become one call
      each.
- [ ] **Step 4:** Run `cargo test --workspace`. Expected: PASS.
- [ ] **Step 5:** Commit: `refactor(shots): move create, update and delete rules into kammerz-core`.

### Task 4: Push lab development rules into core

**Files:**

- Create: `core/src/inputs/lab_dev.rs`
- Modify: `core/src/services/development_service.rs`, `src/routes/development.rs`
- Test: `core/tests/lab_dev.rs`

**Interfaces:**

- Produces `kammerz_core::inputs::{CreateLabDev, UpdateLabDev}` (today's DTOs, plus `Default` on
  both).
- Produces:

```rust
impl DevelopmentService {
    pub async fn add_lab_dev(db: &DatabaseConnection, input: CreateLabDev) -> DomainResult<i32>;
    pub async fn edit_lab_dev(db: &DatabaseConnection, id: i32, input: UpdateLabDev) -> DomainResult<()>;
}
```

The self-development handlers and `delete_lab_dev` keep their logic in the route file.

- [ ] **Step 1: Write failing tests** in `core/tests/lab_dev.rs`:

```rust
// add_lab_dev_refuses_a_roll_with_a_self_dev →
//   Validation("This roll already has a self development record — delete it first.")
// add_lab_dev_rejects_negative_cost: cost Some(-1.0) → Validation
// add_lab_dev_moves_the_roll_to_development: after add with date_dropped_off,
//   RollService::get_with_details(..).activity().group_key == 1
// edit_lab_dev_received_date_completes_development: date_received Some(Some("2026-12-28")) →
//   group_key == 2
// edit_lab_dev_first_pickup_records_negatives_picked_up_event
```

- [ ] **Step 2:** Run `cargo test -p kammerz-core --test lab_dev`. Expected: FAIL to compile.
- [ ] **Step 3:** Move the two DTOs and handler bodies into core.
- [ ] **Step 4:** Run `just check`. Expected: PASS.
- [ ] **Step 5:** Commit: `refactor(development): move lab development rules into kammerz-core`.

### Task 5: Add the lab's expected-ready date

**Files:**

- Create: `migration/src/m20261221_000031_add_lab_dev_date_expected.rs`
- Modify: `migration/src/lib.rs`, `entity/src/development_lab.rs`, `core/src/inputs/lab_dev.rs`,
  `core/src/services/development_service.rs` (`LabDevListItem` if it lists columns),
  `frontend/src/lib/types/index.ts`, `frontend/src/lib/components/rolls/DevelopmentSection.svelte`
- Test: `core/tests/lab_dev.rs`, `tests/development.rs`

**Interfaces:**

- Produces `development_lab::Model.date_expected: Option<String>`, `CreateLabDev.date_expected:
  Option<String>`, `UpdateLabDev.date_expected: Option<Option<String>>` (double option), and the
  TypeScript field `date_expected: string | null`.

- [ ] **Step 1: Write failing tests.**

```rust
// core: add_lab_dev_stores_the_expected_date: date_expected Some("2026-12-28") round-trips
// core: add_lab_dev_rejects_a_bad_expected_date: "next week" → Validation
// core: expected_date_does_not_change_the_phase: group_key is 1 with and without it
// tests/development.rs: POST then GET /api/development/lab/for-roll/{id} returns "date_expected"
```

- [ ] **Step 2:** Run them. Expected: FAIL to compile (`date_expected` unknown).
- [ ] **Step 3:** Write the migration as a nullable `ADD COLUMN`, guarded so a re-run is a no-op.
      Use `m20260711_000026_add_negatives_pickup.rs` as the template, and read the table name from
      `#[sea_orm(table_name = …)]` in the entity. Add the entity field, the input fields and
      `validate_date_opt("date_expected", …)` in `add_lab_dev` and `edit_lab_dev`.
- [ ] **Step 4:** Dispatch the `migration-checker` agent on the new migration and fix what it
      finds.
- [ ] **Step 5:** Frontend: add the type field; in the lab dialog add
      `<Input type="date" class="h-[38px]">` labeled "Expected ready"; on the Development row show
      "Expected {date}" while `date_received` is empty. Follow `UI_DESIGN.md`.
- [ ] **Step 6:** Run `just check`, then `just dev` and confirm in the browser that the date saves,
      shows on the row, and disappears from the row once a received date is set.
- [ ] **Step 7:** Commit: `feat(development): record when the lab expects a roll to be ready`.

---

## Phase 2: the `/mcp` endpoint

### Task 6: Token, config and the `mcp-token` command

> **Amended during execution:** the token hash is a SHA-256 hex digest compared in constant time,
> not argon2. `hash` returns `String`, `is_well_formed_hash` checks for 64 hex characters, the
> `.env` line needs no quotes, and Task 7 verifies inline without a blocking thread. Where the text
> below says argon2, the spec's Auth section governs.

**Files:**

- Create: `src/auth/mcp_token.rs`
- Modify: `src/auth/mod.rs`, `src/config.rs`, `src/main.rs`, `Cargo.toml`, `deploy/.env.example`
- Test: unit tests in `src/auth/mcp_token.rs` and `src/config.rs`

**Interfaces:**

- Produces:

```rust
// src/auth/mcp_token.rs
/// 32 random bytes as unpadded base64url (43 characters).
pub fn generate() -> String;
pub fn hash(token: &str) -> Result<String, String>;      // argon2, via auth::password
pub fn verify(token: &str, hash: &str) -> bool;
pub fn is_well_formed_hash(hash: &str) -> bool;          // parses as an argon2 PHC string
```

```rust
// AppConfig gains
pub mcp_token_hash: Option<String>,    // KAMMERZ_MCP_TOKEN_HASH; empty string reads as unset
pub mcp_allowed_hosts: Option<String>, // KAMMERZ_MCP_ALLOWED_HOSTS, comma-separated
```

- `AppConfig::from_env()` returns `Err("KAMMERZ_MCP_TOKEN_HASH is not a valid argon2 hash. Generate
  one with: kammerz mcp-token")` when the hash is set and malformed.
- `kammerz mcp-token` prints the token on one line and `KAMMERZ_MCP_TOKEN_HASH='<hash>'` on the
  next, then a line saying the token is shown once. It takes no arguments.

- [ ] **Step 1: Write failing tests.**

```rust
// generate_is_43_url_safe_chars_and_differs_each_call
// a_generated_token_verifies_against_its_hash
// a_different_token_does_not_verify
// verify_is_false_for_a_malformed_hash          (no panic)
// config: a_malformed_mcp_token_hash_is_a_startup_error   (Review Focus 4)
// config: an_empty_mcp_token_hash_reads_as_unset
```

Config tests that set env vars follow the `std::sync::Once` rule in `tech-stack.md`; prefer
testing a pure `fn parse_mcp_token_hash(Option<String>) -> Result<Option<String>, String>`.

- [ ] **Step 2:** Run `cargo test -p kammerz mcp_token`. Expected: FAIL to compile.
- [ ] **Step 3:** Implement. Take random bytes from the OS RNG already in the dependency tree
      (argon2's `password_hash::rand_core::OsRng`); add `base64` for the encoding.
- [ ] **Step 4:** Add the subcommand beside `hash-password` in `main.rs`, and document both
      variables in `deploy/.env.example`, including the single quotes the `$` characters need.
- [ ] **Step 5:** Run `cargo test -p kammerz` and `cargo run -- mcp-token`. Expected: tests pass;
      the command prints two lines of the shapes above.
- [ ] **Step 6:** Commit: `feat(mcp): add the bearer token and its mcp-token command`.

### Task 7: The endpoint skeleton, mounted and authenticated

**Files:**

- Create: `src/mcp/mod.rs`, `src/mcp/auth.rs`, `src/mcp/handler/mod.rs`, `src/mcp/schemas.rs`,
  `src/mcp/view.rs`, `src/mcp/error.rs`
- Modify: `Cargo.toml` (`rmcp`, `schemars`), `src/lib.rs`, `src/main.rs`
- Test: `tests/mcp.rs`, `tests/common/mod.rs`

**Interfaces:**

- Produces:

```rust
// src/mcp/mod.rs
/// The MCP service behind the bearer-token check. `extra_hosts` adds comma-separated
/// `Host` values to rmcp's loopback defaults.
pub fn router(db: DatabaseConnection, token_hash: String, extra_hosts: Option<&str>) -> Router;

/// Nests `router` at `/mcp` when `config.mcp_token_hash` is set, and returns `app`
/// unchanged otherwise.
pub fn mount(app: Router, db: &DatabaseConnection, config: &AppConfig) -> Router;
```

```rust
// src/mcp/error.rs
/// Validation and NotFound carry their message to the client; Database is logged and opaque.
pub(crate) fn to_mcp(err: DomainError) -> rmcp::ErrorData;
```

```rust
// src/mcp/view.rs
#[derive(Serialize)] pub(crate) struct Day { pub date: String, pub weekday: String } // "Monday"
impl Day { pub fn parse(date: &str) -> Option<Day>; }
```

- `handler::KammerzMcp::new(db)` holds the `DatabaseConnection`. `handler::INSTRUCTIONS` is a
  `&str` returned from `get_info`. `handler::TOOL_ROUTER` combines the `#[tool_router]` blocks.
- This task ships one tool, `server_info`, with no arguments, returning
  `{ "version": CARGO_PKG_VERSION, "today": Day }`.
- Transport config, as in chorez: allowed hosts merged, `with_legacy_session_mode(false)`,
  `with_json_response(true)`.
- `main.rs` calls `kammerz::mcp::mount(app, &db, &config)` as the last step, after every layer,
  so `/mcp` sits outside the session layer and never reads or sets a cookie. Put a `//` comment
  there saying the call must stay last and why.
- Test helper in `tests/common/mod.rs`: `pub async fn mcp_app(token: &str) -> (Router,
  DatabaseConnection)` builds an in-memory DB and `mcp::router` with `hash(token)`; and
  `pub async fn mcp_call(app: &Router, token: &str, tool: &str, args: Value) -> Value` posts a
  JSON-RPC `tools/call` with `Host: localhost` and returns the parsed result.

- [ ] **Step 1: Write failing tests** in `tests/mcp.rs`:

```rust
const EXPECTED_TOOLS: &[&str] = &["server_info"];
// tools_list_matches_expected_tools          (sorted names == EXPECTED_TOOLS sorted)
// a_request_without_a_token_is_401
// a_request_with_a_wrong_token_is_401
// a_token_in_the_query_string_is_401         (?token=<valid>, no header)
// a_request_with_an_unlisted_host_is_403     (Host: evil.example, valid token)
// an_extra_allowed_host_is_accepted          (extra_hosts Some("kammerz.local"))
// mcp_is_absent_without_a_token_hash         (mount with None → POST /mcp is 404 or SPA-less 404)
// mcp_never_sets_a_cookie                    (no set-cookie header on a successful call)
// server_info_reports_today_with_its_weekday
```

- [ ] **Step 2:** Run `cargo test -p kammerz --test mcp`. Expected: FAIL to compile.
- [ ] **Step 3:** Add `rmcp` with features `server`, `macros`,
      `transport-streamable-http-server`, `schemars`. Start from chorez's version. If it does not
      build on Rust 1.85, try the newest release that does; only if none does, raise `rust-version`
      and record the new floor in `.claude/rules/tech-stack.md`.
- [ ] **Step 4:** Implement the modules from the chorez template. Verify the token with
      `mcp_token::verify` on a blocking thread, the way the login handler runs argon2.
- [ ] **Step 5:** Run `cargo test -p kammerz --test mcp`. Expected: PASS.
- [ ] **Step 6:** Commit: `feat(mcp): serve an authenticated MCP endpoint at /mcp`.

### Task 8: Display names, name resolution and the read tools

**Files:**

- Create: `core/src/display.rs`, `src/mcp/resolve.rs`, `src/mcp/handler/reads.rs`
- Modify: `core/src/lib.rs`, `src/mcp/handler/mod.rs`, `src/mcp/schemas.rs`, `src/mcp/view.rs`
- Test: unit tests in `core/src/display.rs` and `src/mcp/resolve.rs`, `tests/mcp.rs`

**Interfaces:**

- Produces, in `kammerz_core::display`, Rust ports of the frontend's
  `buildCameraLabels` (`frontend/src/lib/utils/disambiguate.ts`) and `lensDisplayName`
  (`frontend/src/lib/utils/lens.ts`), with the same outputs:

```rust
pub fn camera_labels(cameras: &[camera::Model]) -> HashMap<i32, String>; // "(S/N x)" / "(Copy N)"
pub fn lens_label(lens: &lens::Model) -> String;
pub fn lens_labels(lenses: &[lens::Model]) -> HashMap<i32, String>;      // disambiguated
pub fn film_stock_label(stock: &film_stock::Model) -> String;            // as the app shows it
```

- Produces, in `src/mcp/resolve.rs`:

```rust
/// Finds the one candidate `query` names. Matching ignores case. A label equal to the
/// query wins outright; otherwise every whitespace-separated word of the query must
/// appear in the label.
/// Errors: no match → "No {kind} matches \"{query}\". Known: a, b, c."
///         several → "\"{query}\" matches more than one {kind}: a, b. Say which."
pub(crate) fn pick<'a, T>(kind: &str, query: &str, candidates: &'a [(T, String)]) -> Result<&'a T, McpError>;

pub(crate) async fn roll_by_label(db: &DatabaseConnection, label: &str) -> Result<RollWithDetails, McpError>;
pub(crate) async fn camera(db: &DatabaseConnection, name: &str) -> Result<camera::Model, McpError>;
pub(crate) async fn lens(db: &DatabaseConnection, name: &str) -> Result<lens::Model, McpError>;
pub(crate) async fn film_stock(db: &DatabaseConnection, name: &str) -> Result<film_stock::Model, McpError>;
pub(crate) async fn lab(db: &DatabaseConnection, name: &str) -> Result<lab::Model, McpError>;
```

Each loads its list through the existing core service and builds labels with
`kammerz_core::display`. Sold cameras and lenses are still candidates.

- Produces, in `view.rs`: `RollSummary { roll: String, camera: Option<String>, film_stock:
  Option<String>, default_lens: Option<String>, badge: String, group_key: i32, done: bool,
  shot_count: i64, last_frame: Option<String>, loaded: Option<Day>, finished: Option<Day> }` with
  `RollSummary::from_details(&RollWithDetails, &Labels)`.
- Tools (all read-only, added to `EXPECTED_TOOLS`):

| Tool               | Arguments       | Returns                                                                                                                                                            |
| ------------------ | --------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `get_overview`     | none            | `today: Day`, and every roll with `done == false` as `RollSummary`, ordered by `group_key` then most recent                                                        |
| `get_roll`         | `roll: String`  | `RollSummary`, its shots (frame, date as `Day`, time, aperture, shutter, lens labels, location, notes), and the lab or self development record with dates as `Day` |
| `list_cameras`     | none            | label, format, mount, `sold: bool`, fixed lens label if any                                                                                                        |
| `list_lenses`      | none            | label, mount, `sold: bool`                                                                                                                                         |
| `list_film_stocks` | none            | label, format, ISO                                                                                                                                                 |
| `list_labs`        | none            | name, location                                                                                                                                                     |
| `search`           | `query: String` | `SearchService::search` results, with rolls as label + badge                                                                                                       |

- [ ] **Step 1: Write failing unit tests.** In `core/src/display.rs`, port the cases in
      `frontend/src/lib/utils/disambiguate.test.ts` and `lens.test.ts` one for one. In
      `src/mcp/resolve.rs`:

```rust
// pick_exact_label_wins_over_partial: ["Nikon F3", "Nikon F3 HP"], "nikon f3" → first
// pick_matches_all_words_in_any_order: ["Horn Photo"], "photo horn" → ok
// pick_no_match_lists_known_names
// pick_two_matches_lists_both_and_picks_neither:
//   ["Nikon F3 (S/N 1234)", "Nikon F3 (S/N 9876)"], "F3" → Err naming both   (Review Focus 3)
```

- [ ] **Step 2:** Run `cargo test --workspace display resolve`. Expected: FAIL to compile.
- [ ] **Step 3:** Implement `display.rs` and `resolve.rs`. Run the tests. Expected: PASS.
- [ ] **Step 4: Write failing tool tests** in `tests/mcp.rs`:

```rust
// get_overview_lists_only_rolls_that_are_not_done
// get_overview_reports_shot_count_and_last_frame
// get_roll_unknown_label_lists_nothing_and_errors
// get_roll_shows_dates_with_weekdays: date_loaded "2026-12-21" → weekday "Monday"
// list_cameras_disambiguates_duplicates
```

- [ ] **Step 5:** Implement the tools in `handler/reads.rs`. Run `cargo test -p kammerz --test mcp`.
      Expected: PASS.
- [ ] **Step 6:** Commit: `feat(mcp): add name resolution and the read tools`.

### Task 9: `log_shot`

**Files:**

- Create: `core/src/inputs/log_shot.rs`, `src/mcp/handler/shots.rs`, `src/mcp/normalize.rs`
- Modify: `core/src/services/shot_service.rs`, `core/src/patch.rs`, `src/mcp/schemas.rs`
- Test: `core/tests/log_shot.rs`, `tests/mcp.rs`

**Interfaces:**

- Produces, in core:

```rust
// core/src/patch.rs
pub fn today_string() -> String; // server-local date, YYYY-MM-DD

// core/src/inputs/log_shot.rs
#[derive(Debug, Default)]
pub struct LogShot {
    pub roll_id: i32,
    pub counter_reading: Option<i32>,
    pub confirm_gap: bool,
    pub lens_id: Option<i32>,
    pub aperture: Option<String>,
    pub shutter_speed: Option<String>,
    pub date: Option<String>,
    pub time: Option<String>,
    pub location: Option<String>,
    pub notes: Option<String>,
}
#[derive(Debug)]
pub struct LoggedShot { pub shot_id: i32, pub frame_number: String, pub date: String, pub lens_id: Option<i32> }

impl ShotService {
    /// The lens a new shot on this roll gets when none is named: the camera's fixed
    /// lens, else the roll's most recently logged lens, else the roll's default lens,
    /// else the camera's default lens.
    pub async fn default_lens_for_roll(db: &DatabaseConnection, roll_id: i32) -> DomainResult<Option<i32>>;
    /// The fixed lens of the roll's camera, when its mount is named "Fixed Lens".
    pub async fn fixed_lens_for_roll(db: &DatabaseConnection, roll_id: i32) -> DomainResult<Option<i32>>;
    pub async fn log_shot(db: &DatabaseConnection, input: LogShot) -> DomainResult<LoggedShot>;
}
```

- `log_shot` rules, in order, each a `DomainError::Validation` with this text:
  1. `counter_reading < 1` → `"counter_reading must be 1 or more."`
  2. Frame = `counter_reading - 1`; when the reading is omitted, frame =
     `suggest_next_frame`.
  3. The frame already exists on the roll (string equality after trim) →
     `"Frame {n} is already logged on this roll. Nothing was logged."` `confirm_gap` does not
     override this.
  4. A reading was given, every existing frame number on the roll parses as an integer, the
     frame differs from the next expected one, and `confirm_gap` is false →
     `"The counter implies frame {n}, but the catalog expects frame {m}. Nothing was logged. Set confirm_gap to log frame {n} anyway."`
     A roll with any non-integer frame number skips this check.
  5. The roll's camera has a fixed lens and `lens_id` names a different lens →
     `"This camera has a fixed lens; a shot on it cannot use another lens."`
  6. Lens = `lens_id`, else `default_lens_for_roll`. Date = `date`, else `today_string()`.
  7. Delegate to `create_shot`.
- `default_lens_for_roll` mirrors the frontend cascade in
  `frontend/src/routes/(app)/rolls/[id]/+page.svelte` (search for the shot lens default). REST
  `POST /api/shots` does not call it.
- Produces, in `src/mcp/normalize.rs`: `pub(crate) fn bare_aperture(&str) -> String` (strips a
  leading `f/` or `f`, any case) and `pub(crate) fn bare_shutter(&str) -> String` (strips a
  trailing `s` or `sec`, and surrounding spaces).
- Tool `log_shot`, input:

```rust
#[derive(Deserialize, JsonSchema)] #[serde(deny_unknown_fields)]
pub struct LogShotArgs {
    /// The roll's label. Give this or `camera`, not both.
    pub roll: Option<String>,
    /// A camera name. Works only when exactly one roll in the shooting phase is loaded in it.
    pub camera: Option<String>,
    /// The number the frame counter shows after the shot, as the owner said it. Do not subtract one.
    pub counter_reading: Option<i32>,
    #[serde(default)] pub confirm_gap: bool,
    pub lens: Option<String>,
    pub aperture: Option<String>,
    pub shutter_speed: Option<String>,
    pub date: Option<String>,
    pub time: Option<String>,
    pub location: Option<String>,
    pub notes: Option<String>,
}
```

Roll selection errors (tool-level, nothing written): both or neither of `roll`/`camera` →
`"Give roll or camera, not both."` / `"Give a roll or a camera."`; camera with no
shooting-phase roll → `"No roll in the shooting phase is loaded in {camera}."`; with several →
`"{camera} has more than one roll in the shooting phase: a, b. Say which."` A shooting-phase
roll is one with `group_key == 0`.
Reply: roll label, `frame`, `date: Day`, lens label, `badge`.

- [ ] **Step 1: Write failing core tests** in `core/tests/log_shot.rs`:

```rust
// counter_23_logs_frame_22_when_21_frames_exist
// counter_23_is_refused_when_the_catalog_expects_21: 20 frames logged → Validation with
//   "The counter implies frame 22, but the catalog expects frame 21." and shot count unchanged
// confirm_gap_logs_the_frame_anyway
// a_frame_already_logged_is_refused_even_with_confirm_gap            (Review Focus 1)
// non_integer_frames_skip_the_gap_check_but_not_the_duplicate_check: frames "1","2","2A";
//   counter 9 → logs "8"; counter 3 → refused as duplicate of "2"      (Review Focus 2)
// an_omitted_reading_takes_the_next_expected_frame
// counter_zero_is_refused
// an_omitted_date_is_today: date == today_string()
// an_omitted_lens_takes_the_last_used_lens_on_the_roll
// with_no_shots_the_roll_default_lens_is_used_then_the_camera_default
// a_fixed_lens_camera_uses_its_lens_and_refuses_another
```

- [ ] **Step 2:** Run `cargo test -p kammerz-core --test log_shot`. Expected: FAIL to compile.
- [ ] **Step 3:** Implement the core functions. Run the tests. Expected: PASS.
- [ ] **Step 4: Write failing tool tests** in `tests/mcp.rs` (add `log_shot` to `EXPECTED_TOOLS`):

```rust
// log_shot_by_camera_finds_the_one_loaded_roll
// log_shot_by_camera_with_no_loaded_roll_writes_nothing       (Review Focus 5)
// log_shot_by_camera_with_two_loaded_rolls_lists_both         (Review Focus 5)
// log_shot_strips_f_slash_and_trailing_s: "f/2.8", "1/125s" → stored "2.8", "1/125"
// log_shot_rejects_an_unknown_argument: {"frame_number": 5} → error
// log_shot_reply_carries_the_date_with_its_weekday_and_the_badge
// unit, normalize.rs: bare_aperture("F2.8") == "2.8"; bare_shutter("4 sec") == "4"
```

- [ ] **Step 5:** Implement the tool. Run `cargo test -p kammerz --test mcp`. Expected: PASS.
- [ ] **Step 6:** Commit: `feat(mcp): log a shot from a frame counter reading`.

### Task 10: Roll lifecycle tools

**Files:**

- Create: `src/mcp/handler/rolls.rs`
- Modify: `core/src/services/roll_service.rs`, `src/mcp/schemas.rs`
- Test: `core/tests/rolls.rs`, `tests/mcp.rs`

**Interfaces:**

- Produces, in core:

```rust
#[derive(Debug, Clone, Copy)]
pub enum LifecycleDate { Finished, ScanStarted, Scanned, PostProcessingStarted, PostProcessed, Archived }
#[derive(Debug, PartialEq)]
pub enum SetOutcome { Written, AlreadySet }

impl RollService {
    /// Records one lifecycle date. The same date again is `AlreadySet` and writes nothing.
    /// A different date already on the roll is a Validation error that names it.
    pub async fn set_lifecycle_date(
        db: &DatabaseConnection, roll_id: i32, which: LifecycleDate, date: &str,
        archive_location: Option<String>,
    ) -> DomainResult<SetOutcome>;
}
```

Refusal text: `"Roll {label} already has {field} {date}. Change it in the app."`, where
`{field}` is `finished`, `scan started`, `scanned`, `post-processing started`,
`post-processed` or `archived`. `Archived` on a roll with `archive_na` →
`"Roll {label} is marked as not being archived. Change that in the app."`
`archive_location` is written only with `Archived`, and only when the roll has none.
The write goes through `update_roll`.

- Tools (add all to `EXPECTED_TOOLS`); every reply carries the roll label, the `Day` written,
  whether it was already set, and the resulting `badge`:

| Tool                     | Arguments                                                                                                                                                            |
| ------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `load_roll`              | `camera: String`, `film_stock: String`, `lens: Option<String>`, `date: Option<String>`, `label: Option<String>`, `frame_count: Option<i32>`, `notes: Option<String>` |
| `finish_roll`            | `roll: String`, `date: Option<String>`                                                                                                                               |
| `record_scan`            | `roll: String`, `event: Event`, `date: Option<String>`                                                                                                               |
| `record_post_processing` | `roll: String`, `event: Event`, `date: Option<String>`                                                                                                               |
| `archive_roll`           | `roll: String`, `date: Option<String>`, `location: Option<String>`                                                                                                   |

`Event` is `#[serde(rename_all = "snake_case")] enum Event { Started, Completed }` and is
required. `load_roll` calls `create_roll` with the label from `RollService::suggest_id` when
none is given, and `frame_count` from the film stock's `exposure_count` when that is greater
than 1 and none is given. A fixed-lens camera ignores no input silently: naming another lens is
the Task 9 fixed-lens error.

- [ ] **Step 1: Write failing core tests** in `core/tests/rolls.rs`:

```rust
// set_finished_writes_the_date_and_moves_the_phase: group_key 0 → 1
// the_same_date_again_is_already_set_and_does_not_touch_updated_at
// a_different_date_is_refused_and_names_the_existing_one:
//   "Roll 2026-014 already has finished 2026-12-01. Change it in the app."
// archiving_a_roll_marked_na_is_refused
// archived_writes_the_location_only_when_none_is_set
// an_invalid_date_is_a_validation_error: "tomorrow"
```

- [ ] **Step 2:** Run `cargo test -p kammerz-core --test rolls`. Expected: FAIL to compile.
- [ ] **Step 3:** Implement `set_lifecycle_date`. Run. Expected: PASS.
- [ ] **Step 4: Write failing tool tests** in `tests/mcp.rs`:

```rust
// load_roll_suggests_a_label_and_fills_frame_count_from_the_film_stock
// load_roll_with_an_ambiguous_camera_creates_nothing
// finish_roll_defaults_to_today_and_reports_the_new_badge
// record_scan_requires_an_event: omitted → error, nothing written
// record_scan_started_then_completed_sets_both_columns
// archive_roll_reports_done_in_the_badge_fields: done == true
```

- [ ] **Step 5:** Implement the tools. Run `cargo test -p kammerz --test mcp`. Expected: PASS.
- [ ] **Step 6:** Commit: `feat(mcp): add the roll lifecycle tools`.

### Task 11: Lab tools

**Files:**

- Create: `src/mcp/handler/lab.rs`
- Modify: `core/src/services/development_service.rs`, `core/src/inputs/lab_dev.rs`,
  `src/mcp/schemas.rs`
- Test: `core/tests/lab_dev.rs`, `tests/mcp.rs`

**Interfaces:**

- Produces, in core:

```rust
#[derive(Debug, Default)]
pub struct DropOff { pub roll_id: i32, pub lab_id: i32, pub date_dropped_off: String, pub date_expected: Option<String> }
#[derive(Debug, Default)]
pub struct LabReturn { pub date_received: String, pub cost: Option<f64>, pub date_negatives_picked_up: Option<String> }

impl DevelopmentService {
    /// Creates the roll's lab development record. Refuses a roll that already has one,
    /// or that has a self development record.
    pub async fn drop_off(db: &DatabaseConnection, input: DropOff) -> DomainResult<i32>;
    /// Records the lab's return on the roll's lab development record.
    pub async fn record_return(db: &DatabaseConnection, roll_id: i32, input: LabReturn) -> DomainResult<SetOutcome>;
}
```

`drop_off` on a roll with a lab record → `"This roll already has a lab development record."`
It delegates to `add_lab_dev`. `record_return` with no lab record →
`"This roll has no lab development record. Record the drop-off first."`; a different
`date_received` already set → `"This roll was already received from the lab on {date}. Change it in the app."`;
`cost` and the pickup date follow the same set-once rule. It delegates to `edit_lab_dev`.

- Tools (add to `EXPECTED_TOOLS`):

| Tool                | Arguments                                                                                          |
| ------------------- | -------------------------------------------------------------------------------------------------- |
| `drop_off_at_lab`   | `roll: String`, `lab: String`, `date: Option<String>`, `expected_ready: Option<String>`            |
| `record_lab_return` | `roll: String`, `date: Option<String>`, `cost: Option<f64>`, `negatives_picked_up: Option<String>` |

Replies carry the roll label, lab name, each `Day` written, and the `badge`.

- [ ] **Step 1: Write failing core tests:**

```rust
// drop_off_creates_the_record_with_the_expected_date
// drop_off_twice_is_refused
// drop_off_on_a_roll_with_a_self_dev_is_refused
// record_return_without_a_drop_off_is_refused
// record_return_completes_development: group_key == 2
// record_return_with_a_different_date_is_refused; with the same date is AlreadySet
```

- [ ] **Step 2:** Run `cargo test -p kammerz-core --test lab_dev`. Expected: FAIL to compile.
- [ ] **Step 3:** Implement. Run. Expected: PASS.
- [ ] **Step 4: Write failing tool tests:**

```rust
// drop_off_at_lab_moves_the_badge_to_developing:
//   roll finished; call with lab "horn photo", expected_ready "2026-12-28" →
//   reply badge "Developing"; lab record has date_expected "2026-12-28"
// drop_off_at_lab_with_an_unknown_lab_lists_the_labs_and_writes_nothing
// record_lab_return_moves_the_badge_to_to_scan
```

Take the two badge strings from `core/src/activity.rs`'s tests if they differ from these.

- [ ] **Step 5:** Implement the tools. Run `cargo test -p kammerz --test mcp`. Expected: PASS.
- [ ] **Step 6:** Commit: `feat(mcp): record lab drop-off and return`.

### Task 12: `update_shot`

**Files:**

- Modify: `src/mcp/handler/shots.rs`, `src/mcp/schemas.rs`
- Test: `tests/mcp.rs`

**Interfaces:**

- Consumes `ShotService::update_shot`, `ShotService::list_for_roll`, `resolve::*`,
  `normalize::*`.
- Tool `update_shot` (add to `EXPECTED_TOOLS`): `roll: String`, `frame: String` (the shot's
  current frame number), then optional `new_frame`, `lens`, `aperture`, `shutter_speed`, `date`,
  `time`, `location`, `notes`. A given field replaces the stored value; an omitted field is left
  alone; no field can be cleared. No shot with that frame →
  `"Roll {label} has no frame {frame}."` `new_frame` equal to another shot's frame →
  `"Frame {n} is already logged on this roll."` A fixed-lens camera refuses a different lens.
  At least one field must be given → `"Nothing to change."`

- [ ] **Step 1: Write failing tests:**

```rust
// update_shot_changes_only_the_given_fields
// update_shot_unknown_frame_writes_nothing
// update_shot_new_frame_collision_is_refused
// update_shot_with_no_fields_is_refused
```

- [ ] **Step 2:** Run `cargo test -p kammerz --test mcp update_shot`. Expected: FAIL.
- [ ] **Step 3:** Implement. Run. Expected: PASS.
- [ ] **Step 4:** Commit: `feat(mcp): correct a logged shot`.

### Task 13: Instructions, documentation and the release gate

**Files:**

- Modify: `src/mcp/handler/mod.rs` (`INSTRUCTIONS`), `.claude/rules/architecture.md`,
  `.claude/rules/backend-patterns.md`, `.claude/rules/commands.md`, `docs/adr/README.md`,
  `README.md`
- Create: `docs/adr/0014-mcp-endpoint-and-core-crate.md`, `docs/claude-desktop/README.md`
- Delete: `docs/superpowers/specs/2026-12-21-mcp-endpoint-design.md`,
  `docs/superpowers/plans/2026-12-21-mcp-endpoint.md` (retired once the ADR holds the decision)
- Test: `tests/mcp.rs`

- [ ] **Step 1: Write a failing test** `instructions_name_every_tool`: each entry of
      `EXPECTED_TOOLS` appears in the `instructions` string of the `initialize` result.
- [ ] **Step 2:** Write `INSTRUCTIONS`. It must say: call `get_overview` before a write to find
      the roll; never guess a roll, camera, lens or lab, and ask the owner when a tool lists
      candidates; pass `counter_reading` as spoken and never subtract one; convert relative dates to
      `YYYY-MM-DD` using `today` from `get_overview`; a refusal means nothing was written; read back
      what a write reply says was recorded; deletes, date corrections, self-development and gear
      changes happen in the app.
- [ ] **Step 3:** Run `cargo test -p kammerz --test mcp`. Expected: PASS.
- [ ] **Step 4:** Write ADR-0014 (the endpoint, the env-configured single token and why `/mcp`
      is absent without it, the three conditions that keep a web page from driving it, the core
      crate boundary, alternatives from the spec's Approaches). Write
      `docs/claude-desktop/README.md` with the `mcp-remote` config
      (`bunx mcp-remote http://kammerz.local/mcp --header Authorization:${KAMMERZ_BEARER} --transport http-only --allow-http`),
      the `KAMMERZ_MCP_ALLOWED_HOSTS=kammerz.local` note, a `curl` probe for 401/403, and a
      first-conversation checklist built from the spec's two target sentences.
- [ ] **Step 5:** Update the rule files: the `src/mcp/` layout, "a tool is arguments → a core call
      → a view", the checklist for adding a tool (schema struct, `#[tool_router]` block,
      `INSTRUCTIONS`, `EXPECTED_TOOLS`), the `mcp-token` command, and "tests send `Host: localhost`".
- [ ] **Step 6:** Run `just ci`. Expected: PASS.
- [ ] **Step 7:** Verify against a real binary: build, run on an alternate port with a throwaway
      DB and a generated token (`PORT=3199 DATABASE_URL=sqlite:/tmp/v.db?mode=rwc
  KAMMERZ_MCP_TOKEN_HASH=… target/release/kammerz`), then `curl` `tools/list` with and without
      the header. Expected: the tool list, and a 401.
- [ ] **Step 8:** Commit: `docs(mcp): add ADR-0014 and the Claude Desktop guide`.

After PR D merges, the deploy needs two manual steps on the box that `just deploy` does not do:
add `KAMMERZ_MCP_TOKEN_HASH` and `KAMMERZ_MCP_ALLOWED_HOSTS=kammerz.local` to
`/opt/kammerz/.env`, then restart the service.
