import { describe, expect, it } from "vitest";

import { oneAtATime, Pace } from "./poll";

describe("oneAtATime", () => {
  it("skips a run while the last one waits, and runs again once it has its answer", async () => {
    let runs = 0;
    let answer: () => void = () => {};
    const poll = oneAtATime(() => {
      runs += 1;
      return new Promise<void>((resolve) => (answer = resolve));
    });
    poll();
    poll();
    poll();
    expect(runs).toBe(1);
    answer();
    await Promise.resolve();
    await Promise.resolve();
    poll();
    expect(runs).toBe(2);
  });

  it("runs again after a run that failed", async () => {
    let runs = 0;
    const poll = oneAtATime(() => {
      runs += 1;
      return Promise.reject(new Error("no answer"));
    });
    poll();
    await Promise.resolve();
    await Promise.resolve();
    poll();
    expect(runs).toBe(2);
  });
});

describe("Pace", () => {
  /** Which of `rounds` rounds run, the server answering as `answers` says. */
  const run = (pace: Pace, rounds: number, answers: boolean) => {
    const ran: number[] = [];
    for (let round = 0; round < rounds; round += 1) {
      if (pace.due()) {
        ran.push(round);
        pace.answered(answers);
      }
    }
    return ran;
  };

  it("runs every round while the server answers", () => {
    expect(run(new Pace(5), 6, true)).toEqual([0, 1, 2, 3, 4, 5]);
  });

  it("backs off to one round in `most` while it doesn't, and back to every round once it does", () => {
    const pace = new Pace(5);
    // After each round unanswered, two rounds, then four, then five.
    expect(run(pace, 23, false)).toEqual([0, 2, 6, 11, 16, 21]);
    pace.answered(true);
    expect(run(pace, 3, true)).toEqual([0, 1, 2]);
  });

  it("runs the next round at once when asked to", () => {
    const pace = new Pace(5);
    run(pace, 10, false);
    expect(pace.due()).toBe(false);
    pace.now();
    expect(pace.due()).toBe(true);
  });
});
