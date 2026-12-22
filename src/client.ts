import { invoke, isTauri } from "@tauri-apps/api/core";
import type { Snapshot, DailyView } from "./model.ts";
import { indexName, isUs } from "./model.ts";
import usNames from "./us-names.json";
export const desktop = isTauri();
let preview: Snapshot = {
  watchlist: ["t00", "2330", "0050"],
  dailySummaries: {},
  intraday: {},
  settings: {
    appearance: "small",
    paused: false,
    refreshSeconds: 15,
    alwaysOnTop: true,
  },
  quotes: {},
  rules: [],
  events: [],
  demo: true,
  error: null,
  lastFetch: null,
  nextPoll: 0,
  marketOpen: true,
  now: Date.now(),
  revision: 0,
};
const old = localStorage.getItem("smallstocks-preview");
if (!desktop && old) {
  try {
    preview = JSON.parse(old);
  } catch {
    /* Preview settings may be discarded. */
  }
}
/** Preview quotes: [price, yesterday's close, phase of the drawn lines]. The first three are the
 *  desktop demo's own numbers at the moment its 2330 alert fires (core.rs demo_quotes). */
const previewQuote = (c: string): [number, number, number] =>
  c === "t00"
    ? [23864.46, 24000, 0]
    : c === "2330"
      ? [998, 1010, 1.5]
      : c === "0050"
        ? [59.45, 60, 0.8]
        : [1015, 1005, 2.2];
export async function request(
  tool: string,
  args: Record<string, unknown> = {},
): Promise<Snapshot> {
  if (desktop) return invoke<Snapshot>("core_request", { tool, args });
  if (tool === "set_settings") Object.assign(preview.settings, args);
  if (tool === "set_watchlist") {
    // Taiwan first, then US, as core.rs keeps it.
    const symbols = args.symbols as string[];
    preview.watchlist = [
      ...symbols.filter((c) => !isUs(c)),
      ...symbols.filter(isUs),
    ];
  }
  if (tool === "upsert_rule") {
    const id = (args.id as string) ?? crypto.randomUUID();
    preview.rules = preview.rules.filter((r) => r.id !== id);
    preview.rules.push({
      id,
      ...args,
      firedDay: null,
    } as unknown as Snapshot["rules"][number]);
  }
  if (tool === "add_setup") {
    // Preview only: no validation here (core.rs does it on the desktop).
    const symbols = [...preview.watchlist];
    for (const c of args.symbols as string[])
      if (!symbols.includes(c)) symbols.push(c);
    preview.watchlist = [
      ...symbols.filter((c) => !isUs(c)),
      ...symbols.filter(isUs),
    ];
    for (const r of args.rules as Record<string, unknown>[])
      preview.rules.push({
        id: crypto.randomUUID(),
        enabled: true,
        ...r,
        firedDay: null,
      } as unknown as Snapshot["rules"][number]);
  }
  if (tool === "delete_rule")
    preview.rules = preview.rules.filter((r) => r.id !== args.id);
  preview.now = Date.now();
  if (tool !== "get_status") preview.revision++;
  for (const c of preview.watchlist) {
    const [p, previous] = previewQuote(c);
    preview.quotes[c] = {
      symbol: c,
      name:
        indexName(c) ||
        (c === "2330" ? "台積電" : c === "0050" ? "元大台灣50" : "示範標的"),
      price: p,
      previous,
      bid: p - 0.5,
      ask: p + 0.5,
      changePercent: (p / previous - 1) * 100,
      sourceAt: preview.now,
      receivedAt: preview.now,
      date: "",
      source: "合成示範資料",
    };
  }
  preview.lastFetch = preview.now;
  preview.dailySummaries ??= {};
  preview.intraday ??= {};
  for (const c of preview.watchlist) {
    preview.dailySummaries[c] = await daily(
      c,
      new Date().toISOString().slice(0, 7),
    );
    const start = new Date(preview.now);
    start.setHours(9, 0, 0, 0);
    const [last, from, phase] = previewQuote(c);
    preview.intraday[c] = {
      series: {
        symbol: c,
        date: preview.now.toString(),
        source: "合成示範分鐘線",
        fetchedAt: preview.now,
        partial: false,
        points: Array.from({ length: 271 }, (_, i) => ({
          at: start.getTime() + i * 60000,
          price:
            from +
            (last - from) * (i / 270) +
            from *
              0.006 *
              (Math.sin(i / (19 + 6 * phase) + 5 * phase) +
                0.4 * Math.sin(i / (6.5 + 2 * phase) + 11 * phase) +
                0.22 *
                  Math.sin(i / 2.9 + 17 * phase) *
                  Math.cos(i / 13 + 3 * phase) +
                0.14 * Math.sin(i / 1.7 + 23 * phase)) *
              (1 - (i / 270) ** 6),
        })),
      },
      pending: false,
      error: null,
      demo: true,
    };
  }
  localStorage.setItem("smallstocks-preview", JSON.stringify(preview));
  return structuredClone(preview);
}
export async function daily(symbol: string, month: string): Promise<DailyView> {
  if (desktop)
    return invoke("core_request", {
      tool: "get_daily_history",
      args: { symbol, month },
    });
  const days = [];
  const [y, m] = month.split("-").map(Number);
  const today = new Date().toISOString().slice(0, 10);
  const [, base, phase] = previewQuote(symbol);
  const closeOn = (d: number) =>
    Number(
      (
        base *
        (1 +
          0.02 * Math.sin(d / 4 + 4 * phase) +
          0.008 * Math.sin(d * 1.7 + 9 * phase))
      ).toFixed(2),
    );
  let previous = closeOn(0);
  for (let d = 1; d <= 31; d++) {
    const date = new Date(Date.UTC(y!, m! - 1, d));
    const key = date.toISOString().slice(0, 10);
    if (
      date.getUTCMonth() !== m! - 1 ||
      [0, 6].includes(date.getUTCDay()) ||
      key > today
    )
      continue;
    const close = closeOn(d);
    days.push({
      date: key,
      open: previous,
      high: Math.max(close, previous) + base * 0.005,
      low: Math.min(close, previous) - base * 0.006,
      close,
      change: close - previous,
      changePercent: (close / previous - 1) * 100,
      volume: 1000000 + d * 10000,
      volumeUnit: "股",
    });
    previous = close;
  }
  return {
    symbol,
    days,
    sources: ["合成示範資料"],
    fetchedAt: Date.now(),
    pending: false,
    error: null,
    demo: true,
  };
}
export async function search(
  query: string,
): Promise<{ symbol: string; name: string; market?: "tw" | "us" }[]> {
  if (desktop) return invoke("search_stocks", { query });
  const q = query.trim();
  const named = [...usNames.indices, ...usNames.stocks]
    .filter(
      (e) =>
        e.names.some((n) => n.includes(q)) ||
        e.symbol.replace("^", "") === q.toUpperCase().replace("^", ""),
    )
    .map((e) => ({
      symbol: e.symbol,
      name: e.names.includes(q) ? q : e.names[0]!,
      market: "us" as const,
    }));
  return [
    ...[
      { symbol: "2330", name: "台積電" },
      { symbol: "0050", name: "元大台灣50" },
      { symbol: "6488", name: "環球晶" },
    ].filter((r) => r.name.includes(q) || r.symbol.includes(q)),
    ...named,
  ];
}
