# MCP endpoint and `kammerz-core` crate: design

- **Date:** 2026-12-21
- **Status:** Draft, awaiting approval

## Intent

The owner wants to log film activity by talking to Claude Desktop instead of clicking through the
app. Two sentences define the target:

- "I just dropped off a roll of film at Horn Photo. They expect negatives to be ready in a week."
- "I just took a shot on camera X with lens Y. The frame counter shows 23 now. Log it."

Claude should find the right roll, record the fact, and say what it recorded. The catalog stays
the single source of truth, and the web app keeps working exactly as it does today.

## Goals

- Kammerz serves an MCP endpoint that Claude Desktop can reach wherever Kammerz runs (the DietPi
  box today, any other computer later).
- A conversation can load a roll, log shots, finish a roll, record a lab drop-off and return, and
  record scanning, post-processing and archiving.
- The web API and the MCP tools enforce the same rules because they call the same code.
- Domain code lives in a crate that cannot depend on axum or rmcp.

## Non-goals

- **Auditing and cross-referencing** ("is everything logged properly?", Apple Photos). This is
  deferred. Photos access belongs to Claude Desktop, never to Kammerz. The read tools return
  enough detail (dates, frame numbers, gear names) that an audit can be added later without
  reshaping them.
- **Self-development records.** Stages and chemistry stay in the app for now.
- **Gear and catalog management.** Creating or editing cameras, lenses, film stocks and labs
  stays in the app.
- **The Claude phone app.** It needs a public HTTPS endpoint, and Kammerz is LAN/VPN only.
- **Note import.** The existing `/api/import` flow is untouched.

## Anti-goals

- A tool must never write when it had to guess. An ambiguous name or an unexpected frame number
  produces a refusal that lists the candidates.
- No deletes over MCP, and no clearing of a lifecycle date. Backward moves stay in the app behind
  its confirm dialog.
- The REST API's behavior must not change during the extraction. The existing `tests/` suite is
  the safety net and stays green without edits to its assertions.

## Constraints

- The pool has a single SQLite connection, so tools must stay short and never hold it across a
  slow operation.
- The deployed app is plain HTTP behind Caddy at `http://kammerz.local`.
- Workspace MSRV is Rust 1.85. The builder must confirm the chosen `rmcp` version builds on it,
  and raise the MSRV only if no suitable version does.
- A roll's lifecycle is derived from dates and records (ADR-0013). Tools record facts and never
  set a status.

## Approaches

1. **`/mcp` in the axum binary, with a new `kammerz-core` crate (chosen).** Services, validation
   and the lifecycle derivation move into `core/`. REST handlers and MCP tools are both thin
   callers. The compiler keeps axum and rmcp out of the domain code. The cost is a refactor
   before the first tool.
2. **`/mcp` in the axum binary with no new crate**, as chorez does. The diff is smaller, but the
   boundary between domain and transport is only a convention.
3. **A stdio binary on the Mac that calls the REST API.** It needs no refactor, but it is a
   second artifact to install and it shares HTTP instead of code.

The owner chose the first: it runs wherever Kammerz runs and matches the shared-crate layering of
glovebox and financier, with the in-process endpoint of chorez and fewd.

## Design

### Phase 1: extract `kammerz-core`

The workspace gains a fourth member, `core/` (package `kammerz-core`), beside `entity/` and
`migration/`. It depends on `entity`, `sea-orm`, `serde` and `chrono`, and never on axum, rmcp,
tower or reqwest.

**What moves into core:** `activity.rs`, `patch.rs`, `validate.rs` and `services/`. The root crate
re-exports nothing from them; callers name `kammerz_core::…` directly.

`import_service.rs` is split, because it holds the Anthropic HTTP client and core must not depend
on reqwest. The parsed types and the step that applies a parsed roll go to core. The HTTP call
stays in the root crate.

**Errors.** Core defines `DomainError` with the variants the rules need (validation, not found,
conflict/unprocessable, database). `validate.rs` and the services return it. The root crate keeps
`AppError` and gains `From<DomainError> for AppError`, which preserves today's HTTP status codes
and `{error: {code, message}}` bodies. `friendly_err` and its `Op`-aware variants move into core,
because the sentence a constraint failure produces is a domain message that MCP shows too.

