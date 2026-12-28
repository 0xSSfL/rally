/**
 * Tiled threads: the route thread is the primary tile; extra threads open
 * beside it in a grid (2-up from 1160px window width, more as the window
 * widens, hard cap 6 total). The cap is honest: asking for a tile the
 * window cannot fit is refused with the numbers, and tiles that no longer
 * fit after a shrink are kept in the persisted layout but reported hidden
 * instead of being squeezed unreadably narrow or silently dropped.
 *
 * Pure layout logic lives here so it is unit-testable; routes/__root.tsx
 * owns rendering, focus and the open-tile event listener. The sidebar and
 * command palette ask for a tile through {@link requestOpenThreadTile}
 * (a window event, the same pattern as the composer's terminal toggle),
 * so neither needs layout state threaded through its props.
 */

export const THREAD_TILES_STORAGE_KEY = "rally.threadTiles.v1";
export const OPEN_THREAD_TILE_EVENT = "rally:open-thread-tile";
/** Absolute ceiling, however wide the window gets. */
export const MAX_TILES = 6;
/** First width at which a second thread fits beside the primary. */
export const TWO_UP_MIN_WIDTH = 1160;
/** Each further tile needs this much extra window width. */
export const TILE_WIDTH_STEP = 440;

export interface TileLayout {
  /** Extra tile session ids, in display order (primary comes from the route). */
  tiles: string[];
  /** Focused session id (primary or a tile), or null for the primary. */
  focused: string | null;
}

export const EMPTY_TILE_LAYOUT: TileLayout = { tiles: [], focused: null };

/** How many threads (primary + tiles) fit at a window width. 1..6. */
export function maxTilesForWidth(width: number): number {
  if (!Number.isFinite(width) || width < TWO_UP_MIN_WIDTH) return 1;
  const extra = Math.floor((width - TWO_UP_MIN_WIDTH) / TILE_WIDTH_STEP);
  return Math.min(MAX_TILES, 2 + extra);
}

/** Width needed to fit `count` threads; Infinity beyond the hard cap. */
export function widthForTiles(count: number): number {
  if (count <= 1) return 0;
  if (count > MAX_TILES) return Number.POSITIVE_INFINITY;
  return TWO_UP_MIN_WIDTH + (count - 2) * TILE_WIDTH_STEP;
}

/** Grid shape for a total thread count: 2 side by side, 3–4 as 2×2, 5–6 as 3×2. */
export function tileGrid(count: number): { columns: number; rows: number } {
  const total = Math.max(1, Math.min(MAX_TILES, Math.floor(count) || 1));
  if (total <= 2) return { columns: total, rows: 1 };
  if (total <= 4) return { columns: 2, rows: 2 };
  return { columns: 3, rows: 2 };
}

export type AddTileResult =
  | { ok: true; layout: TileLayout; alreadyOpen: boolean }
  | { ok: false; layout: TileLayout; reason: "cap" | "primary"; message: string };

/**
 * Add a tile beside `primaryId` at the given window width. Refusals carry
 * a user-facing message with the real numbers instead of failing silently.
 */
export function addTile(
  layout: TileLayout,
  sessionId: string,
  primaryId: string | undefined,
  width: number,
): AddTileResult {
  if (sessionId === primaryId) {
    return {
      ok: false,
      layout: { ...layout, focused: sessionId },
      reason: "primary",
      message: "That thread is already the main tile.",
    };
  }
  if (layout.tiles.includes(sessionId)) {
    return { ok: true, layout: { ...layout, focused: sessionId }, alreadyOpen: true };
  }
  const cap = maxTilesForWidth(width);
  if (layout.tiles.length + 1 >= cap) {
    const needed = widthForTiles(layout.tiles.length + 2);
    return {
      ok: false,
      layout,
      reason: "cap",
      message:
        cap >= MAX_TILES
          ? `At most ${MAX_TILES} threads tile at once. Close a tile first.`
          : `This window fits ${cap} thread${cap === 1 ? "" : "s"} side by side. ` +
            `Widen it to ${needed}px to open another tile.`,
    };
  }
  return {
    ok: true,
    layout: { tiles: [...layout.tiles, sessionId], focused: sessionId },
    alreadyOpen: false,
  };
}

/** Close a tile; focus falls back to the primary when the focused tile closes. */
export function removeTile(layout: TileLayout, sessionId: string): TileLayout {
  return {
    tiles: layout.tiles.filter((id) => id !== sessionId),
    focused: layout.focused === sessionId ? null : layout.focused,
  };
}

/**
 * Reconcile a layout with the current primary and the sessions that still
 * exist: the primary never duplicates as a tile, deleted threads drop out,
 * duplicates collapse. Width is deliberately not applied here — overflow
 * tiles stay in the layout and are reported by {@link visibleTiles}.
 */
