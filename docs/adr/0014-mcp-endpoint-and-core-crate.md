# ADR-0014: MCP endpoint behind a single bearer token, over a transport-free core crate

- **Status:** Accepted
- **Date:** 2026-12-21
- **Related:** [ADR-0002](0002-axum-sveltekit-spa-architecture.md) (the single binary this
  endpoint lives in); [ADR-0013](0013-activity-based-roll-lifecycle.md) (the derived lifecycle the
  tools record facts into); [Claude Desktop setup](../claude-desktop/README.md)

## Context

The owner wants to log film activity by talking to Claude Desktop: "I just dropped off a roll at
Horn Photo, they expect it back in a week", or "I just took a shot on camera X with lens Y, the
counter shows 23, log it." Claude has to find the right roll, record the fact, and say what it
recorded, while the web app keeps working as it does.

Two things stood in the way. The rules that decide what a write means (validation, multi-step
transactions, the lens default cascade) lived in the axum route handlers, so a second transport
would have copied them. And an endpoint that can write to the catalog needs authentication that
suits a program, on a server that has one user, no users table and a login cookie that a browser
attaches on its own.

## Decision

### The endpoint

`/mcp` is a streamable-HTTP MCP endpoint in the root binary, built on `rmcp`. It runs without
sessions and answers in plain JSON, so a server restart strands no client. It exposes 17 tools:
reads for the overview, a roll, the gear lists, labs and search; writes for loading a roll, logging
and correcting a shot, finishing a roll, the lab drop-off and return, scanning, post-processing and
archiving.

### One bearer token, configured in the environment

Kammerz has one user, so it has one token. `kammerz mcp-token` generates 32 random bytes, prints
them once as 43 unpadded base64url characters, and prints a
`KAMMERZ_MCP_TOKEN_HASH=<64 hex characters>` line for the server's environment file. The server
stores only the SHA-256 digest of the token and compares digests in constant time, after a length
and alphabet check that costs no hashing.

A fast digest is right here where the login password uses argon2. The password is chosen by a
person and can be guessed, so it needs a deliberately slow hash. The token is 256 bits of random
data and cannot be guessed, so a slow hash adds nothing against an attacker. A slow check before
authentication would also let an unauthenticated caller make the server burn CPU with every
request. The cheap check refuses a bad token almost for free.

When `KAMMERZ_MCP_TOKEN_HASH` is unset, `/mcp` is not mounted and answers 404. The endpoint is never
open, even when the web app runs in LAN-trust mode. `KAMMERZ_MCP_ALLOWED_HOSTS` adds names such as
`kammerz.local` to the loopback names rmcp accepts in the `Host` header. Revoking the token means
replacing the hash and restarting.

### What keeps a web page from driving `/mcp`

The owner's browser reaches the same server, so a hostile page could try to send requests to it.
Three conditions together prevent that:

1. The token is accepted only in the `Authorization` header, never in a cookie, so a browser
   attaches nothing to a request on its own.
2. No CORS layer exists on `/mcp`, so a page cannot read a response or send the custom header a
   cross-origin request would need.
3. The `Host` allowlist stays on, so a request that reaches the server through a rebound DNS name is
   refused with 403.

The token check answers 401 before the `Host` check runs, so an unauthenticated caller learns
nothing from the allowlist. A request that declares a body over 1 MiB is refused. `/mcp` is mounted after every
application layer, so the session, compression and panic layers do not wrap it, and it never reads
or sets a cookie.

### Tools record facts and refuse to guess

- Tools take names, not ids: a roll by its label, a camera, lens, film stock or lab by the name the
  owner says. Any unknown or ambiguous name is a refusal that lists the candidates, and nothing is
  written.
- A write tool records a fact and never replaces a stored value that differs. Repeating `finish_roll`,
  `record_lab_return`, `record_scan`, `record_post_processing` or `archive_roll` with the stored value
  succeeds and reports `already_set`; `drop_off_at_lab` refuses a repeat, and `load_roll` creates a
  new roll on every call. `update_shot` is the one tool that
  replaces values, and it is annotated destructive so a client can ask for confirmation.
- No tool deletes anything or clears a lifecycle date. Those stay in the app behind its confirm
  dialog.
- `log_shot` takes the counter reading as the owner said it, and the frame is the reading minus
  one. It always refuses a frame that is already logged, and when a counter reading implies a frame
  other than the next expected one, whether a skipped-ahead frame or an earlier unlogged one, it
  refuses and names both frames unless `confirm_gap` is set. The check applies only to rolls whose
  logged frames are all plain integers.
- An omitted date is the server's local today. Aperture and shutter speed are stored bare.
- A lab development record has a nullable `date_expected` column, the date the lab promised the
  negatives. The lifecycle derivation ignores it.
- The lens default cascade (the camera's fixed lens, else the roll's last-used lens, else the
  roll's default, else the camera's default) and the today default for a shot's date belong to the
  MCP path, `log_shot`. The REST shot-create route keeps its behavior and stores an omitted lens or
  date as empty.
- `record_scan` and `record_post_processing` require an explicit `event`, `started` or `completed`.
- Frame numbers compare as integers when both are integers, so `05` and `5` are the same frame.
- A negatives pickup date on a record marked as not collecting negatives is refused.
- A name matches by label token. The label is split on characters that are not letters or digits
  (a decimal number such as `2.8` is one token), and each word of the query must equal one of those
  tokens or be a prefix of one, so `35mm` does not match `Nikkor 135mm` and `horn` does not match
  `Thornton Photo`. A word ending in a digit never matches a longer number: `50` matches `50mm` but
  not `500mm`, and `f/2` does not match `f/2.8`. A label equal to the query wins outright, and
  exactly one match is required.
