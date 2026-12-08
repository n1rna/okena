/** Token counts as the desktop shows them: exact under 1000, else k / M / B. */
export function formatTokens(tokens: number): string {
  if (tokens < 1000) return String(tokens);
  for (const [unit, size] of [["k", 1e3], ["M", 1e6], ["B", 1e9]] as const) {
    const value = tokens / size;
    if (value < 999.5 || unit === "B") {
      return `${value < 99.95 ? value.toFixed(1) : Math.round(value)}${unit}`;
    }
  }
  return String(tokens);
}

export function formatCost(usd: number): string {
  return usd < 0.01 ? "<$0.01" : `$${usd.toFixed(2)}`;
}

/** "just now", "3m", "2h", "5d": how long ago `at` (Unix ms) was. */
export function formatAgo(at: number, now: number = Date.now()): string {
  const seconds = Math.max(0, Math.floor((now - at) / 1000));
  if (seconds < 60) return "just now";
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return `${hours}h`;
  return `${Math.floor(hours / 24)}d`;
}

/** "45s", "3m 20s", "1h 4m" */
export function formatDuration(ms: number): string {
  const seconds = Math.max(0, Math.round(ms / 1000));
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ${seconds % 60}s`;
  return `${Math.floor(minutes / 60)}h ${minutes % 60}m`;
}

/** One line, clipped: for text an agent wrote that has to fit a row. */
export function snippet(text: string, max = 120): string {
  const line = text.replace(/\s+/g, " ").trim();
  return line.length > max ? `${line.slice(0, max - 1)}…` : line;
}

/**
 * A URL safe to put in a link, or `undefined`. Agents and task backends supply
 * these, and only web links are followed: a `javascript:` URL must not run.
 */
export function safeHref(url: string | null | undefined): string | undefined {
  if (!url) return undefined;
  const lower = url.trim().toLowerCase();
  return lower.startsWith("https://") || lower.startsWith("http://") ? url.trim() : undefined;
}
