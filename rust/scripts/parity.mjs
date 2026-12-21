// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (c) 2026 Olivier Albertini
//
// This file is part of MapleSpire.
// MapleSpire is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as published
// by the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// MapleSpire is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU Affero General Public License for more details.

import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { createRequire } from 'node:module'
import net from 'node:net'
import { fileURLToPath } from 'node:url'

/**
 * Sends the same requests to the Node server and to the Rust server in front
 * of it, on one database, and fails on any difference in status, body or the
 * headers a client acts on.
 *
 *   PARITY_DATABASE_URL=postgres://…/an_empty_database node rust/scripts/parity.mjs
 *
 * Needs `npm --prefix server run build` and `cargo build` first. It EMPTIES the
 * theme and session-revocation tables, so the database name must contain
 * "parity".
 */
const root = fileURLToPath(new URL('../..', import.meta.url))
const requireServer = createRequire(new URL('../../server/package.json', import.meta.url))
const pg = requireServer('pg')
const { SignJWT } = requireServer('jose')
const { WebSocket } = requireServer('ws')
const cbor = requireServer('cbor-x')

const databaseUrl = process.env.PARITY_DATABASE_URL
assert.ok(databaseUrl && new URL(databaseUrl).pathname.includes('parity'), 'PARITY_DATABASE_URL must name a "parity" database')
const rustBinary = process.env.RUST_SERVER_BIN ?? `${root}/rust/target/debug/maplespire-server`
const SECRET = 'parity-secret'
const db = new pg.Pool({ connectionString: databaseUrl })
let checks = 0

async function freePort() {
  const server = net.createServer().listen(0, '127.0.0.1')
  await new Promise((resolve) => server.once('listening', resolve))
  const { port } = server.address()
  await new Promise((resolve) => server.close(resolve))
  return port
}

/** Starts a server and waits until `path` answers 200. */
async function start(command, args, port, path, env) {
  let output = ''
  const child = spawn(command, args, { cwd: `${root}/server`, env: { ...process.env, ...env, PORT: String(port) } })
  child.stdout.on('data', (d) => { output += d })
  child.stderr.on('data', (d) => { output += d })
  const url = `http://127.0.0.1:${port}`
  for (let i = 0; i < 300; i++) {
    if (child.exitCode !== null) break
    if (await fetch(url + path).then((r) => r.ok, () => false)) {
      const stop = async () => {
        if (child.exitCode !== null || child.signalCode !== null) return
        const exited = new Promise((resolve) => child.once('exit', resolve))
        child.kill('SIGKILL')
        await exited
      }
      return { url, stop }
    }
    await new Promise((resolve) => setTimeout(resolve, 100))
  }
  child.kill('SIGKILL')
  throw new Error(`${command} did not start:\n${output}`)
}

const theme = {
  id: 'community:me:blue', name: 'Blue é 🎨', author: 'me', version: '1.0.0', sdkVersion: '1.0.0',
  code: 'export default {}', baseConfig: { canvas: { bg: '#123456' }, z: [1, 2.5, null], a: 'x' }, price: 5,
}

async function resetThemes() {
  await db.query('TRUNCATE theme_plugins')
  await db.query(
    `INSERT INTO theme_plugins (id, name, author, version, sdk_version, code, base_config, price, installs, hidden, created_at, updated_at)
     VALUES ('community:a:one', 'One', 'a', '1.2.3', '1.0.0', 'code 1', '{"canvas":{"bg":"#fff"},"n":1.5}', 0, 3, false, '2026-01-02T03:04:05.678Z', '2026-01-02T03:04:05.678Z'),
            ('community:b:two', 'Dos ñ', 'b', '2.0.0', '2.0.0', 'code 2', '[]', 100, 0, false, '2026-11-30T23:59:59Z', '2026-12-01T00:00:00Z'),
            ('community:c:hidden', 'Hidden', 'c', '1.0.0', '1.0.0', 'code 3', '{}', 0, 0, true, '2026-05-06T07:08:09Z', '2026-05-06T07:08:09Z')`,
  )
}

async function seedIdentities() {
  // The server's own default organization must stay: its scopes point at it.
  await db.query(`DELETE FROM users WHERE issuer = 'test'`)
  await db.query(`DELETE FROM orgs WHERE id IN ('org', 'closed')`)
  for (const id of ['admin', 'member', 'root', 'gone', 'kicked']) {
    await db.query(`INSERT INTO users (id, issuer, subject, email) VALUES ($1, 'test', $1, $1 || '@example.test')`, [id])
  }
  await db.query(`INSERT INTO orgs (id, name, slug, status) VALUES ('org', 'Org', 'org', 'active'), ('closed', 'Closed', 'closed', 'suspended')`)
  await db.query(`INSERT INTO org_members (org_id, user_id, role) VALUES ('org','admin','admin'), ('org','member','member'), ('closed','admin','admin')`)
  await db.query('DELETE FROM auth_epochs')
  await db.query('DELETE FROM auth_user_epochs')
  await db.query('DELETE FROM auth_global_epochs')
  await db.query(`INSERT INTO auth_epochs (org_id, epoch) VALUES ('org', 4)`)
  await db.query(`INSERT INTO auth_user_epochs (org_id, user_id, epoch) VALUES ('org', 'kicked', 2)`)
  await db.query(`INSERT INTO auth_global_epochs (user_id, epoch) VALUES ('gone', 2)`)
}

