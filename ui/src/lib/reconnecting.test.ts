import { afterEach, describe, expect, it, vi } from "vitest";

import { RECONNECT_MS, reconnecting } from "./reconnecting";

class FakeSocket {
  static made: FakeSocket[] = [];
  onclose: (() => void) | null = null;
  closed = false;
  constructor(readonly url: string) {
    FakeSocket.made.push(this);
  }
  close() {
    this.closed = true;
  }
}

describe("reconnecting", () => {
  afterEach(() => {
    FakeSocket.made = [];
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("sets up each socket it opens, says when one closes, and opens another a while later", () => {
    vi.useFakeTimers();
    vi.stubGlobal("WebSocket", FakeSocket);
    const setUp: unknown[] = [];
    const onclose = vi.fn();
    const connection = reconnecting("ws://here/", (socket) => setUp.push(socket), onclose);

    expect(setUp).toEqual([FakeSocket.made[0]]);
    expect(connection.socket()).toBe(FakeSocket.made[0]);
    FakeSocket.made[0]?.onclose?.();
    expect(onclose).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(RECONNECT_MS - 1);
    expect(FakeSocket.made).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(setUp).toEqual(FakeSocket.made);
    expect(connection.socket()).toBe(FakeSocket.made[1]);
  });

  it("once stopped, closes its socket and neither says so nor opens another", () => {
    vi.useFakeTimers();
    vi.stubGlobal("WebSocket", FakeSocket);
    const onclose = vi.fn();
    const connection = reconnecting("ws://here/", () => {}, onclose);

    connection.stop();
    expect(FakeSocket.made[0]?.closed).toBe(true);
    FakeSocket.made[0]?.onclose?.();
    vi.advanceTimersByTime(10 * RECONNECT_MS);
    expect(onclose).not.toHaveBeenCalled();
    expect(FakeSocket.made).toHaveLength(1);
    expect(connection.socket()).toBeNull();
  });

  it("stopped while waiting to open again, opens nothing more", () => {
    vi.useFakeTimers();
    vi.stubGlobal("WebSocket", FakeSocket);
    const connection = reconnecting("ws://here/", () => {});

    FakeSocket.made[0]?.onclose?.();
    connection.stop();
    vi.advanceTimersByTime(10 * RECONNECT_MS);
    expect(FakeSocket.made).toHaveLength(1);
  });
});
