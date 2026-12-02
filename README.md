# GlueSQL.js

[![npm](https://img.shields.io/npm/v/gluesql)](https://www.npmjs.com/package/gluesql)
[![GitHub](https://img.shields.io/github/stars/gluesql/gluesql-js)](https://github.com/gluesql/gluesql-js)
[![LICENSE](https://img.shields.io/crates/l/gluesql.svg)](https://github.com/gluesql/gluesql-js/blob/main/LICENSE)
[![Chat](https://img.shields.io/discord/780298017940176946)](https://discord.gg/C6TDEgzDzY)
[![Coverage Status](https://coveralls.io/repos/github/gluesql/gluesql/badge.svg?branch=main)](https://coveralls.io/github/gluesql/gluesql?branch=main)

GlueSQL.js turns the browser into a SQL database. Real SQL — tables, joins,
aggregations — running inside the page: no server, no driver, no signup.
One `<script>` tag is a working database:

```html
<script type="module">
  import { gluesql } from 'https://cdn.jsdelivr.net/npm/gluesql/gluesql.js';

  const db = await gluesql();
  await db.query('CREATE TABLE Todo (id INTEGER, task TEXT);');
</script>
```

- **Zero backend** — ship local-first apps, prototypes, and internal tools
  with no infrastructure at all.
- **Offline & private by design** — every query runs on the device, and the
  data never leaves it.
- **Persistent** — OPFS-backed storage survives reloads and full browser
  restarts.
- **Multi-tab safe** — all tabs share one consistent database; tab crashes
  are handled for you.
- **Node.js too** — the same SQL runs in your tests and tooling.

## Pick the storage that matches your data

One SQL interface, four places to keep data:

| Your data is… | Keep it in | Import |
| --- | --- | --- |
| Scratch state & caches | Memory | `gluesql` (default) |
| Small settings that should stick | Web Storage | `gluesql` + `ENGINE = localStorage` |
| Real data — must survive restarts | OPFS file | `gluesql/opfs` |
| Real data, opened in many tabs | OPFS file, shared | `gluesql/opfs/shared` |

## Installation

#### Yarn
```
yarn add gluesql
```

#### npm
```
npm install gluesql
```

#### JavaScript modules
```javascript
import { gluesql } from 'https://cdn.jsdelivr.net/npm/gluesql/gluesql.js';
```

## Add it to your app

There is no schema server, migration daemon, or driver setup — adding GlueSQL
is adding one import. Pick the recipe that matches your stack:

**With a bundler (webpack, Vite, Rollup, …)** — install the package and
import it; the WASM engine ships inside:

```javascript
import { gluesql } from 'gluesql';

const db = await gluesql();
```

Working configurations live in
[`examples/web/webpack`](examples/web/webpack) and
[`examples/web/rollup`](examples/web/rollup) (Rollup uses the
`gluesql/gluesql.rollup` build).

**No build step at all** — the `<script type="module">` snippet at the top of
this page is the entire integration; see
[`examples/web/module`](examples/web/module) for a complete page.

**Node.js** — same package, same API:

```javascript
const { gluesql } = require('gluesql');
```

## Your first query

```javascript
import { gluesql } from 'gluesql';

const db = await gluesql();

await db.query(`
  CREATE TABLE User (id INTEGER, name TEXT);
  INSERT INTO User VALUES (1, "Hello"), (2, "World");
`);

const [{ rows }] = await db.query('SELECT * FROM User;');

console.log(rows);
```

## Mix storage engines in one query

In the main browser entry point, each table declares where it lives with the
`ENGINE` clause — and tables from different engines join like any others. Keep
a session cache in memory, user preferences in `localStorage`, and query them
together:

```javascript
import { gluesql } from 'gluesql';

const db = await gluesql();

await db.query(`
  CREATE TABLE Cache (id INTEGER, value TEXT) ENGINE = memory;
  CREATE TABLE Pref (id INTEGER, theme TEXT) ENGINE = localStorage;
  CREATE TABLE Draft (id INTEGER, body TEXT) ENGINE = sessionStorage;

  SELECT *
  FROM Cache
  JOIN Pref
  JOIN Draft;
`);
```

What each engine gives your users:

- `memory` — fastest, gone on reload. The default engine, also available in
  Node.js.
- `localStorage` — survives reloads and restarts, scoped to the origin.
- `sessionStorage` — survives reloads within one tab session, then cleans up
  after itself.

When the `ENGINE` clause is omitted, the current default engine (`memory`
initially) is used; change it with `db.setDefaultEngine('localStorage')`.

Web Storage is right for lightweight structured data. Browsers cap it at a
few MB per origin — for anything bigger, use the OPFS entry point below.

## Data that outlives the tab: `gluesql/opfs`

For an app's real data — the notes, records, and documents your users expect
to find again tomorrow — Web Storage is too small and memory is too
ephemeral. `gluesql/opfs` stores the database as a file in the
[Origin Private File System](https://developer.mozilla.org/en-US/docs/Web/API/File_System_API/Origin_private_file_system):
data survives page reloads and full browser restarts, and capacity follows
the browser's origin quota (typically gigabytes, not megabytes). GlueSQL runs
in a Dedicated Worker, so queries stay off your UI thread.

```javascript
import { gluesql } from 'gluesql/opfs';

const db = gluesql();

await db.query(`
  CREATE TABLE User (id INTEGER, name TEXT);
  INSERT INTO User VALUES (1, 'glue');
`);

// After a reload, the data is still there:
const [result] = await db.query('SELECT * FROM User');
```

Give each concern its own database with namespaces — separate files, separate
lifecycles:

```javascript
const app1 = gluesql({ namespace: 'app1' });
const app2 = gluesql({ namespace: 'app2' });
```

Notes:

- OPFS requires a [secure context](https://developer.mozilla.org/en-US/docs/Web/Security/Secure_Contexts) (HTTPS or localhost).
- This entry point provides OPFS as its only storage; the `ENGINE` clause
  and `setDefaultEngine` from the main browser entry point do not apply.
- A namespace can be opened by one context at a time — the underlying
  sync access handle is exclusive. If your users open multiple tabs, use
  `gluesql/opfs/shared` below.

Applying it to a project: the package ships the worker and WASM prebuilt, and
the entry point locates them relative to wherever the module itself is served
— no extra configuration when the package files are served from your own
origin (a dev server exposing `node_modules`, or the files copied into your
static assets). Browsers require workers to be same-origin, so the OPFS entry
points cannot be loaded straight from a third-party CDN; if your setup places
the worker elsewhere, point at it explicitly (the worker loads its WASM from
a `dist_opfs/` directory next to itself, so copy that along):

```javascript
const db = gluesql({ workerUrl: '/assets/gluesql.opfs.worker.js' });
```

A runnable demo with a persistent visit counter and an interactive SQL runner
lives in [`examples/web/opfs`](examples/web/opfs/README.md) — serve the
repository over `localhost` and open the page, no build tooling required.

### Every tab, one database: `gluesql/opfs/shared` (experimental)

Real users open your app in three tabs and expect them to agree. The OPFS
handle, however, is exclusive — only one context can own the file. Rather
than each tab failing to open the database (or you building cross-tab
coordination yourself), `gluesql/opfs/shared` does the coordination:

```javascript
import { gluesql } from 'gluesql/opfs/shared';

const db = gluesql({ namespace: 'app' });

await db.query(`CREATE TABLE IF NOT EXISTS Log (at TEXT);`);
```

Every tab calls `query()` as if it owned the database. Under the hood, tabs
elect a leader with a per-namespace
[Web Lock](https://developer.mozilla.org/en-US/docs/Web/API/Web_Locks_API);
only the leader spawns the database worker and holds the OPFS handle, and the
other tabs' queries reach it over a `BroadcastChannel`. A write committed in
one tab is immediately visible to queries from every other tab — one
database, not three copies drifting apart.

**When a tab dies, your app keeps working.** If the leader tab closes,
crashes, or is frozen by the browser, the browser releases its lock and the
next tab takes over automatically — queries issued in the meantime wait and
are delivered to the new leader. Failover is not free of edge cases, though,
and your app should know about one:

- A query that was already handed to the lost leader is rejected with a
  `leader lost` error, because no one can know whether it was applied —
  replaying it blindly could double-apply a write. Retry idempotent reads
  freely; guard non-idempotent writes at the application level. (In the
  instant of a hard crash an acceptance message can theoretically be lost,
  letting an automatic resend replay a query the leader had just started —
  the same guard applies.)

Remaining caveats, so you are not surprised in production:

- **Failover latency** — the lock is released as soon as the leader dies, but
  the new leader may need retry/backoff while the old OPFS handle is
  released.
- **Back/forward cache** — leaving a page terminates its connection so the
  handle can move on; a page restored from bfcache must create a new
  `gluesql()` instance.
- **No Web Locks or BroadcastChannel, no multi-tab** — where either API is
  unavailable, this entry point silently falls back to single-context
  `gluesql/opfs` behavior, including its one-tab limit.
- **Leader tab does the work** — queries from every tab execute in whichever
  tab currently leads; heavy queries consume that tab's CPU. Results are
  broadcast, so every tab on the namespace pays a copy of each result.
- **One protocol per origin** — the lock and channel are keyed only by
  namespace, so mixed app versions on one origin share them; keep the
  message protocol stable.

### One database for a small team: `gluesql/opfs/team` (experimental)

A few people each keep the database in their own browser and share it through
one file on object storage they already have. There is no server to run: the
file is the meeting point, and it is still there after everyone has closed
their browser.

```javascript
import { gluesql } from 'gluesql/opfs/team';
import { s3 } from 'gluesql/opfs/team/s3';

const db = gluesql({
  namespace: 'app',
  remote: s3({
    url: 'https://s3.us-east-1.amazonaws.com/my-bucket/app.sql.gz',
    region: 'us-east-1',
    accessKeyId,
    secretAccessKey,
  }),
});

await db.refresh(); // load what the others wrote
await db.query("INSERT INTO Task VALUES (1, 'write the docs')");
```

- **Reads are local.** They run against the OPFS database and keep working
  offline.
- **A write is done when the remote file has it.** `query()` runs the write
  locally, uploads the whole database as gzipped `dump()` text, and commits
  once the store has accepted the upload. The upload is conditional on the
  version the local copy was built from, so two people cannot overwrite each
  other.
- **`refresh()` brings in the others' writes.** It replaces all tables with
  the remote file in one transaction and resolves to `true` when it loaded
  something. Call it when your app starts and whenever it should catch up;
  nothing polls in the background.

A write that fails leaves the local database as it was, and `error.code` says
why:

| `error.code` | What happened | What to do |
| --- | --- | --- |
| `conflict` | Someone else wrote first. Their data is now loaded. | Decide whether the write still makes sense, then run it again. |
| `offline` | The browser is offline. | Try again when it is back online. |
| `upload-failed` | The upload failed, and the remote file may or may not have the write. | `refresh()`, look at the data, then decide. |

**Where it fits.** A write waits for an upload of the whole database, and of
two people writing at the same moment, one gets a `conflict`. That is the
price of having no sync server and no merge rules, and it decides what this is
good for:

| Fits | Does not fit |
| --- | --- |
| Admin and back-office tools of a small team | Editing the same thing at once, like a shared document or a whiteboard |
| Settings, catalogs, schedules: read often, changed now and then | Chat, logs, counters: many small writes per second |
| A few megabytes of data, 2 to 10 people | Large databases, or many people writing |

Put the statements that belong together into one `query()` call: they are one
transaction and one upload. Nothing collects writes in the background, because
a write that has returned is in the remote file.

Notes:

- One `query()` call is one write: its statements are applied together or not
  at all. `BEGIN`, `COMMIT` and `ROLLBACK` are rejected, and so are `CREATE
  FUNCTION` and `DROP FUNCTION`, because the remote file carries tables only.
- Tables the database already had are uploaded with its first write. If a
  remote file exists by then, loading it would delete those tables, so
  `refresh()` and writes fail until you `dump()` them and start from an empty
  namespace.
- Several tabs of one browser share the database as in `gluesql/opfs/shared`:
  the leader tab holds it and does the uploads, and the `leader lost` rule
  above applies.
- There is no `restore()`; run the dump text through `query()` so that it is
  uploaded like any other write. `dump()` writes your tables only, so its text
  also goes into another team database this way.

**Setting up the bucket.** The store has to enforce conditional writes
(`If-Match` and `If-None-Match` on `PUT`);
[Amazon S3](https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html)
and
[Cloudflare R2](https://developers.cloudflare.com/r2/api/s3/conditional-operations/)
document that they do. The bucket's CORS rules must allow `GET` and `PUT` from
your origin and list `ETag` under `ExposeHeaders`, or the browser cannot read
the file's version. The credentials are in the page, so everyone who can open
the app has them: create a key that can only `GetObject` and `PutObject` that
one object, and use temporary credentials (`sessionToken`) where you can.

**Another store.** `remote` is any object with these two functions, so a store
with the same guarantee can be plugged in:

```javascript
const remote = {
  // { file: Uint8Array, version: string }, or null while there is no file
  async read() {},
  // the new version, or null when the file is no longer at `version`
  // (`version` is null when the file must not exist yet)
  async writeIfUnchanged(file, version) {},
};
```

## Move data between databases: `dump()` and `restore()`

Every entry point — the main browser build, `gluesql/opfs`,
`gluesql/opfs/shared`, and Node.js — can write its whole database as SQL
text and load such text back:

```javascript
const sql = await db.dump();
// CREATE TABLE "User" ("id" INT NULL, "name" TEXT NULL);
// INSERT INTO "User" ("id", "name") VALUES (1, 'glue'), (2, 'sql');

await other.restore(sql);
```

The dump is plain SQL, so it is not tied to a storage: offer an OPFS database
as a download for backup, load it in another browser, or restore what the
browser exported into Node.js.

- `dump()` returns one string: a `CREATE TABLE` statement per table followed
  by its rows as batched `INSERT`s. Tables referenced by a foreign key come
  before the tables that reference them.
- `restore(sql)` only adds tables. It accepts what `dump()` writes — `CREATE
  TABLE`, then `INSERT` (and `CREATE INDEX`) for the tables that same text
  creates — and rejects everything else, including `IF NOT EXISTS` and an
  `INSERT` into a table that was already there. A table name that already
  exists fails with `table already exists`.
- A failed `restore()` leaves the database as it was, on every entry point.
  `gluesql/opfs` runs it in one transaction and rolls back; the other
  storages have no transactions, so the tables the restore created are
  dropped again — which, given the rule above, undoes all of it. One
  difference remains: if the page or process dies in the middle of a restore,
  OPFS discards the unfinished transaction, while tables already written to
  Web Storage stay.
- With `gluesql/opfs`, `restore()` fails while a transaction is open (`BEGIN`
  without `COMMIT`), and leaves that transaction as it is.
- Where tables live in named engines — the main browser entry point and
  Node.js — the dump writes each table's `ENGINE`, and `restore()` puts the
  table back in it. The target therefore needs an engine of that name: to
  load a browser dump with `localStorage` tables in Node.js, register one
  first (`gluesql({ engines: { localStorage: { storage: 'memory' } } })`).
  The OPFS entry points have a single storage; they accept the clause and
  keep it for their next dump.
- With `gluesql/opfs/shared` the leader tab serves both calls, and the
  `leader lost` rule above applies. Restoring a dump again after that error
  is safe: it either succeeds or fails with `table already exists` when the
  first attempt had been committed.

### From a user's browser to your server

A browser database lives on the user's device, and a server cannot read it.
The page has to send it: call `dump()` in the app and upload the text, or
offer it to the user as a file.

That text has passed through the user's hands, so do not execute it against
a server database. Restore it into a scratch GlueSQL database in Node.js and
let your own code move the rows:

```javascript
// In the browser
await fetch('/import', { method: 'POST', body: await db.dump() });

// On the server
const { gluesql } = require('gluesql');

const scratch = gluesql();
await scratch.restore(uploaded);

const [{ rows }] = await scratch.query('SELECT id, body FROM Note');
// Validate the rows, set their owner, assign ids, and insert them through
// your database driver.
```

`restore()` runs nothing but `CREATE TABLE` and the `INSERT`s for the tables
it creates, and the scratch database is in memory, so the upload never
reaches the server database as SQL. Limit the size of the upload yourself.

### Rows only, for a database that already has the tables

For text you can trust — your own data, an internal tool — `schema: false`
leaves out the `CREATE TABLE` statements, so the rows can go straight into a
database whose tables already exist and hold other rows:

```javascript
const data = await db.dump({ schema: false });
// INSERT INTO "User" ("id", "name") VALUES (1, 'glue'), (2, 'sql');
```

Every `INSERT` names its columns, so the target table may keep them in
another order or have more of them.

- Every column is written, keys included. A row whose key is already taken
  fails its `INSERT`; skipping or overwriting such rows is written
  differently in every database, so the dump leaves that to you.
- If the target hands out its own ids, the rows need new ids and every
  reference to them has to follow. That takes a script: read the rows with
  `query()` and insert them through the target's driver. Keys generated on
  the client, such as `GENERATE_UUID()`, avoid the problem.
- The statements are GlueSQL's own SQL, with identifiers in double quotes.
  They are not adapted to another database's dialect.

This text is meant for another database. Inside GlueSQL, `restore()` only
adds tables, so run it through `query()` there. A dump that came from a
user's browser does not belong here: take it through the scratch database
above.

## The same SQL in Node.js

The `gluesql` package exposes the same API in Node.js, so schema and queries
written for the browser run unchanged in tests and scripts. In Node.js you also
register the engines yourself: each name you register is a storage backend, and
it is what the `ENGINE` clause of `CREATE TABLE` refers to.

| Your data is… | Keep it in | `storage` |
| --- | --- | --- |
| Scratch state & caches | Memory | `memory` (default) |
| Real data that must survive restarts | One redb file | `redb` |

```javascript
const { gluesql } = require('gluesql');

// `memory` is always registered and starts out as the default engine.
const db = gluesql();

// Register engines up front...
const scratch = gluesql({
  engines: { scratch: { storage: 'memory' } },
  defaultEngine: 'scratch',
});

// ...or at any time later.
db.addEngine('scratch', { storage: 'memory' });

db.listEngines(); // ['memory', 'scratch']
db.defaultEngine(); // 'memory'
db.removeEngine('scratch');
```

Tables of different engines are queried together, exactly like the browser
build mixes `memory` with Web Storage:

```javascript
await db.query(`
  CREATE TABLE Cache (id INTEGER) ENGINE = memory;
  CREATE TABLE Docs (id INTEGER) ENGINE = scratch;

  SELECT * FROM Cache JOIN Docs;
`);
```

`removeEngine` only unregisters an engine; the data it owns is left untouched,
so registering the same backend again brings its tables back. The default
engine cannot be removed - point `setDefaultEngine` at another engine first.

Unknown keys in an engine config are rejected, so a misspelled option fails
loudly instead of quietly falling back to a default.

### `redb`

Open a redb file directly to keep your data across restarts and commit several
changes together:

```javascript
const db = gluesql({ storage: 'redb', path: './gluesql.db' });

await db.query('BEGIN');
await db.query('CREATE TABLE Notes (id INTEGER PRIMARY KEY, body TEXT)');
await db.query("INSERT INTO Notes VALUES (1, 'Pick up the keys')");
await db.query('COMMIT');
db.close();
```

If a statement fails, use `ROLLBACK` to discard the pending changes before
continuing. `close()` also discards any uncommitted changes and releases the
file lock. If `COMMIT` itself fails, don't assume nothing was saved.

To join redb tables with tables from other engines, register the file instead:

```javascript
const db = gluesql({
  engines: { local: { storage: 'redb', path: './gluesql.db' } },
  defaultEngine: 'local',
});
```

The registry does not support `BEGIN`. Keep the two forms separate. If you
pass a file path without a valid `storage: 'redb'` option, `gluesql()` throws
instead of opening an in-memory database.

A redb file can only be opened once at a time. In registry mode, switch the
default engine before unregistering the file with `removeEngine('local')`.

If opening the registry fails, it releases any files opened during that call,
so you can correct the options and try again immediately.

## License

This project is licensed under the Apache License, Version 2.0 - see the [LICENSE](https://raw.githubusercontent.com/gluesql/gluesql-js/main/LICENSE) file for details.

---

Docs: **<https://gluesql.org/docs>** —
[Getting Started (JavaScript)](https://gluesql.org/docs/dev/getting-started/javascript-web) ·
[Getting Started (Node.js)](https://gluesql.org/docs/dev/getting-started/nodejs) ·
[SQL Syntax](https://gluesql.org/docs/dev/sql-syntax/intro)
