/**
 * `task` made safe to run on a timer: a run while the last one is still
 * waiting for its answer is skipped. A slow server then gets one request
 * of each kind at a time, rather than a pile that takes up the browser's
 * few connections to it and holds up everything else the page asks.
 *
 * A run that fails ends the wait like one that succeeds. Saying what
 * failed is the task's own job; here the failure is only taken, so it
 * never surfaces as an uncaught error.
 */
export function oneAtATime(task: () => Promise<void>): () => void {
  let waiting = false;
  const done = () => {
    waiting = false;
  };
  return () => {
    if (waiting) {
      return;
    }
    waiting = true;
    task().then(done, done);
  };
}

/**
 * Which rounds of a timer run: every one while the server answers, and
 * while it doesn't, one in two, then four, up to one in `most`, so a page
 * left open on a server that is down doesn't keep asking it every round.
 * The first answer puts it back to every round.
 */
export class Pace {
  private failed = 0;
  private skipped = 0;

  constructor(private readonly most: number) {}

  /** Whether this round runs; asked once a round. */
  due(): boolean {
    if (this.skipped + 1 >= Math.min(2 ** this.failed, this.most)) {
      this.skipped = 0;
      return true;
    }
    this.skipped += 1;
    return false;
  }

  /** Says whether the server answered the round that ran. */
  answered(answered: boolean) {
    this.failed = answered ? 0 : Math.min(this.failed + 1, 30);
  }

  /** The next round runs, as when the page is looked at again. */
  now() {
    this.skipped = Number.MAX_SAFE_INTEGER;
  }
}
