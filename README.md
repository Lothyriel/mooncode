# Mooncode

Mooncode is a standalone hosted Lua editor built with Svelte, Monaco, Rust, Axum, and LuaLS.

It lets any website create and embed a single-file Lua editing session with LuaLS autocomplete, hover, and diagnostics. API definitions and starter templates are loaded from public HTTPS URLs, so Mooncode stays generic and ships with no built-in Lua API definitions.

## Features

- Svelte 5 + Vite frontend
- Monaco Editor for `main.lua`
- LuaLS autocomplete, hover, and diagnostics through `monaco-languageclient`
- One `lua-language-server` process per active editor session
- LuaCATS definitions loaded from public HTTPS URLs
- Initial source templates loaded from public HTTPS URLs
- In-memory snippets with 24 hour TTL after the last update
- Browser localStorage persistence and automatic snippet recovery
- Full-page editor and embeddable iframe mode
- SSRF-safe public resource fetching for definitions and templates
- Single deployable container with the Rust server, frontend assets, and LuaLS

## Quick Start

Build and run with Podman:

```bash
podman build -t mooncode:local .
podman run --rm -p 3000:3000 --tmpfs /tmp/mooncode:rw,size=512m,mode=1777 mooncode:local
```

Open:

```text
http://localhost:3000/editor
```

Docker works too:

```bash
docker build -t mooncode:local .
docker run --rm -p 3000:3000 --tmpfs /tmp/mooncode:rw,size=512m,mode=1777 mooncode:local
```

## Creating An Editor

Open `/editor` to create a blank `main.lua` snippet and start editing immediately:

```text
/editor
```

Mooncode creates a snippet and redirects to:

```text
/editor/<snippet-id>
```

To preload LuaCATS/LuaLS definitions or starter source, pass public HTTPS URLs as query parameters:

```text
/editor?definitionsUrl=https%3A%2F%2Fexample.com%2Fapi.d.lua&templateUrl=https%3A%2F%2Fexample.com%2Ftemplate.lua
```

- Definitions URL: a LuaCATS/LuaLS definition file, for example `https://example.com/api.d.lua`
- Template URL: the initial `main.lua` source, for example `https://example.com/template.lua`

When provided, Mooncode fetches those resources, validates them as Lua syntax, and uses them for LuaLS and the initial source. If either URL is omitted, definitions default to empty and source defaults to a blank script.

## Embedding

Any website can embed an existing snippet:

```html
<iframe
  src="https://mooncode.example.com/editor/<snippet-id>?embed=true&parentOrigin=https%3A%2F%2Fyour-site.example"
></iframe>
```

The `parentOrigin` query parameter is recommended so iframe messages are sent to a concrete target origin. If it is omitted, Mooncode falls back to `document.referrer` or the origin of the first valid parent message.

### Editor To Parent Messages

Mooncode posts these messages to the parent window:

```ts
{
  type: 'mooncode:changed',
  snippetId: string,
  source: string
}
```

```ts
{
  type: 'mooncode:saved',
  snippetId: string,
  source: string
}
```

```ts
{
  type: 'mooncode:snippet-replaced',
  oldSnippetId: string,
  newSnippetId: string
}
```

### Parent To Editor Messages

The parent can update or request the source:

```ts
{
  type: 'mooncode:set-source',
  source: string
}
```

```ts
{
  type: 'mooncode:get-source'
}
```

## Local Development

Requirements:

- Rust toolchain
- Node.js and npm
- `lua-language-server` available on `PATH`

Build the frontend and run the server:

```bash
cd frontend
npm install
npm run build
cd ..
cargo run
```

Open:

```text
http://127.0.0.1:3000/editor
```

For frontend-only development:

```bash
cd frontend
npm install
npm run dev
```

The Vite dev server still expects the backend API to be available separately.

## Runtime Configuration

Mooncode is configured with environment variables:

