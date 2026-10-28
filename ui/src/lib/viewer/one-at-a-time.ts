/**
 * Work done one at a time per key, e.g. per camera: while one is on its
 * way, more for that key isn't started, and whoever started it is called
 * once it ends, to start what is wanted by then. A slow link or browser
 * then shows fewer pictures, never late ones.
 */
export class OneAtATime<K> {
  private readonly going = new Set<K>();

  /**
   * Starts `work` for `key`, unless some is on its way: then nothing is
   * started and this answers false. `after` is called once the work has
   * ended, either way; the work says its own failures.
   */
  start(key: K, work: () => Promise<unknown>, after: () => void): boolean {
    if (this.going.has(key)) {
      return false;
    }
    this.going.add(key);
    void work().finally(() => {
      this.going.delete(key);
      after();
    });
    return true;
  }
}
