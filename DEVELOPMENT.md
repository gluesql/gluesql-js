## 🚴 Usage

### Setup
Enable `opt-level = "s"` option
```
# ref. https://github.com/rustwasm/wasm-pack/issues/1111
# enable this only for gluesql-js build
[profile.release]
opt-level = "s"
```

### Build
```
# browser module, webpack and rollup
wasm-pack build --no-pack --target web --no-typescript --release --out-dir ./dist_web

# nodejs
npm run build:node
```

### 🔬 Test in Headless Browsers with `wasm-pack test`
```
wasm-pack test --headless --firefox --chrome
```

### Team tests against an S3-compatible server
`npm run test:browser` keeps the remote file of the team tests in the page.
With `TEAM_S3_BUCKET` set, it runs them a second time through
`gluesql/opfs/team/s3`. The server has to enforce conditional writes and
expose `ETag` to the page; the tests create the bucket.
```
docker run --detach --publish 127.0.0.1:8333:8333 \
  --env AWS_ACCESS_KEY_ID=gluesql --env AWS_SECRET_ACCESS_KEY=gluesql-test-only \
  chrislusf/seaweedfs:4.56 mini -dir=/data

TEAM_S3_BUCKET=http://127.0.0.1:8333/gluesql-team \
TEAM_S3_ACCESS_KEY_ID=gluesql TEAM_S3_SECRET_ACCESS_KEY=gluesql-test-only \
npm run test:browser
```