**Rules move down.** Today validation, multi-step transactions and request shapes sit in the route
handlers. For each domain the MCP tools touch, the handler's rules move into a core function that
takes a plain input struct and returns a domain result:

- rolls: create, update (including lifecycle dates)
- shots: create, update (including the lens junction rows)
- lab development: create, update

The lens default cascade (fixed lens, then last-used lens on the roll, then the roll's default,
then the camera's default) exists only in the frontend today. Core gains it as a separate
function that `log_shot` calls to fill an omitted lens. `POST /api/shots` does not call it, so an
omitted lens or date in a REST request stays empty.

After the move, a REST handler is extractors → a serde DTO converted into the core input → one
core call → `Json`. The remaining domains (cameras, lenses, film stocks, labs, self-development,
import, settings) move into core as files, but pushing their handler rules down is follow-up work
that does not block Phase 2.

Phase 1 ships as its own PRs before any MCP code: first the mechanical move with `DomainError`,
then one PR per domain for the rule push-down. Each must pass `just ci` with the REST tests
unchanged. New service-level tests in `core/` cover the rules that moved.

### Phase 2: the `/mcp` endpoint

**Transport.** `src/mcp/` in the root crate, using `rmcp` with the streamable HTTP server
transport, configured as chorez does: no sessions, plain JSON responses, and the `Host` allowlist
left on. `KAMMERZ_MCP_ALLOWED_HOSTS` adds names (such as `kammerz.local`) to rmcp's loopback
defaults. The router is nested at `/mcp` outside the session layer, so it never reads or sets a
cookie.

**Auth.** One bearer token, because Kammerz has one user and no users table.

- `kammerz mcp-token` generates 32 random bytes, prints the token once, and prints the
  `KAMMERZ_MCP_TOKEN_HASH=<hash>` line to put in `.env`. The hash is the SHA-256 digest of the
  token in hex. The token has 256 bits of entropy, so a slow password hash adds nothing, and a
  cheap digest means an unauthenticated request cannot make the server do expensive work.
- `AppConfig` reads `KAMMERZ_MCP_TOKEN_HASH`. When it is unset, `/mcp` is not mounted at all and
  answers 404. The endpoint is never open, even when the web app runs in LAN-trust mode.
- The token is accepted only in the `Authorization: Bearer` header. The server keeps having no
  CORS layer.
- Revoking means replacing the hash in `.env` and restarting.

**Claude Desktop connection.** Through `mcp-remote` with `--transport http-only --allow-http` and
the bearer header, as chorez documents. `docs/claude-desktop/README.md` carries the config
snippet and a first-conversation checklist.

**Tool conventions.**

- A tool is arguments → a `kammerz_core` call → a view. No query and no rule lives in
  `src/mcp/`.
- Tools name things the way the owner does: a roll by its `roll_id` label, a camera, lens, film
  stock or lab by name. `src/mcp/resolve.rs` matches names against lists a service returned,
  using the same display names as the app (`brand + model`, with the serial or copy suffix for
  duplicates). No match or several matches is an error that lists the candidates.
- Dates are `YYYY-MM-DD`. Claude converts "in a week" to a date. A write tool whose date is
  omitted uses the server's local today, and that includes `log_shot`: a conversation reports
  what just happened, so it does not inherit the previous shot's date as the app's dialog does.
  Every reply states the dates it wrote, with weekdays.
- A write tool never replaces a value that is already set to something different. `finish_roll`
  on a finished roll, `record_lab_return` on a returned roll, and `archive_roll` on a roll marked
  archive N/A all refuse and report the existing value. Correcting a roll-level date happens in
  the app. Repeating a call with the same value succeeds without writing.
- Aperture and shutter speed are accepted and stored bare (`2.8`, `1/125`). A value with an `f/`
  prefix or a trailing `s` is normalized before the core call.
- Input structs use `#[serde(deny_unknown_fields)]`.
- Every write reply returns the roll's resulting `badge` so Claude can confirm the new state.

**Tools in the first version.**

Reads:

- `get_overview`: every roll that is not done, with label, camera, film stock, default lens,
  phase badge, shot count, last frame number and key dates. This is how Claude finds "the
  appropriate roll".
- `get_roll`: one roll with its shots and development record.
- `list_cameras`, `list_lenses`, `list_film_stocks`, `list_labs`: names for resolution.
- `search`: the existing catalog search.

Writes:

- `load_roll`: create a roll from a camera, a film stock, an optional lens and a load date. The
  label comes from the existing suggest-id logic unless one is given.
- `log_shot`: add a shot to a roll, named by label or by camera. Naming a camera works only when
  exactly one roll in the shooting phase is loaded in it. An omitted lens follows the lens
  default cascade, an omitted date is today, and an omitted counter reading means the next
  expected frame. A fixed-lens camera's lens cannot be overridden.
- `update_shot`: correct a logged shot's fields.
- `finish_roll`: set `date_finished`.
- `drop_off_at_lab`: create the lab development record with the lab, the drop-off date and an
  optional expected-ready date. It refuses when the roll already has a lab or self-development
  record.
- `record_lab_return`: set `date_received`, and optionally cost and the negatives pickup date.
- `record_scan` and `record_post_processing`: each takes a required `event` of `started` or
  `completed` and a date, and sets the matching column. "I'm scanning roll X" and "I scanned
  roll X" are different writes, so the tool never infers which one was meant.
- `archive_roll`: set `date_archived` and the archive location.

**Frame counter check.** `log_shot` takes an optional `counter_reading`: the number the camera's
frame counter shows after the shot is taken and the film is wound. The shot's frame number is
that reading minus one, so "the counter shows 23 now" logs frame 22. The tool has no argument for
the frame number itself; when `counter_reading` is omitted, the shot gets the next expected
frame.

When the roll's frame numbers are plain integers and the frame derived from the reading is not
the next expected one, the tool writes nothing and reports the gap ("the counter implies frame
22, but the catalog expects frame 21"). A `confirm_gap: true` argument logs it anyway, so the
owner can decide to leave missed frames unlogged. The server instructions tell Claude to pass the
counter number as spoken and never to subtract one itself.

**Expected-ready date.** `development_lab` has no field for when the lab expects to be done. A
migration adds a nullable `date_expected` column. The REST DTOs and TypeScript type carry it, the
lab development dialog gets a date input for it, and the roll page's Development row shows it
while the roll waits at the lab. It does not affect the lifecycle derivation.

**Server instructions.** `INSTRUCTIONS` in `src/mcp/handler/mod.rs` describes the tools and the
rules above: read before writing, never guess a roll, read back what was written.

**Tests.** `tests/mcp.rs` drives the router in process with `Host: localhost` and a test token. It
asserts the tool list against an `EXPECTED_TOOLS` constant, the 401 and 403 paths, the 404 when no
hash is configured, name resolution refusals, the counter-to-frame conversion, the frame gap refusal, and that a drop-off moves the
roll's badge.

### Documentation

- A new ADR records the endpoint, the single env-configured bearer token, and the core crate
  boundary. This spec is retired once the feature ships.
- `.claude/rules/architecture.md` and `backend-patterns.md` describe the core crate and the
  "adding a tool touches…" checklist.
- `deploy/.env.example` documents `KAMMERZ_MCP_TOKEN_HASH` and `KAMMERZ_MCP_ALLOWED_HOSTS`.

## Calls made by the designer, not the owner

- The token hash lives in an env var, mirroring `KAMMERZ_PASSWORD_HASH`, not in the database.
- `/mcp` is absent when no token is configured.
- `date_expected` is a real column shown in the app, not a line in the record's notes.
- The frame gap refusal has a `confirm_gap` override.
- `update_shot` is in the first version; self-development and gear management are not.
- An omitted date means the server's local today, for `log_shot` too.
- Write tools refuse to replace a value that is already set.
- `record_scan` and `record_post_processing` take a required `started`/`completed` event.
- The lens default cascade is an MCP-only core function, so REST behavior does not change.
- `import_service.rs` is split so that reqwest stays out of core.
- Rule push-down covers rolls, shots and lab development first; other domains follow later.

## Left to the builder

- The `rmcp` version, and whether it builds on Rust 1.85.
- The exact `DomainError` variants and the shape of each core input struct.
- How the PRs of Phase 1 are sliced beyond the order given above.
- View struct shapes for tool replies.
- Whether `friendly_err` needs splitting between a core message and an HTTP status mapping.
