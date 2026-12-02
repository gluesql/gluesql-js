import { connect } from './gluesql.opfs.js';
import { share } from './gluesql.opfs.shared.js';

const through = (data, transform) =>
  new Response(new Blob([data]).stream().pipeThrough(transform));

const gzip = async (text) =>
  new Uint8Array(await through(text, new CompressionStream('gzip')).arrayBuffer());

const gunzip = (bytes) =>
  through(bytes, new DecompressionStream('gzip'))
    .text()
    .catch((cause) => {
      throw new Error('team: the remote file is not gzip, or it is cut off', { cause });
    });

const teamError = (code, message, cause) => {
  const error = new Error(`team: ${message}`, { cause });
  error.code = code;

  return error;
};

const serve = (remote) => (send) => {
  // One request at a time: a write keeps its transaction open until the
  // upload is answered, and nothing else may run in between.
  let last = Promise.resolve();

  const inOrder = (task) => {
    const run = last.then(task);
    last = run.catch(() => {});

    return run;
  };

  const refresh = async () => {
    const latest = await remote.read();

    if (latest == null || latest.version === (await send({ op: 'team-base' }))) {
      return false;
    }

    await send({
      op: 'team-load',
      file: await gunzip(latest.file),
      version: latest.version,
    });

    return true;
  };

  const upload = async ({ file, base }) => {
    if (navigator.onLine === false) {
      throw teamError('offline', 'a write needs the remote file, and the browser is offline');
    }

    try {
      const version = await remote.writeIfUnchanged(await gzip(file), base);

      if (version !== null && typeof version !== 'string') {
        throw new Error(
          'writeIfUnchanged() must resolve to the new version, or to null when the remote file had changed',
        );
      }

      return version;
    } catch (cause) {
      throw teamError(
        'upload-failed',
        `the upload failed, and the remote file may or may not have the write: ${cause?.message ?? cause}`,
        cause,
      );
    }
  };

  const query = async (sql) => {
    const { result, write } = await send({ op: 'team-execute', sql });

    if (write === undefined) {
      return result;
    }

    let version;

    try {
      version = await upload(write);
    } catch (error) {
      await send({ op: 'team-abort' });

      throw error;
    }

    if (version === null) {
      await send({ op: 'team-abort' });
      await refresh();

      throw teamError(
        'conflict',
        'the remote file had changed; the write was undone and the latest data is loaded',
      );
    }

    await send({ op: 'team-commit', version });

    return result;
  };

  return ({ type, sql, options }) =>
    inOrder(() => {
      switch (type) {
        case 'query':
          return query(sql);
        case 'refresh':
          return refresh();
        default:
          return send({ op: 'team-dump', options });
      }
    });
};

export function gluesql({ namespace, workerUrl, remote } = {}) {
  if (
    typeof remote?.read !== 'function' ||
    typeof remote?.writeIfUnchanged !== 'function'
  ) {
    throw new Error('team: remote needs read() and writeIfUnchanged()');
  }

  const shared = share({
    scope: 'gluesql-opfs-team',
    namespace,
    workerUrl,
    types: ['query', 'refresh', 'dump'],
    serve: serve(remote),
  });

  let send;
  let terminate;

  if (shared === null) {
    const worker = connect({ namespace, workerUrl });

    send = serve(remote)(worker.send);
    terminate = worker.terminate;
  } else {
    ({ send, terminate } = shared);
  }

  return {
    query(sql) {
      return send({ type: 'query', sql });
    },
    refresh() {
      return send({ type: 'refresh' });
    },
    dump(options) {
      return send({ type: 'dump', options });
    },
    terminate,
  };
}
