import { connect } from './gluesql.opfs.js';

const teamError = (code, message, cause) => {
  const error = new Error(`team: ${message}`, { cause });
  error.code = code;

  return error;
};

export function gluesql({ namespace, workerUrl, remote } = {}) {
  if (
    typeof remote?.read !== 'function' ||
    typeof remote?.writeIfUnchanged !== 'function'
  ) {
    throw new Error('team: remote needs read() and writeIfUnchanged()');
  }

  const { send, terminate } = connect({ namespace, workerUrl });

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

    await send({ op: 'team-load', file: latest.file, version: latest.version });

    return true;
  };

  const upload = async ({ file, base }) => {
    if (navigator.onLine === false) {
      throw teamError('offline', 'a write needs the remote file, and the browser is offline');
    }

    try {
      const version = await remote.writeIfUnchanged(file, base);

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

  return {
    query(sql) {
      return inOrder(() => query(sql));
    },
    refresh() {
      return inOrder(refresh);
    },
    dump(options) {
      return inOrder(() => send({ op: 'dump', options }));
    },
    terminate,
  };
}
