// Multi-tab OPFS entry point: tabs sharing a namespace elect a leader with
// the Web Locks API — the lock holder spawns `gluesql.opfs.worker.js` and
// owns the exclusive sync access handle — and exchange requests over a
// BroadcastChannel. The browser releases the lock when the leader dies, so
// failover needs no heartbeat.

import { attach, gluesql as singleContext } from './gluesql.opfs.js';

const LEAD_ATTEMPTS = 8;
const LEAD_RETRY_BASE_MS = 100;
const RELEAD_DELAY_MS = 1000;

const AMBIGUOUS =
  'opfs-shared: leader lost; the query may or may not have been applied';

const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// Probe with backoff: right after failover the old handle may not be
// released yet.
const acquireWorker = async (workerUrl) => {
  let lastError = 'unknown';

  for (let attempt = 0; attempt < LEAD_ATTEMPTS; attempt += 1) {
    if (attempt > 0) {
      await delay(LEAD_RETRY_BASE_MS * 2 ** (attempt - 1));
    }

    const worker = new Worker(workerUrl, { type: 'module' });

    const probe = await new Promise((resolve) => {
      worker.onmessage = ({ data }) => resolve(data.error);
      worker.onerror = (event) =>
        resolve(event.message ?? 'worker failed to load');
      worker.postMessage({ id: 'probe', sql: 'SELECT 1' });
    });

    if (probe === undefined) {
      worker.onmessage = null;
      worker.onerror = null;

      return worker;
    }

    worker.terminate();
    lastError = probe;
  }

  throw new Error(lastError);
};

