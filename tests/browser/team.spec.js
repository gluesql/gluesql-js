import { randomUUID } from 'node:crypto';
import { test as base, expect } from '@playwright/test';
import { sign } from '../../gluesql.opfs.team.s3.js';

let bucketCreated;

const createBucket = async ({ bucket, ...credentials }) => {
  const response = await fetch(bucket, {
    method: 'PUT',
    headers: await sign({ method: 'PUT', url: bucket, ...credentials }),
  });

  // 409 is a bucket that is already there.
  if (!response.ok && response.status !== 409) {
    throw new Error(`creating ${bucket} failed with ${response.status}`);
  }
};

// With the `s3` option the remote files are objects under one prefix per test,
// reached through the S3 adapter. Without it they are kept in localStorage, as
// base64. Either way every client on the page shares them, and they are still
// there after a reload.
const open = async (page, s3) => {
  await page.goto('/tests/browser/fixtures/blank.html');
  await page.evaluate(async (s3) => {
    const { gluesql } = await import('/gluesql.opfs.team.js');
    const { s3: adapter } = await import('/gluesql.opfs.team.s3.js');

    const inLocalStorage = (name) => {
      const stored = () => {
        const saved = JSON.parse(localStorage.getItem(name));

        return (
          saved && {
            file: Uint8Array.from(atob(saved.file), (char) => char.charCodeAt(0)),
            version: saved.version,
          }
        );
      };

      return {
        async read() {
          return stored();
        },
        async writeIfUnchanged(file, version) {
          if ((stored()?.version ?? null) !== version) {
            return null;
          }

          const next = String(Number(version ?? 0) + 1);
          localStorage.setItem(
            name,
            JSON.stringify({ file: btoa(String.fromCharCode(...file)), version: next }),
          );

          return next;
        },
      };
    };

    const fileAt = (name) =>
      s3 === null
        ? inLocalStorage(name)
        : adapter({ ...s3, url: `${s3.url}/${name}.sql.gz` });

    const remoteAt = (name) => {
      const file = fileAt(name);

      return {
        reads: 0,
        uploads: 0,
        fail: null,
        delay: 0,
        async read() {
          this.reads += 1;

          return file.read();
        },
        async writeIfUnchanged(bytes, version) {
          this.uploads += 1;
          await new Promise((resolve) => setTimeout(resolve, this.delay));

          if (this.fail === 'before') {
            throw new Error('connection lost');
          }

          const next = await file.writeIfUnchanged(bytes, version);

          if (next !== null && this.fail === 'after') {
            throw new Error('answer lost');
          }

          return next;
        },
      };
    };

    const file = fileAt('remote');
    const remote = remoteAt('remote');

    window.gluesql = gluesql;
    window.remote = remote;
    window.remoteAt = remoteAt;
    window.overwrite = async (bytes) =>
      file.writeIfUnchanged(bytes, (await file.read())?.version ?? null);
    window.remoteFile = async () => {
      const { file: bytes, version } = await file.read();
      const text = await new Response(
        new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip')),
      ).text();

      return { file: bytes, text, version };
    };
    window.open = (namespace, at = remote) => gluesql({ namespace, remote: at });
    window.failure = (promise) =>
      promise.then(
        () => 'resolved',
        ({ code, message }) => ({ code, message }),
      );
    window.ids = (db, table = 'Task') =>
      db
        .query(`SELECT id FROM ${table} ORDER BY id`)
        .then(([{ rows }]) => rows.map(({ id }) => id));
  }, s3);
};

const test = base.extend({
  s3: [null, { option: true }],
  setup: async ({ s3 }, use) => {
    let prefix = null;

    if (s3 !== null) {
      await (bucketCreated ??= createBucket(s3));

      const { bucket, ...credentials } = s3;
      prefix = { ...credentials, url: `${bucket}/${randomUUID()}` };
    }

    await use((page) => open(page, prefix));
  },
});

const TASK = 'CREATE TABLE Task (id INTEGER PRIMARY KEY, done BOOLEAN);';

