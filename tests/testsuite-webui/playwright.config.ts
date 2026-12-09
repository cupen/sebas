import os from 'node:os'
import path from 'node:path'
import { defineConfig, devices } from '@playwright/test'

// Repo root (config lives at tests/testsuite-webui/).
export const REPO_ROOT = path.resolve(import.meta.dirname, '../..')

// The harness script publishes its throwaway sandbox dir here; the
// keep-on-fail reporter reads it to preserve the scene on failure.
process.env.TESTSUITE_SCENE_FILE ||= path.join(os.tmpdir(), 'sebas-testsuite-webui-scene-9899')

export const WEBUI_PORT = 9899
const VITE_PORT = 5294

export default defineConfig({
  testDir: './tests',
  // 单进程装配（主套件）：harness 拉起一个 `sebas -c <config> --host --port`
  // 进程（web UI 进程内，无登录/鉴权、无独立 router/watchdog），前端是 Vite
  // dev server 代理到该进程。其余装配各自忽略：
  // - playwright.native.config.ts（端口 9894 + TESTSUITE_NATIVE=1）跑 native
  //   场景模型旅程（fake-provider 上游）；
  // - playwright.dead-core.config.ts（端口 9895 + TESTSUITE_ALLOW_CORE_DEATH=1）
  //   跑 SIGKILL 唯一进程的降级旅程（在本沙箱会杀死共享服务）；
  // - playwright.react.config.ts（端口 9893）另跑 React 入口旅程（react-*.spec
  //   在主配置也可直接回归）。
  testIgnore: [
    // 鉴权形态（restore-webui-auth）各自的装配：
    // - auth.spec.ts / users-admin.spec.ts / qa-round14-rbac.spec.ts /
    //   qa-round7-ws-auth.spec.ts 归 playwright.auth.config.ts（端口 9898 +
    //   TESTSUITE_AUTH=rbac + 沙箱内预置 root）——主沙箱是 off 形态，零用户，
    //   登录必 401；
    // - react-auth.spec.ts 归 playwright.react-auth.config.ts（端口 9892）；
    // - token.spec.ts 归 playwright.token.config.ts（端口 9891 +
    //   TESTSUITE_AUTH=token，且必须直连工作台进程才能换发 `/?token=` cookie）。
    /(^|\/)auth\.spec\.ts$/,
    /users-admin\.spec\.ts$/,
    /qa-round14-rbac\.spec\.ts$/,
    /qa-round7-ws-auth\.spec\.ts$/,
    /react-auth\.spec\.ts$/,
    /(^|\/)token\.spec\.ts$/,
    /singleprocess-dead-core\.spec\.ts/,
    /test-model-scenarios\.spec\.ts/,
    // qa-round8-native 与 test-model-scenarios 同名单（fix-webui-qa-round8
    // 2.3：native 转录/影子队列旅程只在 TESTSUITE_NATIVE=1 姿态成立，主
    // 沙箱 native 不可用，createSession(agent:'native') 409）。
    /qa-round8-native\.spec\.ts/,
    // tool-call-fold 的确定性基座是 native 场景模型（test/tool-use /
    // test/tools-parallel，见 playwright.native.config.ts）；主沙箱切到场景
    // 模型即 409，旅程会在第一行 setModel 就红，归 native config。
    /tool-call-fold\.spec\.ts/,
  ],
  timeout: 30_000,
  retries: 1,
  workers: 1,
  // collect-json 只写机器可读结果（add-testsuite-report），keep-on-fail 仍是
  // 沙箱 keep/clean 的唯一权威，两者并列互不干扰。
  reporter: [['list'], ['./tests/reporters/keep-on-fail.ts'], ['./tests/reporters/collect-json.ts']],
  use: {
    baseURL: `http://127.0.0.1:${VITE_PORT}`,
    headless: true,
    trace: 'on-first-retry',
  },
  webServer: [
    {
      command: 'invoke testsuite-webui-server',
      url: `http://127.0.0.1:${WEBUI_PORT}/health`,
      cwd: REPO_ROOT,
      timeout: 120_000,
      // TESTSUITE_REUSE=1 lets a kept scene (TESTSUITE_KEEP=1 debugging flow) be reused.
      reuseExistingServer: process.env.TESTSUITE_REUSE === '1',
    },
    {
      command: `pnpm --dir crates/sebas-webui/frontend exec vite --host 127.0.0.1 --port ${VITE_PORT} --strictPort`,
      env: {
        ...process.env,
        SEBAS_WEBUI_BACKEND: `http://127.0.0.1:${WEBUI_PORT}`,
      },
      url: `http://127.0.0.1:${VITE_PORT}/`,
      cwd: REPO_ROOT,
      timeout: 120_000,
      reuseExistingServer: process.env.TESTSUITE_REUSE === '1',
    },
  ],
  projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'] } }],
})