| Variable | Default | Description |
| --- | --- | --- |
| `MOONCODE_ADDR` | `127.0.0.1:3000` locally, `0.0.0.0:3000` in the container | HTTP bind address |
| `MOONCODE_STATIC_DIR` | `frontend/dist` locally, `/app/frontend` in the container | Built frontend asset directory |
| `MOONCODE_TMP_ROOT` | `/tmp/mooncode` | LuaLS temporary workspace root |
| `MOONCODE_LUA_RUNTIME` | `Lua 5.4` | Lua runtime version written to `.luarc.json` |
| `MOONCODE_CONNECT_TIMEOUT_SECONDS` | `5` | Public resource connection timeout |
| `MOONCODE_REQUEST_TIMEOUT_SECONDS` | `15` | Public resource total request timeout |
| `MOONCODE_DEFINITIONS_CACHE_SECONDS` | `600` | Definitions URL cache TTL |
| `MOONCODE_SESSION_IDLE_SECONDS` | `300` | Time before idle LuaLS sessions are killed |
| `MOONCODE_SNIPPET_TTL_SECONDS` | `86400` | Snippet TTL after last update |

Example:

```bash
podman run --rm -p 3000:3000 \
  --tmpfs /tmp/mooncode:rw,size=512m,mode=1777 \
  -e MOONCODE_SNIPPET_TTL_SECONDS=86400 \
  mooncode:local
```

## HTTP API

### Create Snippet

```http
POST /api/snippets
```

```json
{
  "definitionsUrl": "https://example.com/api.d.lua",
  "templateUrl": "https://example.com/template.lua"
}
```

Both fields are optional. Sending `{}` creates a blank snippet with no custom definitions.

Response:

```json
{
  "id": "..."
}
```

### Recover Snippet

```http
POST /api/snippets/recover
```

```json
{
  "source": "print('hello')",
  "definitionsUrl": "https://example.com/api.d.lua"
}
```

`definitionsUrl` is optional.

Response:

```json
{
  "id": "..."
}
```

### Get Snippet

```http
GET /api/snippets/:id
```

Response:

```json
{
  "source": "...",
  "definitionsUrl": "https://example.com/api.d.lua"
}
```

`definitionsUrl` is `null` when the snippet has no custom definitions.

Expired or missing snippets return `404`.

### Update Snippet

```http
PUT /api/snippets/:id
```

```json
{
  "source": "..."
}
```

Successful updates return `204 No Content` and reset the snippet TTL.

### Create LSP Session

```http
POST /api/sessions
```

```json
{
  "snippetId": "..."
}
```

Response:

```json
{
  "sessionId": "..."
}
```

### LSP WebSocket

```text
WS /api/sessions/:sessionId/lsp
```

The WebSocket speaks JSON-RPC messages and the backend proxies them to LuaLS stdio using LSP `Content-Length` framing.

## Resource Fetching Rules

Definitions and templates must be public HTTPS URLs.

Mooncode rejects resources that resolve to private, loopback, link-local, multicast, unspecified, or otherwise non-public IP addresses. Redirects are disabled. Response sizes and request times are limited.

Current limits:

| Resource | Limit |
| --- | --- |
| Definitions | 1 MiB |
| Template | 256 KiB |
| Snippet source | 256 KiB |

Both downloaded files must parse as Lua syntax. Definitions are expected to be LuaCATS/LuaLS definition files, but Mooncode does not fully validate LuaCATS annotations yet.

## Data Model

Snippets are stored in server memory only. Run a single application instance unless you add shared storage.

Browser copies are stored under localStorage key:

```text
mooncode:snippets
```

If a remote snippet expires and a local copy exists, Mooncode automatically re-uploads the snippet and replaces the URL with the new snippet ID.

## Deployment Notes

- Use `/tmp/mooncode` as tmpfs for temporary LuaLS workspaces.
- The bundled container includes `lua-language-server` and puts it on `PATH`.
- Snippets are in-memory, so restarting the container clears remote snippets.
- The app intentionally allows iframe embedding by any website. Use a reverse proxy if you need additional deployment-specific restrictions.