const rows = (...ids) =>
  `INSERT INTO "Task" ("id", "done") VALUES ${ids.map((id) => `(${id}, FALSE)`).join(', ')};`;

test.beforeEach(async ({ page, setup }) => {
  await setup(page);
});

test('a write is uploaded, and another client has it after a refresh', async ({ page }) => {
  const result = await page.evaluate(async (task) => {
    const a = window.open('upload-a');
    const b = window.open('upload-b');

    const written = await a.query(`${task} INSERT INTO Task VALUES (1, FALSE);`);

    return {
      written,
      remote: (await window.remoteFile()).text,
      beforeRefresh: await window.failure(b.query('SELECT * FROM Task')),
      refreshed: await b.refresh(),
      rows: (await b.query('SELECT * FROM Task'))[0].rows,
      refreshedAgain: await b.refresh(),
    };
  }, TASK);

  expect(result.written).toEqual([
    { type: 'CREATE TABLE' },
    { type: 'INSERT', affected: 1 },
  ]);
  expect(result.remote).toBe(
    [
      '-- gluesql team database, format 1',
      'CREATE TABLE "Task" ("id" INT NOT NULL PRIMARY KEY, "done" BOOLEAN NULL);',
      'INSERT INTO "Task" ("id", "done") VALUES (1, FALSE);',
      '',
    ].join('\n'),
  );
  expect(result.beforeRefresh.message).toContain('table not found: Task');
  expect(result.refreshed).toBe(true);
  expect(result.rows).toEqual([{ id: 1, done: false }]);
  expect(result.refreshedAgain).toBe(false);
});

test('a write on a copy that is behind is undone and reported as a conflict', async ({ page }) => {
  const result = await page.evaluate(async (task) => {
    const a = window.open('conflict-a');
    const b = window.open('conflict-b');

    await a.query(`${task} INSERT INTO Task VALUES (1, TRUE), (2, FALSE);`);
    await b.refresh();
    await a.query('UPDATE Task SET done = TRUE WHERE id = 2');

    const { version: latest } = await window.remoteFile();
    const clear = 'DELETE FROM Task WHERE done = TRUE';
    const conflict = await window.failure(b.query(clear));
    const afterConflict = await b.query('SELECT * FROM Task ORDER BY id');
    const { version } = await window.remoteFile();

    const retried = await b.query(clear);
    await a.refresh();

    return {
      conflict,
      afterConflict: afterConflict[0].rows,
      uploaded: version !== latest,
      retried,
      left: await window.ids(a),
    };
  }, TASK);

  expect(result.conflict.code).toBe('conflict');
  expect(result.conflict.message).toContain('team: the remote file had changed');
  expect(result.afterConflict).toEqual([
    { id: 1, done: true },
    { id: 2, done: true },
  ]);
  expect(result.uploaded).toBe(false);
  expect(result.retried).toEqual([{ type: 'DELETE', affected: 2 }]);
  expect(result.left).toEqual([]);
});

test('reads work offline, and writes are rejected', async ({ page, context }) => {
  await page.evaluate(async (task) => {
    window.db = window.open('offline');
    await window.db.query(`${task} INSERT INTO Task VALUES (1, FALSE);`);
  }, TASK);

  await context.setOffline(true);

  const offline = await page.evaluate(async (task) => ({
    read: await window.ids(window.db),
    write: await window.failure(window.db.query('INSERT INTO Task VALUES (2, FALSE)')),
    unchanged: await window.failure(
      window.db.query(task.replace('TABLE', 'TABLE IF NOT EXISTS')),
    ),
    after: await window.ids(window.db),
    uploads: window.remote.uploads,
  }), TASK);

  expect(offline.read).toEqual([1]);
  expect(offline.write.code).toBe('offline');
  expect(offline.unchanged).toBe('resolved');
  expect(offline.after).toEqual([1]);
  expect(offline.uploads).toBe(1);

  await context.setOffline(false);

  const online = await page.evaluate(async () => {
    await window.db.query('INSERT INTO Task VALUES (2, FALSE)');

    return window.ids(window.db);
  });

  expect(online).toEqual([1, 2]);
});

