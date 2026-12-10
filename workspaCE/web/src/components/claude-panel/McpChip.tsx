

import { t, useLang } from '../../i18n/index.ts';

/** MCP-серверы сессии, как их сообщил CLI при старте (`mcp_servers` в init). */
export function McpChip({ servers }: { servers: { name: string; status: string }[] }) {
  useLang();
  const connected = servers.filter((s) => s.status === 'connected').length;
  const bad = connected < servers.length;
  return (
    <span
      className={`model-chip${bad ? ' mcp-bad' : ''}`}
      title={`${t('chat.mcp.title')}\n${servers.map((s) => `${s.name} — ${s.status}`).join('\n')}`}
    >
      MCP {connected}/{servers.length}
    </span>
  );
}
