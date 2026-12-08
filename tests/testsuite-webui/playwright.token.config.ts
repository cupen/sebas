import os from 'node:os'
import path from 'node:path'
import { defineConfig, devices } from '@playwright/test'

// Local REPO_ROOT on purpose: importing it from ./playwright.config would
// execute that module's TESTSUITE_SCENE_FILE default (port 9899) as a side
// effect and pin the wrong scene pointer for this assembly.
const REPO_ROOT = path.resolve(import.meta.dirname, '../..')

/**
 * token 形态（restore-webui-auth）：`TESTSUITE_AUTH=token` → the sandbox comes
 * up on port 9891 with a pinned `SEBAS_WEBUI_TOKEN` (no user store at all).
 *
 * **No Vite dev server here, on purpose**: token mode mints its HttpOnly
 * session cookie on `GET /?token=<SEBAS_WEBUI_TOKEN>` — a request to the
 * SERVER root. A Vite dev server would answer `/` itself and the exchange
 * would never happen, so `baseURL` points straight at the workbench process
 * (same assembly shape as `playwright.native.config.ts`) and the binary serves
 * the baked `frontend/dist`.
 */
export const TOKEN_WEBUI_PORT = 9891

process.env.TESTSUITE_AUTH = 'token'
// The harness pins `SEBAS_WEBUI_TOKEN` from this value and DROPS any inherited
// one — an operator's real token must never reach a test sandbox.
process.env.TESTSUITE_TOKEN ||= 'sebas-testsuite-token'
process.env.TESTSUITE_WEBUI_PORT ||= String(TOKEN_WEBUI_PORT)
process.env.TESTSUITE_SCENE_FILE ||= path.join(os.tmpdir(), 'sebas-testsuite-webui-scene-9891')

export default defineConfig({
  testDir: './tests',
  testMatch: /(^|\/)token\.spec\.ts$/,
  timeout: 45_000,
  retries: 0,
  workers: 1,
  reporter: [['list'], ['./tests/reporters/keep-on-fail.ts'], ['./tests/reporters/collect-json.ts']],
  use: {
    baseURL: `http://127.0.0.1:${TOKEN_WEBUI_PORT}`,
    headless: true,
    trace: 'retain-on-failure',
  },
  webServer: {
    command: 'invoke testsuite-webui-server',
    env: {
      ...process.env,
      TESTSUITE_PORT: String(TOKEN_WEBUI_PORT),
      TESTSUITE_AUTH: 'token',
      TESTSUITE_SCENE_FILE: process.env.TESTSUITE_SCENE_FILE!,
    },
    url: `http://127.0.0.1:${TOKEN_WEBUI_PORT}/health`,
    cwd: REPO_ROOT,
    timeout: 120_000,
    reuseExistingServer: process.env.TESTSUITE_REUSE === '1',
  },
  projects: [{ name: 'chromium-token', use: { ...devices['Desktop Chrome'] } }],
})
