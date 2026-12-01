const encoder = new TextEncoder();

const hex = (buffer) =>
  [...new Uint8Array(buffer)]
    .map((byte) => byte.toString(16).padStart(2, '0'))
    .join('');

const sha256 = async (data) => hex(await crypto.subtle.digest('SHA-256', data));

const hmac = async (key, text) =>
  crypto.subtle.sign(
    'HMAC',
    await crypto.subtle.importKey(
      'raw',
      key,
      { name: 'HMAC', hash: 'SHA-256' },
      false,
      ['sign'],
    ),
    encoder.encode(text),
  );

const encodePath = (pathname) =>
  pathname
    .split('/')
    .map((segment) =>
      encodeURIComponent(decodeURIComponent(segment)).replace(
        /[!'()*]/g,
        (char) => `%${char.charCodeAt(0).toString(16).toUpperCase()}`,
      ),
    )
    .join('/');

// `host` is signed but not returned: fetch sets it.
export async function sign({
  method,
  url,
  headers = {},
  body = new Uint8Array(),
  region,
  accessKeyId,
  secretAccessKey,
  sessionToken,
  now = new Date(),
}) {
  const { host, pathname } = new URL(url);
  const timestamp = now.toISOString().replace(/[-:]|\.\d{3}/g, '');
  const date = timestamp.slice(0, 8);

  const sent = {
    ...Object.fromEntries(
      Object.entries(headers).map(([name, value]) => [name.toLowerCase(), value]),
    ),
    'x-amz-content-sha256': await sha256(body),
    'x-amz-date': timestamp,
    ...(sessionToken === undefined ? {} : { 'x-amz-security-token': sessionToken }),
  };

  const signed = Object.entries({ ...sent, host }).sort(([a], [b]) =>
    a < b ? -1 : 1,
  );
  const names = signed.map(([name]) => name).join(';');

  const canonical = [
    method,
    encodePath(pathname),
    '',
    ...signed.map(([name, value]) => `${name}:${String(value).trim().replace(/\s+/g, ' ')}`),
    '',
    names,
    sent['x-amz-content-sha256'],
  ].join('\n');

  const scope = `${date}/${region}/s3/aws4_request`;
  const toSign = [
    'AWS4-HMAC-SHA256',
    timestamp,
    scope,
    await sha256(encoder.encode(canonical)),
  ].join('\n');

  let key = encoder.encode(`AWS4${secretAccessKey}`);

  for (const part of [date, region, 's3', 'aws4_request']) {
    key = await hmac(key, part);
  }

  return {
    ...sent,
    authorization: `AWS4-HMAC-SHA256 Credential=${accessKeyId}/${scope},SignedHeaders=${names},Signature=${hex(await hmac(key, toSign))}`,
  };
}

const failure = async (action, response) => {
  const code = (await response.text()).match(/<Code>([^<]+)<\/Code>/)?.[1];

  return new Error(
    `s3: ${action} failed with ${response.status}${code === undefined ? '' : ` ${code}`}`,
  );
};

const version = (response) => {
  const etag = response.headers.get('ETag');

  if (etag === null) {
    throw new Error(
      "s3: the response has no ETag; add ETag to ExposeHeaders in the bucket's CORS rules",
    );
  }

  return etag;
};

export function s3({ url, region, accessKeyId, secretAccessKey, sessionToken }) {
  for (const [name, value] of Object.entries({
    url,
    region,
    accessKeyId,
    secretAccessKey,
  })) {
    if (typeof value !== 'string' || value === '') {
      throw new Error(`s3: ${name} is required`);
    }
  }

  const target = new URL(url);
  target.pathname = encodePath(target.pathname);

  const request = async (method, headers, body) =>
    fetch(target, {
      method,
      body,
      cache: 'no-store',
      headers: await sign({
        method,
        url: target,
        headers,
        body,
        region,
        accessKeyId,
        secretAccessKey,
        sessionToken,
      }),
    });

  return {
    async read() {
      const response = await request('GET');

      if (response.status === 404) {
        return null;
      }

      if (!response.ok) {
        throw await failure('GET', response);
      }

      return {
        file: new Uint8Array(await response.arrayBuffer()),
        version: version(response),
      };
    },

    async writeIfUnchanged(file, expected) {
      const response = await request(
        'PUT',
        expected === null ? { 'if-none-match': '*' } : { 'if-match': expected },
        file,
      );

      // 409 is two conditional writes meeting; one of them went through.
      if (response.status === 412 || response.status === 409) {
        return null;
      }

      if (!response.ok) {
        throw await failure('PUT', response);
      }

      return version(response);
    },
  };
}