export function share({ scope: prefix, namespace, workerUrl, types, serve }) {
  if (
    typeof BroadcastChannel === 'undefined' ||
    typeof navigator === 'undefined' ||
    navigator.locks === undefined
  ) {
    return null;
  }

  const dbWorkerUrl = new URL(
    workerUrl ?? './gluesql.opfs.worker.js',
    import.meta.url,
  );

  if (namespace !== undefined) {
    dbWorkerUrl.searchParams.set('namespace', namespace);
  }

  // Lock and channel are origin-scoped, same as OPFS — one per namespace.
  const scope = `${prefix}:${namespace ?? ''}`;
  const channel = new BroadcastChannel(scope);
  const tabId = crypto.randomUUID();

  const pending = new Map(); // id -> { resolve, reject, request, acceptedBy }
  let nextSeq = 0;
  let terminalError = null;
  let closed = false;

  // ---- leader state, set only while this instance holds the lock ----
  let leading = null; // { handle, close }
  let epoch = null;
  let releaseLock = null;
  const handled = new Set(); // clients may resend after `leader-ready`

  const fail = (error) => {
    if (terminalError !== null) {
      return;
    }

    terminalError = error;

    for (const { reject } of pending.values()) {
      reject(error);
    }

    pending.clear();
  };

  // BroadcastChannel never delivers to its own sender, so leader-bound and
  // client-bound messages each take a local shortcut within this tab.
  const submit = (message) => {
    if (closed) {
      return;
    }

    if (epoch !== null) {
      onLeaderMessage(message);
    } else {
      channel.postMessage(message);
    }
  };

  const publish = (message) => {
    if (closed) {
      return;
    }

    channel.postMessage(message);
    onClientMessage(message);
  };

  const onClientMessage = (data) => {
    switch (data.type) {
      case 'accepted': {
        const request = pending.get(data.id);

        if (request !== undefined) {
          request.acceptedBy = data.epoch;
        }
        break;
      }
      case 'answer': {
        const request = pending.get(data.id);

        if (request !== undefined) {
          pending.delete(data.id);

          if (data.error === undefined) {
            request.resolve(data.result);
          } else {
            request.reject(
              Object.assign(
                new Error(data.error),
                data.code === undefined ? {} : { code: data.code },
              ),
            );
          }
        }
        break;
      }
      case 'leader-ready': {
        for (const [id, request] of pending) {
          if (request.acceptedBy === null) {
            // never reached a leader — safe to resend, the leader dedupes
            submit({ ...request.request, id });
          } else if (request.acceptedBy !== data.epoch) {
            // Replaying could double-apply: the lost leader may have run it.
            pending.delete(id);
            request.reject(new Error(AMBIGUOUS));
          }
        }
        break;
      }
      default:
        break;
    }
  };

  const onLeaderMessage = (data) => {
    if (data.type === 'who-leads') {
      publish({ type: 'leader-ready', epoch });

      return;
    }

    if (!types.includes(data.type) || handled.has(data.id)) {
      return;
    }

    handled.add(data.id);
    publish({ type: 'accepted', id: data.id, epoch });

    const term = epoch;

    leading
      .handle(data)
      .then(
        (result) => ({ result }),
        (error) => ({ error: error?.message ?? String(error), code: error?.code }),
      )
      .then((answer) => {
        // An answer of a term that ended is not this leader's to give.
        if (epoch === term) {
          publish({ type: 'answer', id: data.id, ...answer });
        }
      });
  };

  const clientBound = ['accepted', 'answer', 'leader-ready'];

  channel.onmessage = ({ data }) => {
    if (clientBound.includes(data.type)) {
      onClientMessage(data);
    } else if (epoch !== null) {
      onLeaderMessage(data);
    }
  };

  const stopLeading = () => {
    epoch = null;
    handled.clear();

    if (leading !== null) {
      leading.close();
      leading = null;
    }

    if (releaseLock !== null) {
      releaseLock();
      releaseLock = null;
    }
  };

  const lead = async () => {
    let worker;

    try {
      worker = await acquireWorker(dbWorkerUrl);
    } catch (error) {
      // We held the exclusive lock, so any previous leader is gone; settle
      // our own pending instead of letting it hang.
      for (const [id, request] of pending) {
        pending.delete(id);
        request.reject(
          new Error(
            request.acceptedBy === null
              ? `opfs-shared: failed to lead: ${error.message ?? error}`
              : AMBIGUOUS,
          ),
        );
      }

      return;
    }

    if (closed) {
      worker.terminate();

      return;
    }

    const { send: toWorker, terminate: close } = attach(worker);
    const term = crypto.randomUUID();

    leading = { handle: serve(toWorker), close };
    epoch = term;
    // abdicate; the loop re-elects
    worker.addEventListener('error', () => {
      if (epoch === term) {
        stopLeading();
      }
    });

    publish({ type: 'leader-ready', epoch });

    await new Promise((release) => {
      releaseLock = release;
    });
  };

  const leadLoop = async () => {
    while (!closed) {
      try {
        await navigator.locks.request(scope, async () => {
          if (!closed) {
            await lead();
          }
        });
      } catch {
        return; // lock manager unavailable (e.g. document tearing down)
      }

      if (!closed) {
        // Requests are granted in order, so waiting tabs go first; the
        // delay only keeps a lone tab with a failing lead from spinning.
        await delay(RELEAD_DELAY_MS);
      }
    }
  };

  const shutdown = (reason) => {
    if (closed) {
      return;
    }

    closed = true;
    stopLeading();
    channel.close();
    fail(new Error(reason));
  };

  // fires on close, navigation, and bfcache entry — stop leading in all cases
  addEventListener('pagehide', () => shutdown('page hidden'));
  // Chrome can freeze hidden tabs; a frozen leader would strand the OPFS
  // handle, so abdicate first and catch up on missed announcements at resume.
  addEventListener('freeze', () => stopLeading());
  addEventListener('resume', () => submit({ type: 'who-leads' }));

  leadLoop();

  // `request` is the message for the leader. `query` keeps the shape older
  // versions of this file send and understand; dump and restore are separate
  // types, so a leader that predates them ignores them instead of running a
  // restore as a plain query.
  const send = (request) => {
    if (terminalError !== null) {
      return Promise.reject(terminalError);
    }

    return new Promise((resolve, reject) => {
      const id = `${tabId}:${nextSeq}`;
      nextSeq += 1;

      pending.set(id, { resolve, reject, request, acceptedBy: null });
      submit({ ...request, id });
    });
  };

  return {
    send,
    terminate() {
      shutdown('connection terminated');
    },
  };
}

export function gluesql({ namespace, workerUrl } = {}) {
  const shared = share({
    scope: 'gluesql-opfs',
    namespace,
    workerUrl,
    types: ['query', 'dump', 'restore'],
    // the worker runs any `op` other than dump and restore as a query
    serve:
      (toWorker) =>
      ({ type, sql, options }) =>
        toWorker({ op: type, sql, options }),
  });

  if (shared === null) {
    return singleContext({ namespace, workerUrl });
  }

  const { send, terminate } = shared;

  return {
    query(sql) {
      return send({ type: 'query', sql });
    },
    dump(options) {
      return send({ type: 'dump', options });
    },
    restore(sql) {
      return send({ type: 'restore', sql });
    },
    terminate,
  };
}
