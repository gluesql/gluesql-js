const { defineConfig, devices } = require('@playwright/test');

const {
  TEAM_S3_BUCKET: bucket,
  TEAM_S3_REGION: region = 'us-east-1',
  TEAM_S3_ACCESS_KEY_ID: accessKeyId,
  TEAM_S3_SECRET_ACCESS_KEY: secretAccessKey,
} = process.env;

module.exports = defineConfig({
  testDir: './tests/browser',
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 2 : 0,
  use: {
    baseURL: 'http://127.0.0.1:8765',
  },
  projects: [
    {
      name: 'chromium',
      use: { ...devices['Desktop Chrome'] },
    },
    ...(bucket === undefined
      ? []
      : [
          {
            name: 'team-s3',
            testMatch: 'team.spec.js',
            use: {
              ...devices['Desktop Chrome'],
              s3: { bucket, region, accessKeyId, secretAccessKey },
            },
          },
        ]),
  ],
  webServer: {
    command: 'python3 -m http.server 8765 --bind 127.0.0.1',
    url: 'http://127.0.0.1:8765/',
    reuseExistingServer: !process.env.CI,
  },
});
