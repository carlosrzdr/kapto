import { readdirSync, readFileSync } from "node:fs";

/** A kind of browser process's resident memory, in MiB, by what holds it. */
export interface ProcessMemory {
  /** How many processes of the kind there were. */
  processes: number;
  /** Its own heaps and buffers. */
  anon_mib: number;
  /** Files mapped in: the browser's code and fonts. */
  file_mib: number;
  /** Shared with other processes: pictures and buffers handed between them. */
  shmem_mib: number;
}

/** The browser's memory in this container. */
export interface BrowserMemory {
  /** Every browser process's resident memory together. */
  total_mib: number;
  /** By kind of process: `browser`, `renderer`, `gpu-process`, or a utility's service. */
  kinds: Record<string, ProcessMemory>;
  /**
   * What the graphics driver holds for the browser, textures among it, which
   * the processes' resident memory may not show; null where the driver
   * doesn't say.
   */
  gpu_driver_mib: number | null;
}

const kib = (status: string, field: string) => Number(new RegExp(`^${field}:\\s+(\\d+)`, "m").exec(status)?.[1] ?? 0);

/** What kind of process `pid` is, from Chromium's own `--type` and `--utility-sub-type`. */
function kindOf(pid: string): string {
  // Chromium writes its processes' titles over their arguments, joined by
  // spaces rather than kept apart.
  const args = readFileSync(`/proc/${pid}/cmdline`, "utf8").split(/[\0 ]/);
  const flag = (name: string) => args.find((arg) => arg.startsWith(`--${name}=`))?.slice(name.length + 3);
  const kind = flag("type");
  if (kind === undefined) {
    return "browser";
  }
  const service = kind === "utility" ? flag("utility-sub-type") : undefined;
  return service ? `utility ${service.split(".").at(-1)}` : kind;
}

/**
 * The memory the graphics driver gives in `pid`'s open devices, in KiB, by
 * client: each client once, though several of its descriptors name it.
 */
function driverMemory(pid: string, clients: Map<string, number>) {
  for (const fd of readdirSync(`/proc/${pid}/fdinfo`)) {
    let info: string;
    try {
      info = readFileSync(`/proc/${pid}/fdinfo/${fd}`, "utf8");
    } catch {
      continue;
    }
    const client = /^drm-client-id:\s+(\d+)/m.exec(info)?.[1];
    if (client === undefined) {
      continue;
    }
    const regions = [...info.matchAll(/^drm-resident-[\w-]+:\s+(\d+)\s*(\w*)/gm)];
    if (regions.length > 0) {
      // Bytes where no unit is given.
      const held = regions.map(([, amount, unit]) => Number(amount) * ({ KiB: 1, MiB: 1024, GiB: 1024 * 1024 }[unit ?? ""] ?? 1 / 1024));
      clients.set(client, held.reduce((sum, each) => sum + each, 0));
    }
  }
}

/** The memory of every browser process in this container, by kind. */
export function browserMemory(): BrowserMemory {
  const kinds: Record<string, ProcessMemory> = {};
  const clients = new Map<string, number>();
  let total = 0;
  for (const pid of readdirSync("/proc").filter((name) => /^\d+$/.test(name))) {
    try {
      const status = readFileSync(`/proc/${pid}/status`, "utf8");
      if (!/^Name:\s+(chrome|chromium|headless_shell)/m.test(status)) {
        continue;
      }
      const kind = (kinds[kindOf(pid)] ??= { processes: 0, anon_mib: 0, file_mib: 0, shmem_mib: 0 });
      kind.processes += 1;
      kind.anon_mib += kib(status, "RssAnon") / 1024;
      kind.file_mib += kib(status, "RssFile") / 1024;
      kind.shmem_mib += kib(status, "RssShmem") / 1024;
      total += kib(status, "VmRSS") / 1024;
      driverMemory(pid, clients);
    } catch {
      // A process that ended meanwhile.
    }
  }
  const driver = [...clients.values()].reduce((sum, held) => sum + held, 0) / 1024;
  return { total_mib: total, kinds, gpu_driver_mib: clients.size > 0 ? driver : null };
}