test('a failed upload undoes the write, and a lost answer arrives with the next refresh', async ({
  page,
}) => {
  const result = await page.evaluate(async (task) => {
    const db = window.open('upload-failed');
    await db.query(`${task} INSERT INTO Task VALUES (1, FALSE);`);

    window.remote.fail = 'before';
    const failed = await window.failure(db.query('INSERT INTO Task VALUES (2, FALSE)'));
    const afterFailed = await window.ids(db);

    window.remote.fail = 'after';
    const lost = await window.failure(db.query('INSERT INTO Task VALUES (3, FALSE)'));
    const afterLost = await window.ids(db);

    window.remote.fail = null;
    const refreshed = await db.refresh();

    return { failed, afterFailed, lost, afterLost, refreshed, final: await window.ids(db) };
  }, TASK);

  expect(result.failed.code).toBe('upload-failed');
  expect(result.failed.message).toContain('connection lost');
  expect(result.afterFailed).toEqual([1]);
  expect(result.lost.code).toBe('upload-failed');
  expect(result.afterLost).toEqual([1]);
  expect(result.refreshed).toBe(true);
  expect(result.final).toEqual([1, 3]);
});

test('reads and writes that change nothing do not reach the remote', async ({ page }) => {
  const result = await page.evaluate(async (task) => {
    const db = window.open('no-upload');
    await db.query(`${task} INSERT INTO Task VALUES (1, FALSE);`);

    const { reads, uploads } = window.remote;

    await db.query('SELECT * FROM Task; SHOW TABLES;');
    await db.query('UPDATE Task SET done = TRUE WHERE id = 99');
    await db.query('DROP TABLE IF EXISTS Missing');
    await db.dump();

    return {
      reads: window.remote.reads - reads,
      uploads: window.remote.uploads - uploads,
    };
  }, TASK);

  expect(result).toEqual({ reads: 0, uploads: 0 });
});

test('a dump has the tables only, and another team database takes it', async ({ page }) => {
  const result = await page.evaluate(async (task) => {
    const source = window.open('dump-source');
    await source.query(`${task} INSERT INTO Task VALUES (1, FALSE);`);

    const dumped = await source.dump();
    const data = await source.dump({ schema: false });

    const elsewhere = window.remoteAt('elsewhere');
    await window.open('dump-target', elsewhere).query(dumped);

    const reader = window.open('dump-reader', elsewhere);
    await reader.refresh();

    return { dumped, data, moved: (await reader.query('SELECT * FROM Task'))[0].rows };
  }, TASK);

  expect(result.dumped).toBe(
    [
      'CREATE TABLE "Task" ("id" INT NOT NULL PRIMARY KEY, "done" BOOLEAN NULL);',
      rows(1),
      '',
    ].join('\n'),
  );
  expect(result.data).toBe(`${rows(1)}\n`);
  expect(result.moved).toEqual([{ id: 1, done: false }]);
});

test('requests made together run one after another', async ({ page }) => {
  const result = await page.evaluate(async (task) => {
    const db = window.open('in-order');
    await db.query(task);

    window.remote.delay = 50;

    const count = () =>
      db.query('SELECT COUNT(*) AS n FROM Task').then(([{ rows }]) => rows[0].n);

    const [, first, , second, rejected, third] = await Promise.all([
      db.query('INSERT INTO Task VALUES (1, FALSE)'),
      count(),
      db.query('INSERT INTO Task VALUES (2, FALSE)'),
      count(),
      window.failure(db.query('INSERT INTO Task VALUES (2, FALSE)')),
      count(),
    ]);

    return { first, second, rejected: rejected.message, third };
  }, TASK);

  expect(result.first).toBe(1);
  expect(result.second).toBe(2);
  expect(result.rejected).toContain('duplicate entry');
  expect(result.third).toBe(2);
});