const sign = (claims, { secret = SECRET, expires = 3600 } = {}) =>
  new SignJWT({ isPlatformAdmin: false, orgId: 'org', epoch: 4, ...claims })
    .setProtectedHeader({ alg: 'HS256' })
    .setIssuedAt()
    .setExpirationTime(Math.floor(Date.now() / 1000) + expires)
    .sign(new TextEncoder().encode(secret))

const COMPARED_HEADERS = [
  'content-type', 'set-cookie', 'location', 'access-control-allow-origin', 'access-control-allow-credentials',
  'access-control-expose-headers', 'access-control-allow-methods', 'access-control-allow-headers',
]

async function observe(url, { method = 'GET', path, headers = {}, body }) {
  await resetThemes()
  const response = await fetch(url + path, { method, headers, body, redirect: 'manual' })
  const text = await response.text()
  let parsed = text
  try { parsed = JSON.parse(text) } catch { /* not JSON: compared as text */ }
  // Times set by the database during this very request.
  if (method === 'POST' && parsed?.theme) {
    for (const key of ['createdAt', 'updatedAt']) {
      assert.match(parsed.theme[key], /^\w{3} \w{3} \d\d \d{4} \d\d:\d\d:\d\d GMT\+0000 \(Coordinated Universal Time\)$/)
      delete parsed.theme[key]
    }
  }
  if (parsed?.timestamp) delete parsed.timestamp
  // JSON is always UTF-8 (RFC 8259), so the charset Express adds says nothing.
  const header = (name) => response.headers.get(name)?.replace('application/json; charset=utf-8', 'application/json') ?? null
  const { rows } = await db.query('SELECT id, name, price, installs, reports, hidden, base_config FROM theme_plugins ORDER BY id')
  return {
    status: response.status,
    headers: Object.fromEntries(COMPARED_HEADERS.map((name) => [name, header(name)])),
    body: parsed,
    database: rows,
  }
}

async function requests() {
  const cookie = (token) => ({ cookie: `other=1; maplespire_session=${token}` })
  const callers = {
    anonymous: {},
    garbage: cookie('garbage'),
    'wrong secret': cookie(await sign({ userId: 'admin' }, { secret: 'x' })),
    expired: cookie(await sign({ userId: 'admin' }, { expires: -5 })),
    'malformed claims': cookie(await sign({ userId: 7 })),
    'org admin': cookie(await sign({ userId: 'admin' })),
    member: cookie(await sign({ userId: 'member' })),
    'admin of a suspended org': cookie(await sign({ userId: 'admin', orgId: 'closed', epoch: 1 })),
    'no organization': cookie(await sign({ userId: 'member', orgId: null, epoch: 1 })),
    'platform admin': cookie(await sign({ userId: 'root', orgId: null, isPlatformAdmin: true })),
    'revoked organization epoch': cookie(await sign({ userId: 'admin', epoch: 3 })),
    'revoked membership epoch': cookie(await sign({ userId: 'kicked' })),
    'revoked user epoch': cookie(await sign({ userId: 'gone' })),
    'impersonation': cookie(await sign({ userId: 'admin', imp: { by: 'root', gepoch: 1 } })),
    'impersonation by a revoked admin': cookie(await sign({ userId: 'admin', imp: { by: 'gone', gepoch: 1 } })),
    'unknown bearer token': { authorization: 'Bearer bvr_unknown' },
  }
  const json = { 'content-type': 'application/json' }
  const publish = (body, headers = json) => ({ method: 'POST', path: '/api/themes', headers, body: typeof body === 'string' ? body : JSON.stringify(body) })
  const one = '/api/themes/community%3Aa%3Aone'

  const cases = []
  for (const [who, headers] of Object.entries(callers)) {
    const as = (name, request) => cases.push([`${who}: ${name}`, { ...request, headers: { ...request.headers, ...headers } }])
    as('list', { path: '/api/themes' })
    as('read', { path: one })
    as('publish', publish(theme))
    as('install', { method: 'POST', path: `${one}/install` })
    as('report', { method: 'POST', path: `${one}/report` })
  }
  const admin = callers['org admin']
  const asAdmin = (name, request) => cases.push([name, { ...request, headers: { ...request.headers, ...admin } }])
  asAdmin('read unescaped id', { path: '/api/themes/community:b:two' })
  asAdmin('read hidden theme', { path: '/api/themes/community:c:hidden' })
  asAdmin('read missing theme', { path: '/api/themes/nope' })
  asAdmin('read bad escape', { path: '/api/themes/%zz' })
  asAdmin('trailing slash', { path: '/api/themes/' })
  asAdmin('other case', { path: '/API/Themes' })
  asAdmin('install missing theme', { method: 'POST', path: '/api/themes/nope/install' })
  asAdmin('update an existing theme', publish({ ...theme, id: 'community:a:one' }))
  for (const [key, value] of Object.entries({
    id: 'official:x', name: 'n'.repeat(81), author: '', version: '1', sdkVersion: 1, code: 'c'.repeat(200_001),
    baseConfig: null, price: 1.5,
  })) asAdmin(`publish invalid ${key}`, publish({ ...theme, [key]: value }))
  asAdmin('publish price null', publish({ ...theme, price: null }))
  asAdmin('publish price 5.0', publish(JSON.stringify(theme).replace('"price":5', '"price":5.0')))
  asAdmin('publish array', publish('[]'))
  asAdmin('publish malformed JSON', publish('{"id":'))
  asAdmin('publish JSON scalar', publish('3'))
  asAdmin('publish text', publish(JSON.stringify(theme), { 'content-type': 'text/plain' }))
  asAdmin('publish without a body', { method: 'POST', path: '/api/themes', headers: json })
  asAdmin('publish a 5 MB body', publish({ ...theme, code: 'c'.repeat(5 << 20) }))
  asAdmin('method that does not exist', { method: 'DELETE', path: one })
  for (const origin of ['http://localhost:5173', 'http://localhost:9', 'https://evil.example']) {
    asAdmin(`origin ${origin}`, { path: '/api/themes', headers: { origin } })
    asAdmin(`preflight ${origin}`, { method: 'OPTIONS', path: '/api/themes', headers: { origin, 'access-control-request-method': 'POST' } })
  }
  // Not ported: must come through from Node untouched.
  asAdmin('proxied health', { path: '/api/health' })
  asAdmin('proxied config', { path: '/api/auth/config?x=1' })
  asAdmin('proxied 404', { path: '/api/nothing/here' })
  return cases
}

