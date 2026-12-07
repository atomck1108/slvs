

/** MCP-серверы сессии, как их сообщил CLI при старте (`mcp_servers` в init). */
export function McpChip({ servers }: { servers: { name: string; status: string }[] }) {
  const connected = servers.filter((s) => s.status === 'connected').length;
  const bad = connected < servers.length;
  return (
    <span
      className={`model-chip${bad ? ' mcp-bad' : ''}`}
      title={`MCP сессии:\n${servers.map((s) => `${s.name} — ${s.status}`).join('\n')}`}
    >
      MCP {connected}/{servers.length}
    </span>
  );
}