test('the data and its remote version are still there after a reload', async ({
  page,
  setup,
}) => {
  await page.evaluate(async (task) => {
    const db = window.open('reload');
    await db.query(`${task} INSERT INTO Task VALUES (1, FALSE);`);
  }, TASK);

  await page.reload();
  await setup(page);

  const result = await page.evaluate(async () => {
    const db = window.open('reload');
    const ids = await window.ids(db);
    const refreshed = await db.refresh();

    await db.query('INSERT INTO Task VALUES (2, FALSE)');

    return { ids, refreshed, remote: (await window.remoteFile()).text };
  });

  expect(result).toEqual({
    ids: [1],
    refreshed: false,
    remote: expect.stringContaining(rows(1, 2)),
  });
});

test('tables from before sharing are uploaded, and never replaced by a remote file', async ({
  page,
}) => {
  const result = await page.evaluate(async (task) => {
    const { gluesql: local } = await import('/gluesql.opfs.js');

    for (const namespace of ['unshared-a', 'unshared-b']) {
      const db = local({ namespace });
      await db.query('CREATE TABLE Draft (id INTEGER); INSERT INTO Draft VALUES (1);');
      db.terminate();
    }

    const a = window.open('unshared-a');
    await a.query(task);
    const { text: file } = await window.remoteFile();

    const b = window.open('unshared-b');

    return {
      file,
      refresh: await window.failure(b.refresh()),
      write: await window.failure(b.query('INSERT INTO Draft VALUES (2)')),
      kept: await window.ids(b, 'Draft'),
    };
  }, TASK);

  expect(result.file).toContain('INSERT INTO "Draft" ("id") VALUES (1);');
  expect(result.refresh.message).toContain('has tables that were never shared');
  expect(result.write.message).toContain('has tables that were never shared');
  expect(result.kept).toEqual([1]);
});

test('a remote file that is cut off or not gzip is refused', async ({ page }) => {
  const result = await page.evaluate(async (task) => {
    const a = window.open('cut-off-a');
    const b = window.open('cut-off-b');

    await a.query(`${task} INSERT INTO Task VALUES (1, FALSE);`);
    await b.refresh();
    await a.query('INSERT INTO Task VALUES (2, FALSE)');

    const { file } = await window.remoteFile();

    await window.overwrite(file.slice(0, file.length - 5));
    const cutOff = await window.failure(b.refresh());

    await window.overwrite(new TextEncoder().encode('CREATE TABLE Task (id INTEGER);'));
    const plain = await window.failure(b.refresh());

    return { cutOff, plain, ids: await window.ids(b) };
  }, TASK);

  expect(result.cutOff.message).toBe('team: the remote file is not gzip, or it is cut off');
  expect(result.plain.message).toBe('team: the remote file is not gzip, or it is cut off');
  expect(result.ids).toEqual([1]);
});

test('statements a team database cannot take are rejected, and it stays usable', async ({
  page,
}) => {
  const result = await page.evaluate(async (task) => {
    const db = window.open('rejected');
    await db.query(task);

    return {
      begin: await window.failure(db.query('BEGIN')),
      internal: await window.failure(db.query('DELETE FROM __gluesql_team_meta')),
      ids: await window.ids(db),
      missingRemote: (() => {
        try {
          window.gluesql({ namespace: 'no-remote' });

          return 'created';
        } catch (error) {
          return error.message;
        }
      })(),
    };
  }, TASK);

  expect(result.begin.message).toContain('team: BEGIN, COMMIT and ROLLBACK are not accepted');
  expect(result.internal.message).toContain('__gluesql_team_meta is an internal table');
  expect(result.ids).toEqual([]);
  expect(result.missingRemote).toBe('team: remote needs read() and writeIfUnchanged()');
});

