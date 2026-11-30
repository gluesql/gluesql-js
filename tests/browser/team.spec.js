import { test, expect } from '@playwright/test';

// The remote file is kept in localStorage: every client on the page shares
// it, and it is still there after a reload.
const setup = async (page) => {
  await page.goto('/tests/browser/fixtures/blank.html');
  await page.evaluate(async () => {
    const { gluesql } = await import('/gluesql.opfs.team.js');

    const remote = {
      reads: 0,
      uploads: 0,
      fail: null,
      delay: 0,
      async read() {
        this.reads += 1;

        return JSON.parse(localStorage.getItem('remote'));
      },
      async writeIfUnchanged(file, version) {
        this.uploads += 1;
        await new Promise((resolve) => setTimeout(resolve, this.delay));

        if (this.fail === 'before') {
          throw new Error('connection lost');
        }

        const current = JSON.parse(localStorage.getItem('remote'));

        if ((current?.version ?? null) !== version) {
          return null;
        }

        const next = String(Number(version ?? 0) + 1);
        localStorage.setItem('remote', JSON.stringify({ file, version: next }));

        if (this.fail === 'after') {
          throw new Error('answer lost');
        }

        return next;
      },
    };

    window.gluesql = gluesql;
    window.remote = remote;
    window.open = (namespace) => gluesql({ namespace, remote });
    window.failure = (promise) =>
      promise.then(
        () => 'resolved',
        ({ code, message }) => ({ code, message }),
      );
    window.ids = (db, table = 'Task') =>
      db
        .query(`SELECT id FROM ${table} ORDER BY id`)
        .then(([{ rows }]) => rows.map(({ id }) => id));
  });
};

const TASK = 'CREATE TABLE Task (id INTEGER PRIMARY KEY, done BOOLEAN);';

test.beforeEach(async ({ page }) => {
  await setup(page);
});

test('a write is uploaded, and another client has it after a refresh', async ({ page }) => {
  const result = await page.evaluate(async (task) => {
    const a = window.open('upload-a');
    const b = window.open('upload-b');

    const written = await a.query(`${task} INSERT INTO Task VALUES (1, FALSE);`);
    const remote = JSON.parse(localStorage.getItem('remote'));

    return {
      written,
      remote,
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
  expect(result.remote).toEqual({
    version: '1',
    file: [
      '-- gluesql team database, format 1',
      'CREATE TABLE "Task" ("id" INT NOT NULL PRIMARY KEY, "done" BOOLEAN NULL);',
      'INSERT INTO "Task" ("id", "done") VALUES (1, FALSE);',
      '',
    ].join('\n'),
  });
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

    const clear = 'DELETE FROM Task WHERE done = TRUE';
    const conflict = await window.failure(b.query(clear));
    const afterConflict = await b.query('SELECT * FROM Task ORDER BY id');
    const version = JSON.parse(localStorage.getItem('remote')).version;

    const retried = await b.query(clear);
    await a.refresh();

    return {
      conflict,
      afterConflict: afterConflict[0].rows,
      version,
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
  expect(result.version).toBe('2');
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

test('the data and its remote version are still there after a reload', async ({ page }) => {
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

    return {
      ids,
      refreshed,
      version: JSON.parse(localStorage.getItem('remote')).version,
    };
  });

  expect(result).toEqual({ ids: [1], refreshed: false, version: '2' });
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
    const file = JSON.parse(localStorage.getItem('remote')).file;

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
