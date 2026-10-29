<script lang="ts">
  import type { ApiError } from "./api-types";
  import { plain } from "./format";

  interface Props {
    /** Why the robot can't be served, as `/api/robot` says. */
    errors: ApiError[];
  }

  let { errors }: Props = $props();
</script>

<!-- In place of the live view: serve runs without the robot, so there is
     nothing to show until what is listed is fixed and serve restarted. -->
<section class="report" aria-labelledby="robot-report">
  <h2 id="robot-report">The robot can't be served</h2>
  <p>
    Kapto runs without it, receiving and recording nothing, until {errors.length === 1 ? "this is" : "these are"} fixed and <code>kapto serve</code> is started again.
  </p>
  <ul>
    {#each errors as error, index (index)}
      <li>
        <p class="what">{plain(error.message)}</p>
        <p class="remedy">{error.remedy}</p>
        <p class="code">{error.code}</p>
      </li>
    {/each}
  </ul>
</section>

<style>
  .report {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--space-3);
    width: 100%;
    max-width: 44rem;
    margin: 0 auto;
    padding: var(--space-6);
    box-sizing: border-box;
    overflow-y: auto;
  }
  h2 {
    margin: 0;
    color: var(--danger);
    font-size: var(--text-lg);
  }
  .report > p {
    margin: 0;
    color: var(--muted);
  }
  ul {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    padding: var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--panel);
  }
  li p {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .remedy {
    margin-top: var(--space-1);
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .code {
    margin-top: var(--space-1);
    color: var(--muted);
    font-family: var(--font-data);
    font-size: var(--text-xs);
  }
</style>