test('a follower tab writes through the leader tab', async ({ page, context, setup }) => {
  await page.evaluate(async (task) => {
    window.db = window.open('tabs');
    await window.db.query(task);
  }, TASK);

  const pageB = await context.newPage();
  await setup(pageB);

  const fromB = await pageB.evaluate(async () => {
    window.db = window.open('tabs');

    return {
      written: await window.db.query('INSERT INTO Task VALUES (1, FALSE)'),
      uploads: window.remote.uploads,
    };
  });

  expect(fromB.written).toEqual([{ type: 'INSERT', affected: 1 }]);
  expect(fromB.uploads).toBe(0);

  const inA = await page.evaluate(async () => ({
    ids: await window.ids(window.db),
    uploads: window.remote.uploads,
    remote: (await window.remoteFile()).text,
  }));

  expect(inA).toEqual({ ids: [1], uploads: 2, remote: expect.stringContaining(rows(1)) });

  await page.evaluate(async () => {
    const other = window.open('tabs-other');

    await other.refresh();
    await other.query('INSERT INTO Task VALUES (2, FALSE)');
  });

  const behind = await pageB.evaluate(async () => ({
    conflict: await window.failure(window.db.query('DELETE FROM Task')),
    ids: await window.ids(window.db),
  }));

  expect(behind.conflict.code).toBe('conflict');
  expect(behind.ids).toEqual([1, 2]);
});

test('another tab takes over the uploads when the leader tab closes', async ({
  page,
  context,
  setup,
}) => {
  await page.evaluate(async (task) => {
    window.db = window.open('takeover');
    await window.db.query(`${task} INSERT INTO Task VALUES (1, FALSE);`);
  }, TASK);

  const pageB = await context.newPage();
  await setup(pageB);

  const before = await pageB.evaluate(() => {
    window.db = window.open('takeover');

    return window.ids(window.db);
  });

  expect(before).toEqual([1]);

  await page.close();

  const after = await pageB.evaluate(async () => {
    const ids = await window.ids(window.db);

    await window.db.query('INSERT INTO Task VALUES (2, FALSE)');

    return {
      ids,
      final: await window.ids(window.db),
      uploads: window.remote.uploads,
      remote: (await window.remoteFile()).text,
    };
  });

  expect(after).toEqual({
    ids: [1],
    final: [1, 2],
    uploads: 1,
    remote: expect.stringContaining(rows(1, 2)),
  });
});

test('a write the leader tab dropped while uploading fails as leader lost', async ({
  page,
  context,
  setup,
}) => {
  await page.evaluate(async (task) => {
    window.db = window.open('dropped');
    await window.db.query(task);
    window.remote.delay = 500;
  }, TASK);

  const pageB = await context.newPage();
  await setup(pageB);
  await pageB.evaluate(() => {
    window.db = window.open('dropped');
    window.written = window.failure(window.db.query('INSERT INTO Task VALUES (1, FALSE)'));
  });

  await page.waitForFunction(() => window.remote.uploads === 2);
  // What Chrome sends a hidden tab before freezing it; the leader steps down.
  await page.evaluate(() => window.dispatchEvent(new Event('freeze')));

  const written = await pageB.evaluate(() => window.written);

  expect(written.message).toContain('leader lost');

  // The upload was already on its way, so the write is in the remote file.
  await expect
    .poll(() => pageB.evaluate(async () => (await window.remoteFile()).text))
    .toContain(rows(1));

  const caughtUp = await pageB.evaluate(async () => ({
    before: await window.ids(window.db),
    refreshed: await window.db.refresh(),
    after: await window.ids(window.db),
  }));

  expect(caughtUp).toEqual({ before: [], refreshed: true, after: [1] });
});

test('works in one tab where tabs cannot coordinate', async ({ context, setup }) => {
  const page = await context.newPage();
  await page.addInitScript(() => {
    delete window.BroadcastChannel;
  });
  await setup(page);

  const result = await page.evaluate(async (task) => {
    const db = window.open('one-tab');

    await db.query(`${task} INSERT INTO Task VALUES (1, FALSE);`);

    return { ids: await window.ids(db), remote: (await window.remoteFile()).text };
  }, TASK);

  expect(result).toEqual({ ids: [1], remote: expect.stringContaining(rows(1)) });
});