/** Joins the sync server as an Automerge peer: the type of its first answer,
 * or how the socket was refused. */
function joinSync(url, headers) {
  return new Promise((resolve) => {
    const socket = new WebSocket(`${url.replace('http', 'ws')}/automerge`, { headers })
    const timer = setTimeout(() => done({ timeout: true }), 5000)
    const done = (event) => { clearTimeout(timer); resolve(event); socket.terminate() }
    socket.once('open', () => socket.send(cbor.encode({
      type: 'join', senderId: `parity-${process.pid}-${checks}`, peerMetadata: { isEphemeral: true }, supportedProtocolVersions: ['1'],
    })))
    socket.once('message', (data) => done({ message: cbor.decode(data).type }))
    socket.once('close', (code) => done({ closed: code }))
    socket.once('unexpected-response', (_request, response) => done({ refused: response.statusCode }))
    socket.on('error', (error) => done({ error: error.message }))
  })
}

for (const stage of ['off', 'dual', 'on']) {
  const env = {
    AUTH: stage, AUTH_SECRET: SECRET, DATABASE_URL: databaseUrl, APP_URL: 'http://localhost:5173', TZ: 'UTC',
    NODE_ENV: 'development', REDIS_URL: '', BIND_ADDRESS: '127.0.0.1',
  }
  const node = await start('node', ['dist/index.js'], await freePort(), '/api/ready', env)
  let rust
  try {
    rust = await start(rustBinary, [], await freePort(), '/rust/health', { ...env, NODE_API_URL: node.url })
    await seedIdentities()
    // Node may keep an epoch for 500 ms.
    await new Promise((resolve) => setTimeout(resolve, 600))
    for (const [name, request] of await requests()) {
      const expected = await observe(node.url, request)
      const actual = await observe(rust.url, request)
      assert.deepEqual(actual, expected, `AUTH=${stage}, ${name}`)
      checks++
    }
    for (const headers of [{}, { cookie: `maplespire_session=${await sign({ userId: 'member' })}` }]) {
      const expected = await joinSync(node.url, headers)
      assert.deepEqual(await joinSync(rust.url, headers), expected, `AUTH=${stage}, WebSocket`)
      console.log(`AUTH=${stage} WebSocket: ${JSON.stringify(expected)}`)
      checks++
    }
    await node.stop()
    assert.equal((await fetch(`${rust.url}/api/health`)).status, 502, 'a stopped Node server is a 502')
    if (stage === 'off') assert.equal((await fetch(`${rust.url}/api/themes`)).status, 200, 'ported routes survive Node')
    checks++
  } finally {
    await rust?.stop()
    await node.stop()
  }
}
await db.end()
console.log(`Node and Rust agree on ${checks} checks.`)
