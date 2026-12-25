/**
 * Thin wrapper around the server's `GET /api/event` SSE stream.
 * Frames are `data: {json}` (no `event:` line), so `onmessage` is sufficient.
 */
export interface RallyEvent {
  type: string;
  id?: string | null;
  data?: unknown;
  [key: string]: unknown;
}

export type ConnectionListener = (connected: boolean) => void;

export class EventStream {
  private source: EventSource | null = null;
  private retryTimer: number | null = null;
  private disposed = false;

  constructor(
    private readonly url: string,
    private readonly onEvent: (event: RallyEvent) => void,
    private readonly onConnectionChange?: ConnectionListener,
  ) {}

  connect(): void {
    if (this.disposed || this.source !== null) return;

    const source = new EventSource(this.url);
    this.source = source;

    source.onopen = () => this.onConnectionChange?.(true);

    source.onmessage = (message: MessageEvent<string>) => {
      try {
        const payload: unknown = JSON.parse(message.data);
        if (typeof payload === "object" && payload !== null && "type" in payload) {
          this.onEvent(payload as RallyEvent);
        }
      } catch {
        // Ignore malformed / non-JSON events; the stream stays alive.
      }
    };

    source.onerror = () => {
      this.onConnectionChange?.(false);
      source.close();
      this.source = null;
      if (!this.disposed && this.retryTimer === null) {
        this.retryTimer = window.setTimeout(() => {
          this.retryTimer = null;
          this.connect();
        }, 3000);
      }
    };
  }

  disconnect(): void {
    this.disposed = true;
    if (this.retryTimer !== null) {
      window.clearTimeout(this.retryTimer);
      this.retryTimer = null;
    }
    this.source?.close();
    this.source = null;
  }
}
