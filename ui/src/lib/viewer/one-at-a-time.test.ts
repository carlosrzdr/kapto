import { describe, expect, it, vi } from "vitest";

import { OneAtATime } from "./one-at-a-time";

/** A promise and the function that ends it. */
function pending(): { promise: Promise<void>; end: () => void } {
  let end = () => {};
  const promise = new Promise<void>((resolve) => (end = resolve));
  return { promise, end };
}

describe("OneAtATime", () => {
  it("starts no more for a key while its work is on its way, and calls back once it ends", async () => {
    const going = new OneAtATime<number>();
    const first = pending();
    const after = vi.fn();

    expect(going.start(1, () => first.promise, after)).toBe(true);
    const more = vi.fn(() => Promise.resolve());
    expect(going.start(1, more, after)).toBe(false);
    expect(more).not.toHaveBeenCalled();
    expect(after).not.toHaveBeenCalled();

    first.end();
    await first.promise;
    await Promise.resolve();
    expect(after).toHaveBeenCalledTimes(1);
    expect(going.start(1, more, after)).toBe(true);
    expect(more).toHaveBeenCalledTimes(1);
  });

  it("keeps each key's work apart", () => {
    const going = new OneAtATime<number>();
    expect(going.start(1, () => pending().promise, () => {})).toBe(true);
    expect(going.start(2, () => pending().promise, () => {})).toBe(true);
  });
});