export function pruneLayout(
  layout: TileLayout,
  primaryId: string | undefined,
  knownIds?: ReadonlySet<string>,
): TileLayout {
  const seen = new Set<string>();
  const tiles = layout.tiles.filter((id) => {
    if (id === primaryId || seen.has(id)) return false;
    if (knownIds && knownIds.size > 0 && !knownIds.has(id)) return false;
    seen.add(id);
    return true;
  });
  const focused =
    layout.focused && (layout.focused === primaryId || tiles.includes(layout.focused))
      ? layout.focused
      : null;
  if (tiles.length === layout.tiles.length && focused === layout.focused) return layout;
  return { tiles, focused };
}

/** Tiles that fit at this width, plus how many are held back by the cap. */
export function visibleTiles(
  layout: TileLayout,
  width: number,
): { visible: string[]; hidden: number } {
  const slots = Math.max(0, maxTilesForWidth(width) - 1);
  return {
    visible: layout.tiles.slice(0, slots),
    hidden: Math.max(0, layout.tiles.length - slots),
  };
}

/** Minimal tile element surface {@link renderedTileSessionIds} needs. */
export interface TileElementLike {
  getAttribute(name: string): string | null;
  getClientRects(): { length: number };
}

/**
 * Session ids of the tiles actually rendered right now, read from the
 * live DOM (`data-tile-id`, set by the root layout on the primary
 * cell and by ThreadTile on each extra tile). This is the ground
 * truth for "on screen": width-hidden overflow tiles are not
 * rendered at all, a still-loading tile has no element yet, and a
 * `display: none` subtree reports no client rects — none of those
 * count as visible. Duplicates and empty ids collapse.
 */
export function renderedTileSessionIds(
  doc: Pick<Document, "querySelectorAll"> = document,
): string[] {
  const ids: string[] = [];
  for (const element of doc.querySelectorAll("[data-tile-id]")) {
    const tile = element as unknown as TileElementLike;
    const id = tile.getAttribute("data-tile-id");
    if (!id || ids.includes(id)) continue;
    if (tile.getClientRects().length === 0) continue;
    ids.push(id);
  }
  return ids;
}

/**
 * Whether `sessionId`'s thread is on screen: it is the route
 * (primary) thread, or it is visible in a rendered tile beside it.
 * The sound `background` rule treats both as watched, so a turn
 * finishing in a visible tile does not ding at the person looking
 * at it. An unknown/absent session is never watched. Pure.
 */
export function sessionIsWatched(
  sessionId: string | undefined,
  primaryId: string | undefined,
  renderedTileIds: readonly string[],
): boolean {
  if (!sessionId) return false;
  return sessionId === primaryId || renderedTileIds.includes(sessionId);
}

/**
 * Move tile focus through [primary, ...visibleTiles] with wraparound.
 * Returns the newly focused session id (the primary when nothing tiles).
 */
export function cycleTileFocus(
  layout: TileLayout,
  primaryId: string,
  width: number,
  direction: 1 | -1,
): TileLayout {
  const order = [primaryId, ...visibleTiles(layout, width).visible];
  const current = layout.focused ? order.indexOf(layout.focused) : 0;
  const from = current >= 0 ? current : 0;
  const next = order[(from + direction + order.length) % order.length] ?? primaryId;
  return { ...layout, focused: next };
}

export function parseTileLayout(raw: string | null): TileLayout {
  if (!raw) return EMPTY_TILE_LAYOUT;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object") return EMPTY_TILE_LAYOUT;
    const record = parsed as Record<string, unknown>;
    const tiles = Array.isArray(record.tiles)
      ? record.tiles.filter((id): id is string => typeof id === "string" && id.length > 0)
      : [];
    const focused = typeof record.focused === "string" ? record.focused : null;
    return pruneLayout({ tiles: tiles.slice(0, MAX_TILES - 1), focused }, undefined);
  } catch {
    return EMPTY_TILE_LAYOUT;
  }
}

export function loadTileLayout(): TileLayout {
  try {
    return parseTileLayout(window.localStorage.getItem(THREAD_TILES_STORAGE_KEY));
  } catch {
    return EMPTY_TILE_LAYOUT;
  }
}

export function saveTileLayout(layout: TileLayout): void {
  try {
    window.localStorage.setItem(THREAD_TILES_STORAGE_KEY, JSON.stringify(layout));
  } catch {
    // Storage can be unavailable; the layout still applies this session.
  }
}

/** Ask the root layout to open a thread as a tile (sidebar / palette hook). */
export function requestOpenThreadTile(sessionId: string): void {
  window.dispatchEvent(
    new CustomEvent(OPEN_THREAD_TILE_EVENT, { detail: { sessionId } }),
  );
}

export function openTileSessionId(event: Event): string | null {
  const detail = (event as CustomEvent<{ sessionId?: unknown }>).detail;
  return typeof detail?.sessionId === "string" && detail.sessionId.length > 0
    ? detail.sessionId
    : null;
}
