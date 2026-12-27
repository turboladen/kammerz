# Using Kammerz with Claude Desktop

Kammerz serves an MCP endpoint at `/mcp`. Through it Claude Desktop can read the catalog and record
what happens to a roll: load it, log shots, finish it, drop it off at a lab and record the return,
and record scanning, post-processing and archiving. Deleting, correcting a roll's dates,
self-development, and gear and lab changes stay in the app. The reasoning is in
[ADR-0014](../adr/0014-mcp-endpoint-and-core-crate.md).

The examples use `kammerz.local`, the name the deployed app answers to. Replace it with the host
your Kammerz runs on.

## Set up the server

1. On the server, generate the token:

   ```bash
   /opt/kammerz/kammerz mcp-token
   ```

   It prints the token on the first line, then a `KAMMERZ_MCP_TOKEN_HASH=` line, and the token is
   shown only once. Keep the token for the Claude Desktop config. The server never stores it.

2. Add two variables to the server's environment file (`/opt/kammerz/.env` on the box). Use the hash
   line exactly as printed, without quotes:

   ```bash
   KAMMERZ_MCP_TOKEN_HASH=<64 hex characters>
   KAMMERZ_MCP_ALLOWED_HOSTS=kammerz.local
   ```

   `KAMMERZ_MCP_ALLOWED_HOSTS` is a comma-separated list of `Host` names the endpoint accepts in
   addition to `localhost`, `127.0.0.1` and `::1`. Without the name you connect by, every request
   is refused with 403. Without `KAMMERZ_MCP_TOKEN_HASH`, `/mcp` does not exist and answers 404.

3. Restart the service:

   ```bash
   sudo systemctl restart kammerz
   ```

## Probe the endpoint

Run these from the computer that runs Claude Desktop. Put the token in a shell variable first so it
stays out of the commands you paste. The probes pipe the header to `curl` (`-H @-`), so the token
never appears in a process's arguments.

```bash
read -r -s KAMMERZ_TOKEN   # paste the token, press Enter
BODY='{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}'

# 1. No header: expect 401.
curl -i -X POST http://kammerz.local/mcp \
  -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
  -d "$BODY"

# 2. The right token with a Host that is not on the list: expect 403. Run this
#    on the server (or over SSH) against the app's own port, because the reverse
#    proxy routes by Host and answers a foreign Host itself, so Kammerz never sees it.
printf 'Authorization: Bearer %s\n' "$KAMMERZ_TOKEN" |
  curl -i -X POST http://localhost:3002/mcp -H 'Host: evil.example' -H @- \
  -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
  -d "$BODY"

# 3. The right token: expect 200 and a list of 17 tools.
printf 'Authorization: Bearer %s\n' "$KAMMERZ_TOKEN" |
  curl -i -X POST http://kammerz.local/mcp -H @- \
  -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
  -d "$BODY"
```

| Answer         | Meaning                                                                                                                                                  |
| -------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 404            | `KAMMERZ_MCP_TOKEN_HASH` is not set in the running service, or the service was not restarted after you set it.                                           |
| 401            | The header is missing, or the token does not match the stored hash. Check that the token and the hash came from the same `mcp-token` run.                |
| 403            | The token is right and the `Host` is not allowed. Add the name you connect by to `KAMMERZ_MCP_ALLOWED_HOSTS`.                                            |
| 413            | The request declares a body over 1 MiB. Claude Desktop never sends one that large.                                                                       |
| Connect failed | The service is down, or the name does not resolve. Check `systemctl status kammerz` and that `kammerz.local` answers on this network (or the VPN is up). |

## Connect Claude Desktop

Claude Desktop's config file takes stdio servers only, so the endpoint is bridged through
[`mcp-remote`](https://github.com/geelen/mcp-remote). On macOS the file is
`~/Library/Application Support/Claude/claude_desktop_config.json` (Settings, Developer, Edit
Config). Add this entry under `mcpServers`:

```json
{
	"mcpServers": {
		"kammerz": {
			"command": "bunx",
			"args": [
				"mcp-remote",
				"http://kammerz.local/mcp",
				"--header",
				"Authorization:${KAMMERZ_BEARER}",
				"--transport",
				"http-only",
				"--allow-http"
			],
			"env": { "KAMMERZ_BEARER": "Bearer <token>" }
		}
	}
}
```

- `--allow-http` is required because the URL is plain `http://` on a host other than `localhost`.
  The bearer token therefore crosses the network in clear text, and anyone on the path can read it.
  The LAN-only deployment accepts that. Away from home, connect through the VPN so the token never
  crosses an untrusted network. The token also sits in plaintext in `claude_desktop_config.json`, so
  keep that file private.
- `--transport http-only` keeps the bridge on streamable HTTP, the only transport the endpoint
  speaks.
- The token goes in the `env` block, never in `args`: some launchers mangle a space inside an
  argument, and `Bearer <token>` contains one.
- Claude Desktop starts the bridge with a short `PATH`. If it cannot find `bunx`, give the full path
  from `which bunx`, or use `npx` with `-y` as the first argument.

Quit and reopen Claude Desktop after editing the file. Then ask it to run `server_info`.

## First conversation

- [ ] Ask "what rolls do I have going?". Claude calls `get_overview` and lists the rolls that are
      not done, with their phase.
- [ ] Say "I just dropped off a roll of film at Horn Photo. They expect negatives to be ready in a
      week." Check that Claude names the roll it means (or asks when several fit), turns "a week"
      into a date from today's date, and reports the lab, the drop-off date and the expected-ready
      date with weekdays. Check the roll's Development row in the app.
- [ ] Say "I just took a shot on camera X with lens Y. The frame counter shows 23 now. Log it."
      Check that Claude passes 23 unchanged, and that the reply says it logged frame 22. Then check
      the shot on the roll page.
- [ ] Repeat the second sentence with a different expected-ready date. Check that Claude reports
      the roll already has a lab record and nothing changed.

## When a call does not go through

- **A browser window or an OAuth error:** the endpoint answered 401. Run the `curl` probes above.
- **403:** the host name in the config is not in `KAMMERZ_MCP_ALLOWED_HOSTS`.
- **A refusal that lists candidates:** a name matched nothing or several things. Nothing was
  written. Tell Claude which one you meant.
- **`already_set` in a reply:** the same value was already stored and nothing changed.
- **"Blocked by a safety check", with no reason:** Claude Desktop stopped the call itself and
  Kammerz never received it. Ask Claude to try again.

## Rotate the token

1. Run `kammerz mcp-token` on the server.
2. Replace the `KAMMERZ_MCP_TOKEN_HASH` line in the server's environment file with the new line.
3. Restart the service. The old token stops working at once.
4. Put the new token in the `KAMMERZ_BEARER` value in the Claude Desktop config, then quit and
   reopen Claude Desktop.

To switch the endpoint off, remove the `KAMMERZ_MCP_TOKEN_HASH` line and restart. `/mcp` then
answers 404.
