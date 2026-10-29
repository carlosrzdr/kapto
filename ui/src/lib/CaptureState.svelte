<script lang="ts">
  import type { Status } from "./api-types";
  import { duration } from "./format";

  interface Props {
    /** Capture's latest status; `null` until the first comes. */
    status: Status | null;
    /** Whether the last try to reach capture failed. */
    unreachable: boolean;
    /**
     * The replay asked for, while the viewer isn't back to live: when its
     * episode was recorded, and whether the viewer shows it yet.
     */
    replay?: { label: string; shown: boolean } | null;
    /** Leaves the replay for the live robot. */
    onlive?: () => void;
  }

  let { status, unreachable, replay = null, onlive = () => {} }: Props = $props();
  const recording = $derived(status?.capture.episode != null);
  const closing = $derived(status?.capture.closing ?? null);
  /** What the viewer shows is a replay: said instead of "Live", which it isn't. */
  const replaying = $derived(replay?.shown === true);
</script>

<span class="state" class:live={recording}>
  {#if status === null}
    <!-- Unreachable, the health chip beside Record says so: said once. -->
    {unreachable ? "" : "Connecting…"}
  {:else if recording}
    Recording · {duration(status.capture.seconds)}
  {:else if status.preview && !replaying}
    <!-- What is previewed and what moves, nothing being received. -->
    <span class="preview">
      Preview of {status.preview.package}{status.preview.moving ? ` · moving ${status.preview.moving}` : ""}
    </span>
  {:else if !replaying}
    Live, not recording
  {/if}
  {#if replay && replaying}
    <span class="replaying" title={replay.label}>{recording ? `· replaying ${replay.label}` : `Replaying · ${replay.label}`}</span>
  {/if}
  {#if closing}
    <span
      class="closing"
      title={`Episode ${closing} is being finalised: written to disk and checked. Its stop is answered, and it is listed, once it is.`}
      >· finalising the last episode</span
    >
  {/if}
  {#if replay}
    <!-- The one way back, here whatever the page shows while the viewer isn't live. -->
    <button type="button" class="back secondary" title="Back to the live robot (Esc)" onclick={onlive}>Back to live</button>
  {/if}
</span>

<style>
  .state {
    display: inline-flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0 var(--space-2);
    margin-left: auto;
    color: var(--muted);
  }
  .state.live {
    color: var(--danger);
    font-weight: 600;
  }
  /* Not live, and not a problem: the info colour. */
  .replaying {
    color: var(--info);
    font-weight: 600;
  }
  .closing {
    color: var(--muted);
    font-weight: 400;
  }
  /* As on a tablet, beside the profile, the task and Record: one line, a
     replay's name or finalising cut short when there is no room, and the
     bar's colour saying recording or not. */
  @media (max-width: 64rem) {
    .state {
      flex-wrap: nowrap;
      min-width: 0;
      white-space: nowrap;
    }
    .replaying,
    .closing {
      min-width: 0;
      overflow: hidden;
      text-overflow: ellipsis;
    }
  }
  .back {
    font-weight: 400;
  }
</style>
