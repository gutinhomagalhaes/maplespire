# Moving MapleSpire to Rust

The goal is the whole product in Rust: the server, and the front end compiled
to WebAssembly with Leptos. It moves one piece at a time, and the application
works at every step.

## How it works

```
browser ── nginx ── Rust server ──┬── ported routes ── PostgreSQL
                                  └── everything else ── Node server
```

The Rust server stands in front of the Node server. It answers the routes that
are ported and passes every other request through, WebSockets and event streams
included. Porting a route group means adding it to the router; no deployment
setting changes. Both servers use the same database and the same session cookie.

| Crate | Purpose |
|---|---|
| `rust/crates/core` | Rules used by both sides (validation, versions, session claims). No I/O. |
| `rust/crates/server` | HTTP server (axum, sqlx) and the proxy to Node. |
| `rust/crates/web` | Front end (Leptos), served at `/rust/`. |

The front end lives under `/rust/` until it can replace the React application.
It reads the same language and theme choices, and compiles in the same
translation files.

## Rules for each step

1. **Same answers.** `rust/scripts/parity.mjs` sends the same requests to both
   servers on one database, for every `AUTH` stage, and fails on any difference.
   A ported route gets its cases there first.
2. **When unsure, Node answers.** A request the Rust code does not fully handle
   is passed through. Today that covers AI bearer tokens, unusual bodies and
   CORS preflights.
3. **One writer.** Two servers never write the same Automerge document.
4. **Remove what was replaced.** Once a route group has run in production, its
   TypeScript is deleted.

## Order of work

Line counts are production TypeScript, without tests (December 2026).

### Server (about 136,000 lines)

| Step | What | Lines | Notes |
|---|---|---|---|
| 1 ✓ | Proxy, session check, community themes | 200 | This is in place. |
| 2 | Share links, technologies, tags | 9,000 | Plain REST and SQL. |
| 3 | Sign-in, organizations, permissions, email, platform admin | 15,500 | Ends the dependency on Node for identity. Needs a security review. |
| 4 | Read model queries (`/api/model/*`) | part of 32,000 | Mostly SQL. |
| 5 | Automerge sync, storage and the read model projector | 38,000 | The largest gain and the largest risk; see below. |
| 6 | Sync cells, backup, maintenance | 35,000 | Depends on step 5. |
| 7 | AI assistant and MCP | 14,000 | There is no official Rust version of the AI SDK in use. |

### Front end (about 223,000 lines, 40,000 of them the icon list)

| Step | What | Lines | Notes |
|---|---|---|---|
| 1 ✓ | Community gallery: browse and report | 300 | This is in place. |
| 2 | Import, export and Structurizr | 16,000 | Pure logic; goes to `core`. |
| 3 | Sign-in, administration and platform pages | 11,000 | Forms and tables. |
| 4 | Automerge client, offline storage, stores | 39,000 | Needs server step 5. |
| 5 | Model tables, sidebars, dialogs | 40,000 | |
| 6 | 2D canvas and layout | 16,000 | Layout uses ELK, a JavaScript library. |
| 7 | 3D viewer | 29,000 | Uses three.js. |

## Open questions

- **Automerge.** The server runs an alpha of `automerge-repo` with seven local
  patches. [`samod`](https://docs.rs/crate/samod) is the Rust counterpart and is
  tested against the JavaScript version. Whether it can take over the stored
  documents and the behaviour the patches add must be proven on a copy of real
  data before step 5 starts.
- **ELK and three.js.** Neither has a Rust equivalent with the same features.
  Each can be called from Rust as JavaScript, or replaced at the cost of
  different layouts or visuals.
- **Theme plugins** are JavaScript written by users, by design. Their sandbox
  stays JavaScript.
- **Upstream.** A fork that replaces its code can no longer merge changes from
  `MapleSpire/maplespire`. The proxy delays that: only a ported part diverges.

## Measurements

One machine with 4 cores shared by both servers, PostgreSQL and the load
generator (autocannon, 20 connections, 5 s per run, two runs each), `AUTH=on`,
30 themes of 10 KB:

| Request | Node | Rust |
|---|---|---|
| `GET /api/themes` | 455–487 req/s, p99 62–72 ms | 2,187–2,886 req/s, p99 14–23 ms |
| `GET /api/themes/:id` | 2,330–2,459 req/s, p99 15–17 ms | 9,430–9,910 req/s, p99 4 ms |
| `GET /api/auth/config`, passed through to Node | 6,160–6,446 req/s | 6,310–6,420 req/s |

Memory after the runs: Node 387 MB, Rust 14 MB. Node also holds the sync server
and the documents, so the two numbers do not compare like for like. Themes are
rarely requested: this shows what a ported route gains, not how much faster the
application feels. That needs steps 4 and 5.

## Running it

With Docker, on top of the [quickstart](getting-started.md):

```bash
docker compose -f compose.quickstart.yml -f compose.rust.yml up -d --build
# http://localhost:8088/rust/
```

Without that second file the stack runs on Node alone, as before. The
multi-cell stack (`compose.maplespire.yml`) does not use the Rust server yet.

From source, with the usual development stack running on port 3001:

```bash
cargo install wasm-bindgen-cli --version 0.2.130 --locked
rust/crates/web/build.sh
cd rust && WEB_DIST=dist cargo run -p maplespire-server   # http://localhost:3002/rust/
```

`DATABASE_URL` or `DB_*`, `AUTH`, `AUTH_SECRET`, `AUTH_COOKIE_NAME`,
`AUTH_COOKIE_SECURE`, `APP_URL`, `NODE_ENV` and `BIND_ADDRESS` mean what they
mean for the Node server and must have the same values. Two are new:

| Variable | Default | Purpose |
|---|---|---|
| `NODE_API_URL` | `http://127.0.0.1:3001` | The Node server behind this one. |
| `WEB_DIST` | *(unset)* | The built front end. Unset, `/rust/` is not served. |

`PORT` defaults to 3002. Unlike Node, an unknown `AUTH` value stops the start.

Tests:

```bash
npm --prefix server run build
(cd rust && cargo test --workspace && cargo build -p maplespire-server)
PARITY_DATABASE_URL=postgres://…/maplespire_parity node rust/scripts/parity.mjs
```