- A film stock's label is the one the app's roll form shows, `Kodak Portra 400 (135, ISO 400)`.
  The catalog holds the same stock in several formats, and the format is the only thing that tells
  them apart. A speed is matched only when written `ISO n`, so a bare `120` names a format and
  never a stock whose speed is 120.
- Several labels equal to the name asked for are reported as an ambiguity; the looser word matching
  runs only when no label equals it.
- A name's words match the name alone. `copy 2`, `s/n 1234` and `sold` in a query must equal the
  label's `(Copy N)`, `(S/N x)` or `(sold)` suffix, so `Nikon F 3` never selects `Nikon F (Copy 3)`.
- An owned lens has the label the app's lens dropdowns give it. A sold lens is labeled `(sold)` and
  numbered apart, so it never takes a copy number from an owned lens.
- `load_roll` refuses a label that an existing roll has when case and surrounding whitespace are
  ignored, because a roll is looked up that way.
- A fixed-lens camera that records no lens refuses any named lens.
- With no token configured, `/mcp` and the paths under it answer 404 ahead of the app's page
  fallback.
- `archive_roll` refuses a location that differs from the stored one, and with the stored date
  again it records a first location.
- A tool that records a dated fact refuses a blank date, the pickup date of `record_lab_return`
  included.
- `update_shot` refuses to change the lens of a shot that has more than one, because it names a
  single lens and would drop the others.
- `log_shot` by camera picks the camera's one roll in the shooting phase, including a roll with no
  load date and no shots. A roll assigned to a camera is taken as loaded in it.
- The last-used lens is the lens of the highest frame, as in the app's shot dialog, not the lens of
  the shot logged most recently. When that frame has no lens, the roll's default is used.
- Only `load_roll` checks a new label against existing ones ignoring case. The web app can still
  store two labels that differ only in case, and the tools then refuse both until one is renamed.
- A write tool whose read-back fails after the write replies `saved: true` with a note, not an
  error, because an error would invite a retry of a write that already happened. `load_roll` and
  `log_shot` keep the rest of their reply and add the note.
- An entry such as `21-24` counts as every frame in the range: `log_shot` and `update_shot` refuse
  a frame inside it, and `log_shot` continues after it.
- Cameras and lenses are grouped for `(Copy N)` by exact spelling, as in the app. Two labels that
  differ only in case stay unsuffixed, and the tools refuse both until one is renamed.
- A phone app is a non-goal, because it would need a public HTTPS endpoint.
- The tools that check and then write rely on schema uniqueness for the races that would create a
  row (a roll's frame number, one lab record per roll, the roll label) and on the catalog having a
  single writer for every other race.
- Auditing the catalog against a photo library, self-development records and gear management are
  out of scope.

### The core crate boundary

The domain rules live in a new workspace member, `kammerz-core` (`core/`). Services, validation,
the lifecycle derivation, the friendly constraint messages and the lens default cascade are there.
A REST handler and an MCP tool are both thin: arguments, one core call, a view. No query and no
business rule lives in `src/mcp/`.

Core never depends on axum, rmcp, tower, tower-http, http or reqwest. `just ci-backend` fails when
`cargo tree` lists one of them among core's direct dependencies, so the boundary is enforced by the
build and not by convention.

The workspace MSRV is Rust 1.88, because `rmcp` 3.x requires it.

## Consequences

- The web API and the MCP tools enforce the same rules, because they call the same code. A rule
  added to core reaches both.
- The REST API's behavior is unchanged. The integration tests under `tests/` are the safety net.
- Adding a tool touches four places: its input struct in `src/mcp/schemas.rs`, a `#[tool_router]`
  block in `src/mcp/handler/`, the `INSTRUCTIONS` text, and `EXPECTED_TOOLS` in `tests/mcp.rs`. A
  test fails when `INSTRUCTIONS` omits a tool.
- A deploy that should serve `/mcp` needs `KAMMERZ_MCP_TOKEN_HASH` and
  `KAMMERZ_MCP_ALLOWED_HOSTS=kammerz.local` in the server's environment file, which
  `just deploy` does not edit.
- One token means one trust level: anyone holding it can use every tool. The owner is the only
  user, so no finer grain is needed.
- Correcting a roll-level date, deleting and clearing stay in the app, which keeps every
  destructive path behind a confirm dialog.

## Alternatives considered

- **`/mcp` in the binary with no new crate.** The diff is smaller, but the line between domain and
  transport would be a convention that a later change could cross unnoticed. The compiler now
  enforces it.
- **A stdio binary on the Mac that calls the REST API.** It needs no refactor, but it is a second
  artifact to install, it shares HTTP instead of code, and it cannot run on whichever machine
  Kammerz moves to.
- **The login session cookie for `/mcp`.** A browser attaches the cookie on its own, so a hostile
  page could drive the endpoint, and a program has no good way to log in with a password.
- **An argon2-hashed token.** The slow hash protects a guessable secret, and this one is not
  guessable. It would also let an unauthenticated request cost the server real CPU.
- **The token hash stored in the database.** It would need a table and a management screen for a
  single value, where the environment variable mirrors `KAMMERZ_PASSWORD_HASH`.
- **Leaving `/mcp` open when no token is configured**, as the web app does without a password. An
  endpoint that writes should never be open by accident, so it is absent instead.
