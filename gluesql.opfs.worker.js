import init, { load } from './dist_opfs/gluesql_js.js';

let glue = null;

const namespace =
  new URL(self.location.href).searchParams.get('namespace') ?? undefined;

const ready = init()
  .then(() => load(namespace))
  .then((instance) => {
    glue = instance;
  });

// Requests are `{ id, sql }` for queries, `{ id, op: 'dump', options }`,
// `{ id, op: 'restore', sql }`, or a `team-*` operation of `gluesql/opfs/team`.
const run = ({ op, sql, options, file, version }) => {
  switch (op) {
    case 'dump':
      return glue.dump(options);
    case 'restore':
      return glue.restore(sql);
    case 'team-execute':
      return glue.teamExecute(sql);
    case 'team-commit':
      return glue.teamCommit(version);
    case 'team-abort':
      return glue.teamAbort();
    case 'team-load':
      return glue.teamLoad(file, version);
    case 'team-base':
      return glue.teamBase();
    case 'team-dump':
      return glue.teamDump(options);
    default:
      return glue.query(sql);
  }
};

self.onmessage = async ({ data }) => {
  const { id } = data;

  try {
    await ready;

    self.postMessage({ id, result: await run(data) });
  } catch (error) {
    self.postMessage({ id, error: String(error) });
  }
};
