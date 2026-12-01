const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const { test } = require('node:test');

const adapter = import('../../gluesql.opfs.team.s3.js');

const options = {
  url: 'https://bucket.example/team/app.sql.gz',
  region: 'us-east-1',
  accessKeyId: 'AKIAIOSFODNN7EXAMPLE',
  secretAccessKey: 'wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY',
};

const bytes = (text) => new TextEncoder().encode(text);

function bucket(t) {
  const state = { object: null, etags: 0, requests: [], exposeETag: true };

  t.mock.method(globalThis, 'fetch', async (url, init) => {
    const headers = { ...init.headers };
    state.requests.push({ url: String(url), ...init, headers });

    const respond = (status, body = null) =>
      new Response(body, {
        status,
        headers:
          state.exposeETag && state.object !== null && status === 200
            ? { ETag: state.object.etag }
            : {},
      });

    if (init.method === 'GET') {
      return state.object === null
        ? respond(404, '<Error><Code>NoSuchKey</Code></Error>')
        : respond(200, state.object.body);
    }

    const current = state.object?.etag;

    if (
      (headers['if-none-match'] === '*' && current !== undefined) ||
      (headers['if-match'] !== undefined && headers['if-match'] !== current)
    ) {
      return respond(412, '<Error><Code>PreconditionFailed</Code></Error>');
    }

    state.etags += 1;
    state.object = { body: init.body, etag: `"etag-${state.etags}"` };

    return respond(200);
  });

  return state;
}

test('signs a request as the AWS documentation example does', async () => {
  const { sign } = await adapter;

  const headers = await sign({
    method: 'GET',
    url: 'https://examplebucket.s3.amazonaws.com/test.txt',
    headers: { Range: 'bytes=0-9' },
    region: 'us-east-1',
    accessKeyId: options.accessKeyId,
    secretAccessKey: options.secretAccessKey,
    now: new Date('2013-05-24T00:00:00Z'),
  });

  assert.equal(
    headers.authorization,
    'AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request,' +
      'SignedHeaders=host;range;x-amz-content-sha256;x-amz-date,' +
      'Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41',
  );
});

test('reads nothing until a file exists, then the file and its version', async (t) => {
  const { s3 } = await adapter;
  const state = bucket(t);
  const remote = s3(options);

  assert.equal(await remote.read(), null);

  assert.equal(await remote.writeIfUnchanged(bytes('first'), null), '"etag-1"');
  assert.deepEqual(await remote.read(), { file: bytes('first'), version: '"etag-1"' });

  assert.equal(state.requests[0].cache, 'no-store');
});

test('writes only while the remote file is at the expected version', async (t) => {
  const { s3 } = await adapter;
  const state = bucket(t);
  const remote = s3(options);

  assert.equal(await remote.writeIfUnchanged(bytes('first'), null), '"etag-1"');
  assert.equal(await remote.writeIfUnchanged(bytes('again'), null), null);
  assert.equal(await remote.writeIfUnchanged(bytes('second'), '"etag-1"'), '"etag-2"');
  assert.equal(await remote.writeIfUnchanged(bytes('stale'), '"etag-1"'), null);
  assert.deepEqual((await remote.read()).file, bytes('second'));

  const [create, , update] = state.requests;

  assert.equal(create.headers['if-none-match'], '*');
  assert.equal(create.headers['if-match'], undefined);
  assert.equal(update.headers['if-match'], '"etag-1"');
  assert.match(
    update.headers.authorization,
    /SignedHeaders=host;if-match;x-amz-content-sha256;x-amz-date,/,
  );
  assert.equal(
    update.headers['x-amz-content-sha256'],
    createHash('sha256').update('second').digest('hex'),
  );
});

test('treats two conditional writes meeting as a rejected write', async (t) => {
  const { s3 } = await adapter;

  t.mock.method(
    globalThis,
    'fetch',
    async () =>
      new Response('<Error><Code>ConditionalRequestConflict</Code></Error>', {
        status: 409,
      }),
  );

  assert.equal(await s3(options).writeIfUnchanged(bytes('file'), '"etag-1"'), null);
});

test('reports other answers with their status and S3 error code', async (t) => {
  const { s3 } = await adapter;
  const remote = s3(options);

  t.mock.method(
    globalThis,
    'fetch',
    async () =>
      new Response('<Error><Code>SignatureDoesNotMatch</Code></Error>', { status: 403 }),
  );

  await assert.rejects(remote.read(), {
    message: 's3: GET failed with 403 SignatureDoesNotMatch',
  });
  await assert.rejects(remote.writeIfUnchanged(bytes('file'), null), {
    message: 's3: PUT failed with 403 SignatureDoesNotMatch',
  });

  // An object deleted since the last read must not be created again.
  t.mock.method(
    globalThis,
    'fetch',
    async () => new Response('<Error><Code>NoSuchKey</Code></Error>', { status: 404 }),
  );

  await assert.rejects(remote.writeIfUnchanged(bytes('file'), '"etag-1"'), {
    message: 's3: PUT failed with 404 NoSuchKey',
  });
});

test('fails when the bucket does not expose the ETag header', async (t) => {
  const { s3 } = await adapter;
  const state = bucket(t);
  const remote = s3(options);

  state.exposeETag = false;

  await assert.rejects(remote.writeIfUnchanged(bytes('file'), null), /add ETag to ExposeHeaders/);
  await assert.rejects(remote.read(), /add ETag to ExposeHeaders/);
});

test('sends the key encoded the way it is signed', async (t) => {
  const { s3 } = await adapter;
  const state = bucket(t);

  await s3({ ...options, url: "https://bucket.example/team files/it's (1).gz" }).read();

  assert.equal(state.requests[0].url, 'https://bucket.example/team%20files/it%27s%20%281%29.gz');
});

test('adds the session token of temporary credentials', async (t) => {
  const { s3 } = await adapter;
  const state = bucket(t);

  await s3({ ...options, sessionToken: 'token' }).read();

  const { headers } = state.requests[0];

  assert.equal(headers['x-amz-security-token'], 'token');
  assert.match(
    headers.authorization,
    /SignedHeaders=host;x-amz-content-sha256;x-amz-date;x-amz-security-token,/,
  );
});

test('requires the address, the region and the credentials', async () => {
  const { s3 } = await adapter;

  for (const name of ['url', 'region', 'accessKeyId', 'secretAccessKey']) {
    assert.throws(() => s3({ ...options, [name]: undefined }), {
      message: `s3: ${name} is required`,
    });
  }
});
