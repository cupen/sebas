import { Card, Typography } from 'antd'
import { Brand } from './LoginView.js'
import styles from './auth.module.css'

/**
 * `auth = "token"` 且尚未换得会话 cookie 时的提示页（restore-webui-auth）。
 * 令牌只经 `GET /?token=<SEBAS_WEBUI_TOKEN>` 呈递：服务端换发 HttpOnly
 * cookie，之后 API 与 `/ws` 一律凭 cookie 通行——因此这里**没有粘贴框**、
 * 不发起任何受保护请求、也不建 WS 连接。
 */
export function TokenHintView() {
  const origin =
    typeof window === 'undefined' ? 'http://<host>' : window.location.origin
  return (
    <div className={styles.screen}>
      <Card className={styles.card} variant="borderless">
        <Brand />
        <Typography.Title level={4} className={styles.title}>
          需要访问令牌
        </Typography.Title>
        <Typography.Paragraph type="secondary">
          本实例以令牌模式运行。请用带令牌的地址打开本页，服务端会换发会话
          cookie，之后无需再带令牌：
        </Typography.Paragraph>
        <Typography.Paragraph className={styles.code} data-testid="token-hint-url">
          {`${origin}/?token=<SEBAS_WEBUI_TOKEN>`}
        </Typography.Paragraph>
        <Typography.Paragraph type="secondary">
          令牌取自服务进程的 <code>SEBAS_WEBUI_TOKEN</code> 环境变量。
        </Typography.Paragraph>
      </Card>
    </div>
  )
}
