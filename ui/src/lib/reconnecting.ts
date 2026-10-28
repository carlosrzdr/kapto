/** How long to wait before opening a socket again after it closed. */
export const RECONNECT_MS = 2000;

/** A socket opened again whenever it closes. */
export interface Reconnecting {
  /** The socket now, open or opening; null once stopped. */
  socket: () => WebSocket | null;
  /** Closes it, for good. */
  stop: () => void;
}

/**
 * Opens a WebSocket to `url`, and again a while after each time it closes,
 * e.g. while Kapto restarts, until stopped. `setup` gives each new socket
 * its handlers; `onclose` hears each close but the last.
 */
export function reconnecting(url: string | URL, setup: (socket: WebSocket) => void, onclose?: () => void): Reconnecting {
  let socket: WebSocket | null = null;
  let retry: ReturnType<typeof setTimeout> | undefined;
  let stopped = false;
  const open = () => {
    const opened = new WebSocket(url);
    socket = opened;
    setup(opened);
    opened.onclose = () => {
      if (stopped) {
        return;
      }
      onclose?.();
      retry = setTimeout(open, RECONNECT_MS);
    };
  };
  open();
  return {
    socket: () => (stopped ? null : socket),
    stop: () => {
      stopped = true;
      clearTimeout(retry);
      socket?.close();
    },
  };
}
