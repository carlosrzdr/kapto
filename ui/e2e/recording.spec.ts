import { readFile } from "node:fs/promises";

import { expect, type Locator, test, type Page, type Route } from "@playwright/test";

import { changedShare, drawnShare, pictureOf, robotSpan } from "./drawn";
import { fitsPanel } from "./fits";
import { requestsLeavingTheMachine } from "./local-only";
import { answerSimulatedClock, answerSimulation } from "./simulated";
import { choose } from "./controls";
import { arrangeFolded, type Column, forgetLayouts, savedLayout, savedLayouts, settled, showLayout } from "./layouts";

const open = (page: Page, tab: RegExp) => page.getByRole("tab", { name: tab }).click();

// A route that fetches the real answer before changing it reads that answer
// after the request is made: the page's polls keep coming until the test
// ends, and an answer read once the page has closed is gone. Each test's
// routes go, and those still running finish, before the page closes.
test.afterEach(async ({ page }) => {
  await page.unrouteAll({ behavior: "wait" });
});

/**
 * Checks that `plot` has something drawn each time it is looked at, five
 * times over a second: while the view plays, its stretch changes with
 * every step, and the plot keeps drawing it.
 */
async function keepsDrawing(plot: Locator) {
  for (let look = 0; look < 5; look++) {
    await plot.page().waitForTimeout(200);
    expect(Number(await plot.getAttribute("data-points"))).toBeGreaterThan(0);
  }
}

test("a page for another version of the API says it can't show itself, under Kapto's mark", async ({ page }) => {
  await page.route("**/api/version", (route) => route.fulfill({ json: { kapto: "9.9.9", api: 999 } }));
  await page.goto("/");
  const heading = page.getByRole("heading", { level: 1, name: "Kapto can't show this page" });
  await expect(heading).toBeVisible();
  await expect(heading.locator("svg.logo")).toBeVisible();
  await expect(page.getByText(/serves version 999/)).toBeVisible();
  // Reloaded once Kapto serves the version the page was built for: the page itself.
  await page.unroute("**/api/version");
  await page.getByRole("button", { name: "Reload" }).click();
  await expect(page.getByRole("banner").getByRole("heading", { name: "Kapto", exact: true })).toBeVisible();
  await expect(heading).toBeHidden();
});

test("the page shows the robot's stream, records an episode and lists it", async ({ page }) => {
  const elsewhere = requestsLeavingTheMachine(page);
  await page.goto("/");

  await expect(page.getByText("Live, not recording")).toBeVisible();
  // Its name with the mark beside it, which screen readers skip, and the
  // same mark as the tab's icon, from Kapto itself.
  await expect(page.getByRole("heading", { level: 1, name: "Kapto", exact: true })).toBeVisible();
  await expect(page.getByRole("banner").locator("svg.logo")).toBeVisible();
  const icon = await page.request.get(String(await page.locator('link[rel="icon"]').getAttribute("href")));
  expect(icon.status()).toBe(200);
  expect(icon.headers()["content-type"]).toBe("image/svg+xml");
  // The robot, live in the page: its frames keep coming, and it says how
  // far behind Kapto it is.
  const live = page.getByTitle("Live view of the robot");
  await expect(live.getByText(/^Live( · \d+\sms)?$/)).toBeVisible({ timeout: 20_000 });
  await expect(live).toHaveAttribute("data-delay-ms", /^\d+$/);
  const seen = Number(await live.getAttribute("data-frames"));
  await expect.poll(async () => Number(await live.getAttribute("data-frames"))).toBeGreaterThan(seen + 10);
  // Beside it, arranged by the layout made from the package: the camera,
  // a plot of the joints' positions and one of the gripper, by their
  // roles; counters and clocks aren't plotted.
  const panels = page.getByRole("group", { name: "The view's panels" });
  const jointPlot = panels.getByRole("region", { name: /^Plot of role:joints\.joint_1\.position/ });
  // On a screen wide enough for its key, the stream and what the roles
  // share said once, in the key, not again over the chart.
  const viewport = page.viewportSize();
  await page.setViewportSize({ width: 2200, height: 900 });
  // The key measures itself again once the panel widens; folded until
  // then, its heading titles the plot instead: waited for in the key.
  await expect(jointPlot.getByRole("list").getByText("arm_joints · joints · position", { exact: true })).toBeVisible();
  await expect(jointPlot.locator("p.title")).toHaveCount(0);
  await expect(jointPlot.locator(".u-title")).toHaveCount(0);
  // A value of the key clicked shows alone, with its band from minimum to
  // maximum, on the chart already drawn rather than one made again;
  // clicked again, every value is back. Pointed at, nothing changes.
  await expect(jointPlot).toHaveAttribute("data-look", /^l+$/);
  const builds = await jointPlot.getAttribute("data-builds");
  await jointPlot.getByRole("button", { name: "joint_2", exact: true }).hover();
  await page.waitForTimeout(500);
  await expect(jointPlot).toHaveAttribute("data-look", /^l+$/);
  const joint = jointPlot.getByRole("button", { name: "joint_1", exact: true });
  await joint.click();
  await expect(jointPlot).toHaveAttribute("data-look", /^b-+$/);
  await expect(joint).toHaveAttribute("aria-pressed", "true");
  await expect(jointPlot.getByRole("button", { name: "joint_2", exact: true })).toHaveAttribute("aria-pressed", "false");
  // With Ctrl, another beside it, both with their bands.
  await jointPlot.getByRole("button", { name: "joint_3", exact: true }).click({ modifiers: ["Control"] });
  await expect(jointPlot).toHaveAttribute("data-look", /^b-b-+$/);
  await jointPlot.getByRole("button", { name: "joint_3", exact: true }).click({ modifiers: ["Control"] });
  await joint.click();
  await expect(jointPlot).toHaveAttribute("data-look", /^l+$/);
  expect(await jointPlot.getAttribute("data-builds")).toBe(builds);
  // Too narrow for its key's two lines: the values are picked from a menu
  // in the panel's corner instead, there while the pointer is over the plot.
  await jointPlot.evaluate((panel) => ((panel as HTMLElement).style.width = "240px"));
  const opener = jointPlot.getByRole("button", { name: "Values shown" });
  // Neither pointed at nor holding the focus (the key's entry clicked last had it), it is out of sight.
  await page.mouse.move(0, 0);
  await jointPlot.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  // Faded as a whole with what holds it, which the button's own style doesn't say.
  const corner = opener.locator("xpath=..");
  await expect(corner).toHaveCSS("opacity", "0");
  await jointPlot.hover();
  await expect(corner).toHaveCSS("opacity", "1");
  await opener.click();
  // Drawn over the page, so no panel's edge cuts it off.
  const menu = page.getByRole("menu", { name: /joint/ });
  await menu.getByRole("menuitemcheckbox", { name: "joint_3" }).click();
  await expect(menu.getByRole("menuitemcheckbox", { name: "joint_3" })).toHaveAttribute("aria-checked", "false");
  await expect(jointPlot).toHaveAttribute("data-look", /^ll-l+$/);
  await menu.getByRole("menuitem", { name: "Show all" }).click();
  await expect(jointPlot).toHaveAttribute("data-look", /^l+$/);
  await page.keyboard.press("Escape");
  await expect(menu).toBeHidden();
  await expect(opener).toBeFocused();
  expect(await jointPlot.getAttribute("data-builds")).toBe(builds);
  await jointPlot.evaluate((panel) => ((panel as HTMLElement).style.width = ""));
  await expect(opener).toHaveCount(0);
  if (viewport) {
    await page.setViewportSize(viewport);
  }
  // The gripper's one value, always shown with its range: nothing to pick.
  const gripperPlot = panels.getByRole("region", { name: "Plot of role:gripper.opening" });
  await expect(gripperPlot).toBeVisible();
  await expect(gripperPlot.getByRole("button")).toHaveCount(0);
  await expect(panels.getByRole("region", { name: /sequence/ })).toHaveCount(0);
  // The streams' counts are beside the view, in the console, not in it.
  await expect(panels.getByRole("table")).toHaveCount(0);
  // The side panel opens on the episodes: the header says whether anything
  // needs attention, and opens the live tab for the details.
  await expect(page.getByRole("tab", { name: /^Episodes/ })).toHaveAttribute("aria-selected", "true");
  await expect(page.getByText("No episodes recorded yet.")).toBeVisible();
  const chip = page.getByRole("banner").getByRole("button", { name: /^Health: / });
  await expect(chip).toHaveAccessibleName("Health: All well", { timeout: 20_000 });
  await expect(chip).toHaveAccessibleDescription(/nothing needs attention/);
  await chip.click();
  await expect(page.getByRole("tab", { name: /^Live/ })).toHaveAttribute("aria-selected", "true");
  // Nothing wrong, so nothing on the tab is focused and ringed as if it were.
  await expect(chip).toBeFocused();
  await expect(page.getByRole("heading", { name: "Pre-flight" })).not.toBeFocused();
  // The live tab: streams and storage.
  const stream = page.locator("aside").getByRole("row", { name: /arm_joints/ });
  const received = stream.getByRole("cell").nth(1);
  await expect(received).not.toHaveText("0");
  // Arriving at the rate the demo declares.
  const rate = stream.getByRole("cell").first();
  // The first rate takes two readings, while the page is busy starting the viewer.
  await expect(stream.getByRole("img", { name: "arriving at its declared rate" })).toBeVisible({ timeout: 20_000 });
  await expect(rate).toHaveText(/\/s$/);
  await expect(rate).not.toHaveClass(/problem/);
  await expect(page.getByText(/ free of /)).toBeVisible();
  await expect(chip).toHaveAccessibleName("Health: All well");

  await open(page, /^System/);
  for (const process of ["serve", "capture", "viz-bridge"]) {
    await expect(page.getByRole("row", { name: new RegExp(`^${process} up `) })).toBeVisible();
  }
  // xtask starts the demo with its ports as flags.
  await page.getByText(/ changed from the default$/).click();
  await expect(page.getByRole("row", { name: /^server\.port / })).toContainText("flag --server-port");

  await open(page, /^Robot/);
  const joints = page.getByRole("table", { name: "Joints" });
  const first = joints.getByRole("row", { name: /^joint_1 / });
  await expect(first).toContainText("arm_joints.joint_positions[0]");
  // Where the synthetic arm's first joint is now.
  await expect(first.getByRole("cell").first()).toHaveText(/^-?\d+\.\d°/);

  await open(page, /^Live/);
  // Recorded with a profile and a task; a profile for another robot can't be chosen.
  await page.getByRole("combobox", { name: "Profile" }).click();
  await expect(page.getByRole("option", { name: /cobot_day.*Needs the package cobot/ })).toHaveAttribute("aria-disabled", "true");
  await page.getByRole("option", { name: /lab_ana/ }).click();
  await choose(page, "Task", /pick_and_place/);
  await page.getByRole("button", { name: "Record" }).click();
  await expect(page.getByText(/^Recording ·/)).toBeVisible();
  await expect(page.getByText(/ left at this rate$/)).toBeVisible();
  const written = stream.getByRole("cell").nth(2);
  await expect(written).not.toHaveText(/^(0|–)$/);
  // Long enough to be accepted: shorter than 2 s from Start to Stop, an
  // episode is rejected (episode.short).
  await page.waitForTimeout(2_500);

  await page.getByRole("button", { name: "Stop" }).click();
  await expect(page.getByText("Live, not recording")).toBeVisible();
  await expect(page.getByRole("tab", { name: "Episodes (1)" })).toBeVisible();
  await open(page, /^Episodes/);
  const episodes = page.getByRole("listitem").filter({ has: page.getByTitle("Show this episode in full") });
  await expect(episodes).toHaveCount(1);
  // Nothing missing, which the row leaves unsaid.
  await expect(episodes).not.toContainText(/missing|loss unknown/);
  await expect(episodes).toContainText("Pick and place · lab_ana");
  // The worker checks it a moment later, and the list follows.
  await expect(episodes).toContainText("accepted", { timeout: 30_000 });

  // The episode in full.
  await episodes.getByTitle("Show this episode in full").click();
  const details = page.getByRole("region", { name: /^Episode / });
  // Its summary first; how it was recorded folded away, opened on demand.
  await expect(details.getByRole("definition").filter({ hasText: "Pick and place · lab_ana" })).toBeVisible();
  await expect(details.getByText(/^99 % within/)).toBeHidden();
  await details.getByRole("heading", { name: "Recording details" }).click();
  await expect(details.getByText(/^99 % within/)).toBeVisible();
  await expect(details).toContainText("lab_ana · Ana · teleoperated · shift-a");
  await expect(details).toContainText("reach → grasp → lift → place");
  // Checked with the quality settings the sample arm's recording carries.
  await expect(details).toContainText("accepted · settings 1");
  await expect(details.getByRole("row", { name: /^streams\.complete/ })).toContainText("passed");
  // Streams and statistics, nothing wrong in them, folded too.
  await expect(details.getByRole("row", { name: /^arm_joints/ })).toBeHidden();
  await details.getByRole("heading", { name: "Streams" }).click();
  await expect(details.getByRole("row", { name: /^arm_joints/ })).toContainText("sequence numbers");
  // With its statistics: the joints the sample arm moves have speeds.
  await details.getByRole("heading", { name: "Statistics" }).click();
  const statistics = details.getByRole("table", { name: "Statistics" });
  await expect(statistics.getByRole("row", { name: /^episode\.duration_s/ })).toBeVisible();
  await expect(statistics.getByRole("row", { name: /^joints\.joint_1\.speed/ })).toBeVisible();

  // An episode recorded by another program shows up without a reload,
  // however short: capture announces it.
  const json = { headers: { "Content-Type": "application/json" }, data: "{}" };
  expect((await page.request.post("/api/episodes/start", json)).status()).toBe(201);
  expect((await page.request.post("/api/episodes/stop", json)).status()).toBe(200);
  await expect(page.getByRole("tab", { name: "Episodes (2)" })).toBeVisible();

  // The live view's stream and the robot's meshes included.
  await page.waitForLoadState("networkidle");
  expect(elsewhere).toEqual([]);
});

test("an episode is replayed in the live view, saying why one can't be, and the live robot comes back", async ({
  page,
}) => {
  // Making the replay waits for the worker's other jobs.
  test.setTimeout(120_000);
  const elsewhere = requestsLeavingTheMachine(page);
  await page.goto("/");
  await expect(page.getByText("Live, not recording")).toBeVisible();
  const view = page.getByTitle("Live view of the robot");
  await expect(view).toHaveAttribute("data-robot", "live");
  // Framed as the live robot first stands.
  await expect(view).toHaveAttribute("data-framings", "1");
  const framings = await view.getAttribute("data-framings");
  // Recorded by a program, three seconds long.
  const json = { headers: { "Content-Type": "application/json" }, data: "{}" };
  expect((await page.request.post("/api/episodes/start", json)).status()).toBe(201);
  await page.waitForTimeout(3_000);
  expect((await page.request.post("/api/episodes/stop", json)).status()).toBe(200);

  await open(page, /^Episodes/);
  const episode = page.getByRole("listitem").filter({ has: page.getByTitle("Show this episode in full") }).first();
  await episode.getByTitle("Show this episode in full").click();
  const opened = page.waitForResponse((response) => response.url().includes("/replay/opening"), { timeout: 90_000 });
  const windowed = page.waitForResponse((response) => response.url().includes("/replay/window?"), { timeout: 90_000 });
  const robot = page.waitForResponse((response) => response.url().includes("/replay/scene"), { timeout: 90_000 });
  await page.getByRole("button", { name: "Replay", exact: true }).click();
  const bar = page.getByRole("status", { name: "Replay" });
  await expect(bar).toContainText(/Preparing the replay of the episode recorded|Replay of the episode recorded/);
  await expect(bar).toContainText("Replay of the episode recorded", { timeout: 90_000 });
  // The live view replays it, from the episode's own stretches.
  expect((await opened).status()).toBe(200);
  expect((await windowed).status()).toBe(200);
  await expect(view).toHaveAttribute("data-replay", /^\d{8}T\d{6}\.\d{3}Z-[0-9a-f]{8}$/);
  // Drawn with the robot it was recorded with, from the replay; the same
  // arm reaches as far, so the camera stays where it was.
  expect((await robot).status()).toBe(200);
  const id = await view.getAttribute("data-replay");
  await expect(view).toHaveAttribute("data-robot", id ?? "");
  await expect(view).toHaveAttribute("data-framings", framings ?? "");
  await expect(view).toHaveAttribute("data-looked-back", "yes");
  // The header says a replay is shown, and when it was recorded, with the one way back.
  await expect(page.getByRole("button", { name: "Back to live" })).toHaveCount(1);
  await expect(page.getByRole("banner")).toContainText(/Replaying · \S/);
  await expect(page.getByRole("banner")).not.toContainText("Live, not recording");

  // It plays from the start and stops on its last moment, which the bar
  // says, offering to play it again.
  await expect(bar).toContainText(/Playing \d+:\d\d of 0:0[234]|Episode over/, { timeout: 30_000 });
  await expect(bar).toContainText(/Episode over · 0:0[234]/, { timeout: 30_000 });
  await bar.getByRole("button", { name: "Play again" }).click();
  await expect(bar).toContainText(/Playing 0:0[0-2] of/);
  await expect(bar).not.toContainText("Episode over");
  await keepsDrawing(page.getByRole("region", { name: "Plot of role:gripper.opening" }));
  await expect(bar).toContainText("Episode over", { timeout: 30_000 });

  // What is shown can't be asked for again; the header goes back to live.
  await expect(episode.getByRole("button", { name: "Replaying" })).toBeDisabled();
  const back = page.getByRole("banner").getByRole("button", { name: "Back to live" });
  await back.click();
  await expect(view).toHaveAttribute("data-replay", "");
  await expect(view).toHaveAttribute("data-showing", "live");
  await expect(view).toHaveAttribute("data-robot", "live");
  await expect(bar).toHaveCount(0);
  await expect(back).toHaveCount(0);
  await expect(episode.getByRole("button", { name: "Replay", exact: true })).toBeEnabled();

  // A replay that can't be made says why, with its cause code. The demo's
  // replays are always made, so that answer is given here.
  await page.route("**/api/episodes/*/replay", async (route) => {
    const response = await route.fetch();
    const { episode: id } = (await response.json()) as { episode: string };
    await route.fulfill({
      response,
      status: 202,
      json: {
        episode: id,
        state: "failed",
        lacks: [],
        failure: {
          code: "viewer.replay_disk_low",
          message: "No room to make the replay: 9 MiB free",
          remedy: "Free space on the disk holding the data directory.",
        },
      },
    });
  });
  await page.getByRole("button", { name: "Replay", exact: true }).click();
  await expect(bar).toContainText("couldn't be made");
  await expect(bar).toContainText("viewer.replay_disk_low");
  await expect(page.getByTitle("Live view of the robot")).toBeVisible();
  // Failed, it can be asked for again.
  await expect(episode.getByRole("button", { name: "Replay", exact: true })).toBeEnabled();
  await back.click();
  await expect(bar).toHaveCount(0);

  expect(elsewhere).toEqual([]);
});

test("an episode's cameras play while its replay is prepared, and its robot and plots join them where they are", async ({
  page,
}) => {
  test.setTimeout(120_000);
  const elsewhere = requestsLeavingTheMachine(page);
  await page.goto("/");
  await expect(page.getByText("Live, not recording")).toBeVisible();
  const json = { headers: { "Content-Type": "application/json" }, data: "{}" };
  const { episode: id } = (await (await page.request.post("/api/episodes/start", json)).json()) as { episode: string };
  await page.waitForTimeout(10_000);
  expect((await page.request.post("/api/episodes/stop", json)).status()).toBe(200);

  // Held as being prepared, as a long episode's replay is for minutes. The
  // demo's worker makes this one in moments, so until it is let go the
  // opening is answered as Kapto answers it before then: the recording's
  // cameras alone.
  let held: "cameras" | "nothing" | null = "cameras";
  await page.route(`**/api/episodes/${id}/replay`, async (route) => {
    if (held === null) {
      return route.continue();
    }
    const response = await route.fetch();
    const status = (await response.json()) as object;
    await route.fulfill({ response, status: 202, json: { ...status, state: "making" } });
  });
  await page.route(`**/api/episodes/${id}/replay/opening`, async (route) => {
    if (held === null) {
      return route.continue();
    }
    if (held === "nothing") {
      // As for an episode recorded without a camera.
      return route.fulfill({
        status: 404,
        json: {
          code: "viewer.replay_not_ready",
          message: "Its replay isn't made",
          remedy: "Ask for it with POST /api/episodes/{id}/replay.",
        },
      });
    }
    const response = await route.fetch();
    const opening = (await response.json()) as object;
    await route.fulfill({
      response,
      json: { ...opening, links: [], streams: [], layout: null, roles: [], view_made: false },
    });
  });

  await open(page, /^Episodes/);
  const episode = page.getByRole("listitem").filter({ has: page.getByTitle("Show this episode in full") }).first();
  await episode.getByTitle("Show this episode in full").click();
  await page.getByRole("button", { name: "Replay", exact: true }).click();
  const bar = page.getByRole("status", { name: "Replay" });
  const view = page.getByTitle("Live view of the robot");
  await expect(bar).toContainText("Preparing the replay of the episode recorded");
  await expect(bar).toContainText(/Cameras only · playing 0:0\d of 0:(09|1\d)/);
  await expect(view).toHaveAttribute("data-replay", id);
  await expect(view.getByText("Replay · cameras first, the rest being prepared")).toBeVisible();
  // No robot drawn yet: the live one has gone, the replay's isn't made.
  await expect(view).toHaveAttribute("data-robot", "");
  // The camera shows the recording's frames, one after another.
  const camera = page.getByRole("group", { name: "The view's panels" }).getByText(/^frame \d+ of \d+$/);
  await expect(camera).toBeVisible({ timeout: 20_000 });
  const first = await camera.textContent();
  await expect(camera).not.toHaveText(first ?? "");

  // Made, the replay carries on from where its cameras were, not from its start.
  await expect(bar).toContainText(/Cameras only · playing 0:0[3-6]/, { timeout: 20_000 });
  held = null;
  await expect(bar).toContainText("Replay of the episode recorded", { timeout: 30_000 });
  await expect(view).toHaveAttribute("data-robot", id);
  await expect(bar).toContainText(/Playing 0:0[3-9] of|Episode over/);
  await expect(bar).not.toContainText("Cameras only");
  await expect(view).toHaveAttribute("data-looked-back", "yes");

  // An episode with nothing to play before its replay is made waits for
  // it, the live view kept meanwhile.
  await page.getByRole("banner").getByRole("button", { name: "Back to live" }).click();
  await expect(view).toHaveAttribute("data-replay", "");
  held = "nothing";
  await page.getByRole("button", { name: "Replay", exact: true }).click();
  await expect(bar).toContainText("Preparing the replay of the episode recorded");
  await page.waitForTimeout(2_000);
  await expect(bar).not.toContainText("Cameras only");
  await expect(view).toHaveAttribute("data-replay", "");
  await expect(view).toHaveAttribute("data-robot", "live");
  await expect(page.getByRole("alert")).toHaveCount(0);
  held = null;
  await expect(bar).toContainText(/Playing 0:0[0-2] of/, { timeout: 30_000 });
  await expect(view).toHaveAttribute("data-replay", id);

  expect(elsewhere).toEqual([]);
});

test("a moment a check found opens the episode's replay just before it, and another moves it there, with or without its robot", async ({
  page,
}) => {
  test.setTimeout(150_000);
  const elsewhere = requestsLeavingTheMachine(page);
  await page.goto("/");
  await expect(page.getByText("Live, not recording")).toBeVisible();
  const json = { headers: { "Content-Type": "application/json" }, data: "{}" };
  const { episode: id } = (await (await page.request.post("/api/episodes/start", json)).json()) as { episode: string };
  await page.waitForTimeout(10_000);
  expect((await page.request.post("/api/episodes/stop", json)).status()).toBe(200);
  const { started_utc_ns: start } = (await (await page.request.get(`/api/episodes/${id}`)).json()) as {
    started_utc_ns: number;
  };
  // What the motion checks would say of jumps seven and two seconds in, and
  // of one after the episode ended. The demo's arm moves smoothly, so that
  // answer is given here.
  const moment = (second: number) => ({ start_utc_ns: start + second * 1e9, end_utc_ns: start + (second + 1) * 1e9 });
  await page.route(`**/api/episodes/${id}/qa`, (route) =>
    route.fulfill({
      json: {
        accepted: true,
        params_version: "1",
        computed_utc_ns: start + 60e9,
        checks: [
          {
            check: "motion.jump",
            version: 1,
            kind: "advisory",
            verdict: "failed",
            message: "joint_3 jumped 0.4 rad between two messages",
            values: {},
            ranges: [moment(7), moment(2), moment(600)],
          },
        ],
      },
    }),
  );

  // And as a recording made without a robot package would answer: no robot.
  await page.route(`**/api/episodes/${id}/replay/scene`, (route) =>
    route.fulfill({
      status: 404,
      json: {
        code: "viewer.replay_without_robot",
        message: "The replay shows no robot",
        remedy: "Record with a robot package for the robot to be shown; the plots are shown either way.",
      },
    }),
  );

  await open(page, /^Episodes/);
  const episode = page.getByRole("listitem").filter({ has: page.getByTitle("Show this episode in full") }).first();
  await episode.getByTitle("Show this episode in full").click();
  const moments = page.getByRole("list", { name: "Moments motion.jump found" });
  await expect(moments).toContainText("at 0:07–0:08");
  const watch = moments.getByRole("button", { name: "Watch" });
  await watch.nth(0).click();

  // The episode's replay, a little before the jump, playing on: its
  // camera at once, its values joining it once the worker has made them.
  const bar = page.getByRole("status", { name: "Replay" });
  await expect(bar).toContainText(/(Playing|Cameras only · playing) 0:0[4-6] of 0:(09|1\d)/, { timeout: 90_000 });
  await expect(bar).toContainText("Replay of the episode recorded", { timeout: 90_000 });
  const view = page.getByTitle("Live view of the robot");
  await expect(view).toHaveAttribute("data-replay", id);
  // Without its robot, its values alone, and it says so.
  await expect(view).toHaveAttribute("data-robot", id);
  await expect(view.getByText("Replay · recorded without a robot: its values only")).toBeVisible();
  await expect(view).toHaveAttribute("data-looked-back", "yes");
  // The jump's stretch is drawn on the timeline.
  await expect(page.getByRole("button", { name: /^motion\.jump: joint_3 jumped/ }).first()).toBeVisible();

  // Another moment of the same episode moves the same replay there.
  await watch.nth(1).click();
  await expect(bar).toContainText(/Playing 0:0[0-2] of/);
  await expect(view).toHaveAttribute("data-replay", id);
  await expect(bar).toContainText("Episode over", { timeout: 30_000 });

  // Opened at a moment after the episode ended, the replay plays from its start.
  await page.getByRole("banner").getByRole("button", { name: "Back to live" }).click();
  await watch.nth(2).click();
  await expect(bar).toContainText(/Playing 0:0[0-2] of/, { timeout: 30_000 });

  await page.getByRole("banner").getByRole("button", { name: "Back to live" }).click();
  await expect(view).toHaveAttribute("data-replay", "");
  // The robot Kapto runs, drawn again.
  await expect(view).toHaveAttribute("data-robot", "live");
  await expect(view.getByText(/^Live( · \d+\sms)?$/)).toBeVisible({ timeout: 20_000 });
  expect(elsewhere).toEqual([]);
});

test("an episode recorded elsewhere is listed even when the page misses its announcement", async ({ page }) => {
  // The event stream answers nothing and closes: what it would announce is missed.
  await page.routeWebSocket(/\/api\/events/, (socket) => socket.close());
  await page.goto("/");
  await expect(page.getByText("Live, not recording")).toBeVisible();
  await open(page, /^Episodes/);
  const json = { headers: { "Content-Type": "application/json" }, data: "{}" };
  const { episode: id } = (await (await page.request.post("/api/episodes/start", json)).json()) as { episode: string };
  await expect(page.getByText(/^Recording · /)).toBeVisible();
  // Newest first: the episode listed first before this one ends.
  const newest = page.getByRole("listitem").filter({ has: page.getByTitle("Show this episode in full") }).first();
  const before = (await newest.count()) > 0 ? await newest.textContent() : null;
  expect((await page.request.post("/api/episodes/stop", json)).status()).toBe(200);
  // The status shows recording stopped, and the list follows: this one first.
  await expect(newest).toBeVisible({ timeout: 10_000 });
  if (before !== null) {
    await expect(newest).not.toHaveText(before, { timeout: 10_000 });
  }
  await newest.getByTitle("Show this episode in full").click();
  await expect(page.getByRole("region", { name: `Episode ${id}` })).toBeVisible();
});

test("an episode recovered after recording stopped without finishing is marked, its loss unknown", async ({ page }) => {
  const elsewhere = requestsLeavingTheMachine(page);
  await page.goto("/");
  await expect(page.getByText("Live, not recording")).toBeVisible();
  const json = { headers: { "Content-Type": "application/json" }, data: "{}" };
  const { episode: id } = (await (await page.request.post("/api/episodes/start", json)).json()) as { episode: string };
  await page.waitForTimeout(2_000);
  expect((await page.request.post("/api/episodes/stop", json)).status()).toBe(200);
  const { started_utc_ns: start } = (await (await page.request.get(`/api/episodes/${id}`)).json()) as {
    started_utc_ns: number;
  };
  // What capture says of an episode it recovered after a crash. The demo's
  // recordings always finish, so that answer is given here.
  const recovered = {
    at_utc_ns: start + 3_600e9,
    bytes_cut: 3 * 1024,
    last_message_utc_ns: start + 1.5e9,
    reason: "recording stopped without finishing it: a crash, a kill or a power cut",
  };
  const said = async (route: Route) => {
    const response = await route.fetch();
    const body = (await response.json()) as { id: string } | { id: string }[];
    const mark = (episode: { id: string }) => (episode.id === id ? { ...episode, recovered } : episode);
    await route.fulfill({ response, json: Array.isArray(body) ? body.map(mark) : mark(body) });
  };
  await page.route(/\/api\/episodes\?/, said);
  await page.route(`**/api/episodes/${id}`, said);

  await open(page, /^Episodes/);
  const listed = page.getByRole("listitem").filter({ has: page.getByTitle("Show this episode in full") });
  const episode = listed.filter({ hasText: "recovered" });
  await expect(episode).toHaveCount(1);
  await expect(episode).toContainText("loss unknown");
  // Every other episode finished, and says whether it lost anything.
  await expect(listed.filter({ hasText: "loss unknown" })).toHaveCount(1);
  await episode.getByTitle("Show this episode in full").click();
  const details = page.getByRole("region", { name: `Episode ${id}` });
  await expect(details).toContainText("3.0 KiB cut off its end · last message at 0:01 · what it lost isn't known");
  await expect(details).toContainText("not known for a recovered episode");
  await expect(details).not.toContainText("99 % within");
  expect(elsewhere).toEqual([]);
});

test("pre-flight runs again from the page, and an episode it refuses is recorded anyway, waiving what failed", async ({
  page,
}) => {
  const elsewhere = requestsLeavingTheMachine(page);
  await page.goto("/");
  await expect(page.getByText("Live, not recording")).toBeVisible();
  await open(page, /^Live/);
  // The demo's robot sends before capture starts: its first run passes.
  await expect(page.getByText(/^Passed at/)).toBeVisible();
  const ran = page.waitForResponse((response) => response.url().endsWith("/api/preflight"));
  await page.getByRole("button", { name: "Run again" }).click();
  await expect(page.getByRole("button", { name: "Running…" })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Record", exact: true })).toBeDisabled();
  expect((await ran).status()).toBe(200);
  await expect(page.getByRole("button", { name: "Run again" })).toBeEnabled();
  await expect(page.getByText(/^Passed at/)).toBeVisible();

  // What capture says while the arm sends nothing, and refuses unless it is
  // waived. The demo's arm always sends, so those answers are given here.
  const silent = {
    code: "preflight.stream_silent",
    summary: "A declared stream sent nothing",
    remedy: "Check that the robot is on and sending to the address in `streams.toml`.",
    stream: "arm_joints",
    passed: false,
    measured: "0 messages in 5.0 s, 0/s",
    needed: "messages arriving",
    waived: false,
  };
  await page.route("**/api/status", async (route) => {
    const response = await route.fetch();
    const status = (await response.json()) as { capture: { episode: string | null; preflight: object } };
    if (status.capture.episode === null) {
      status.capture.preflight = { ...status.capture.preflight, passed: false, checks: [silent] };
    }
    await route.fulfill({ response, json: status });
  });
  const starts: unknown[] = [];
  await page.route("**/api/episodes/start", async (route) => {
    const body = route.request().postDataJSON() as { waive?: string[] };
    starts.push(body);
    if (body.waive === undefined) {
      await route.fulfill({
        status: 409,
        json: {
          code: "capture.preflight_failed",
          message: "Pre-flight found this machine may not record what the robot sends: preflight.stream_silent (arm_joints); not waived",
          remedy: "Fix what failed and run pre-flight again, or start with each failed check waived.",
        },
      });
    } else {
      await route.continue();
    }
  });

  await expect(page.getByText("1 of 1 checks failed")).toBeVisible();
  await expect(page.getByRole("tab", { name: "Live" })).toHaveClass(/alert/);
  // The header says it too. Which problem it leads with depends on whether
  // the uploads xtask makes fail have failed yet for the episodes the tests
  // before recorded, so only that it names this one is checked here; the
  // order of problems is the health ranking's own tests'.
  const chip = page.getByRole("banner").getByRole("button", { name: /^Health: / });
  await expect(chip).toHaveAccessibleDescription(/Pre-flight: arm_joints silent/);
  await open(page, /^System/);
  await page.getByRole("button", { name: "Record", exact: true }).click();
  // Refused: the live tab shows what failed and what to do.
  await expect(page.getByRole("alert")).toContainText("preflight.stream_silent (arm_joints)");
  await expect(page.getByText("A declared stream sent nothing")).toBeVisible();
  await expect(page.getByText(/Check that the robot is on/)).toBeVisible();
  await page.getByRole("button", { name: "Record anyway" }).click();
  await expect(page.getByText(/^Recording ·/)).toBeVisible();
  expect(starts.at(-1)).toEqual({ profile: null, task: null, waive: ["preflight.stream_silent"] });
  await expect(page.getByRole("button", { name: "Record anyway" })).toHaveCount(0);
  await page.getByRole("button", { name: "Stop" }).click();
  await expect(page.getByText("Live, not recording")).toBeVisible();
  // A status asked for once a second may still be on its way: left to end
  // with this test, not to fail the next one.
  await page.unrouteAll({ behavior: "ignoreErrors" });
  expect(elsewhere).toEqual([]);
});

test("the live view pauses, looks back over the last minutes, and returns to now", async ({ page }) => {
  const elsewhere = requestsLeavingTheMachine(page);
  await page.goto("/");
  const live = page.getByTitle("Live view of the robot");
  await expect(live.getByText(/^Live( · \d+\sms)?$/)).toBeVisible({ timeout: 20_000 });
  // A few seconds kept to look back over.
  await page.waitForTimeout(5_000);

  // How far back it can look, asked from the bridge.
  await expect(page.getByText(/^\d+:\d\d kept$/)).toBeVisible();
  await page.getByRole("button", { name: "Pause" }).click();
  await expect(live).not.toHaveAttribute("data-showing", "live");
  await expect(live).toHaveAttribute("data-looked-back", "yes");
  await expect(page.getByText(/^of \d+:\d\d$/)).toBeVisible();
  await expect(live.getByText("Paused · looking back")).toBeVisible();
  const held = Number(await live.getAttribute("data-showing"));
  // The stream keeps arriving while the view holds still.
  const frames = Number(await live.getAttribute("data-frames"));
  await expect.poll(async () => Number(await live.getAttribute("data-frames"))).toBeGreaterThan(frames + 10);
  await expect(live).toHaveAttribute("data-showing", String(held));

  // Three seconds further back.
  await page.getByRole("slider", { name: "Moment shown" }).fill(String(held - 3_000));
  await expect(live).toHaveAttribute("data-showing", String(held - 3_000));
  await expect(page.getByText(/^−0:0\d$/)).toBeVisible();

  // Played on from there: the moment shown moves forward, then holds again.
  await page.getByRole("button", { name: "Play" }).click();
  await expect(live).toHaveAttribute("data-playing", "yes");
  await keepsDrawing(page.getByRole("region", { name: "Plot of role:gripper.opening" }));
  await expect.poll(async () => Number(await live.getAttribute("data-showing"))).toBeGreaterThan(held - 2_500);
  await page.getByRole("button", { name: "Pause" }).click();
  await expect(live).toHaveAttribute("data-playing", "no");
  const stopped = await live.getAttribute("data-showing");
  await page.waitForTimeout(500);
  await expect(live).toHaveAttribute("data-showing", stopped ?? "");
  // Faster, it catches up with now and is live again.
  await choose(page, "Speed", "4×");
  await page.getByRole("button", { name: "Play" }).click();
  await expect(live).toHaveAttribute("data-showing", "live", { timeout: 15_000 });
  await expect(live).toHaveAttribute("data-playing", "no");

  // A span the page keeps of its own: with *All*, once the demo has kept
  // more than a minute, the live view rightly follows now from the bridge.
  await choose(page, "Span", "30 s");
  await page.getByRole("button", { name: "Pause" }).click();
  await page.getByRole("button", { name: "Back to now" }).click();
  await expect(live).toHaveAttribute("data-showing", "live");
  await expect(live).toHaveAttribute("data-looked-back", "no");
  await expect(live.getByText(/^Live( · \d+\sms)?$/)).toBeVisible();

  // Two minutes is more than the page keeps of its own: drawn live from
  // the bridge's last minutes.
  await choose(page, "Span", "2 min");
  await expect(live).toHaveAttribute("data-looked-back", "yes");
  await expect(live).toHaveAttribute("data-showing", "live");
  expect(elsewhere).toEqual([]);
});

test("events marked from the page and sent through the API show on the timeline, with the episode's start and end", async ({
  page,
}) => {
  const elsewhere = requestsLeavingTheMachine(page);
  await page.goto("/");
  const live = page.getByTitle("Live view of the robot");
  await expect(live.getByText(/^Live( · \d+\sms)?$/)).toBeVisible({ timeout: 20_000 });
  const marks = page.getByRole("group", { name: "Mark what happened" });
  const timeline = page.getByRole("group", { name: "What happened" });

  await page.getByRole("button", { name: "Record", exact: true }).click();
  await expect(page.getByText(/^Recording ·/)).toBeVisible();
  // A stretch begun and ended from the page, pressing twice.
  await choose(page, "Kind of event", /Intervention/);
  await marks.getByRole("button", { name: "Begin Intervention" }).click();
  await expect(marks.getByText("Marked the beginning of Intervention")).toBeVisible();
  // A moment from another program, through the API.
  const sent = await page.request.post("/api/episodes/events", {
    headers: { "Content-Type": "application/json" },
    data: JSON.stringify({ kind: "note", text: "from the api" }),
  });
  expect(sent.status()).toBe(201);
  await marks.getByRole("button", { name: "End Intervention" }).click();
  await expect(marks.getByText("Marked the end of Intervention")).toBeVisible();
  await page.getByRole("button", { name: "Stop" }).click();
  await expect(page.getByText("Live, not recording")).toBeVisible();

  // Earlier episodes may be on the timeline too: these are the newest.
  for (const label of ["Episode started", "intervention (page)", "note (api) · from the api", "Episode ended"]) {
    await expect(timeline.getByRole("button", { name: label }).last()).toBeVisible();
  }
  // Opening one shows that moment. Live, the marks move with every frame,
  // so it is opened from the keyboard rather than waiting for it to hold
  // still.
  const note = timeline.getByRole("button", { name: "note (api) · from the api" }).last();
  // A moment is still a target a pointer can hit: 24px each way at least.
  const target = await note.boundingBox();
  expect(target?.width ?? 0).toBeGreaterThanOrEqual(23.5);
  expect(target?.height ?? 0).toBeGreaterThanOrEqual(23.5);
  await note.focus();
  await note.press("Enter");
  await expect(live).not.toHaveAttribute("data-showing", "live");
  // Opened a little before it, playing on.
  await expect(live).toHaveAttribute("data-playing", "yes");
  await page.getByRole("button", { name: "Back to now" }).click();

  // An event the API refuses says why.
  await page.route("**/api/episodes/events", (route) =>
    route.fulfill({
      status: 409,
      json: { code: "events.unknown_kind", message: "The kind of event isn't one that may be sent.", remedy: "Add it to events.toml." },
    }),
  );
  // Where the key goes, should it be taken by something else than the
  // marks: once in a while it sent nothing here.
  const focused = await page.evaluate(() => document.activeElement?.outerHTML.slice(0, 200) ?? "none");
  test.info().annotations.push({ type: "focused before pressing 1", description: focused });
  const asked = page.waitForRequest((request) => request.url().endsWith("/api/episodes/events"), { timeout: 5_000 });
  await page.keyboard.press("1");
  await asked.catch(() => {
    throw new Error(`pressing 1 sent no event; the focus was on ${focused}`);
  });
  await expect(marks.getByText("The kind of event isn't one that may be sent. Add it to events.toml.")).toBeVisible();
  await page.unroute("**/api/episodes/events");

  // Found again among the episodes by what happened in it, once the worker
  // has read its events: the newest with an intervention.
  await open(page, /^Episodes/);
  const episodes = page.getByRole("tabpanel");
  await choose(page, "With an event of kind", /intervention/i);
  const newest = episodes.getByRole("button", { name: /Intervention/ }).first();
  await expect(newest).toBeVisible({ timeout: 30_000 });
  await expect(newest).toContainText(/2 Intervention/);
  await expect(newest).toContainText(/1 Note/);
  await newest.click();
  const happened = episodes.getByRole("table", { name: "Events" });
  // The stretch begun and ended is one row, saying how long it lasted.
  await expect(happened.getByRole("rowheader", { name: /^Intervention · \d+(\.\d)? m?s$/ })).toBeVisible({ timeout: 30_000 });
  await expect(happened.getByRole("rowheader", { name: "Note · from the api" })).toBeVisible();
  await expect(happened.getByRole("rowheader", { name: /^Intervention (began|ended)/ })).toHaveCount(0);
  expect(elsewhere).toEqual([]);
});

/** A binary STL of one triangle a metre wide, as a file to load. */
function triangleStl(): Buffer {
  const bytes = Buffer.alloc(84 + 50);
  bytes.writeUInt32LE(1, 80);
  [0, 0, 0, 1, 0, 0, 0, 1, 0].forEach((value, index) => bytes.writeFloatLE(value, 84 + 12 + index * 4));
  return bytes;
}

test("an environment is placed around the robot, kept in the browser after a reload, and a file it can't load is refused", async ({
  page,
}) => {
  const elsewhere = requestsLeavingTheMachine(page);
  await page.goto("/");
  const live = page.getByTitle("Live view of the robot");
  await expect(live.getByText(/^Live( · \d+\sms)?$/)).toBeVisible({ timeout: 20_000 });
  await page.getByRole("button", { name: "Environment" }).click();
  const environment = page.getByRole("region", { name: "Environment" });

  // A table under the arm.
  await environment.getByRole("button", { name: "Add box" }).click();
  const placing = environment.getByRole("group", { name: "Placing Box" });
  await placing.getByRole("textbox", { name: "Name" }).fill("Table");
  await placing.getByRole("textbox", { name: "Name" }).press("Enter");
  for (const [field, value] of [
    ["position x", "0"],
    ["position z", "-0.02"],
    ["scale x", "1.2"],
    ["scale y", "0.8"],
    ["scale z", "0.04"],
  ] as const) {
    await environment.getByRole("spinbutton", { name: field }).fill(value);
    await environment.getByRole("spinbutton", { name: field }).press("Enter");
  }
  // A part from a CAD file.
  await environment.getByLabel("Load a mesh").setInputFiles({ name: "part.stl", mimeType: "model/stl", buffer: triangleStl() });
  await expect(environment.getByRole("button", { name: "part.stl" })).toBeVisible();
  await expect(live).toHaveAttribute("data-environment", "2");

  // Kept in this browser.
  await page.reload();
  await expect(live.getByText(/^Live( · \d+\sms)?$/)).toBeVisible({ timeout: 20_000 });
  await expect(live).toHaveAttribute("data-environment", "2");
  await page.getByRole("button", { name: "Environment (2)" }).click();
  await environment.getByRole("button", { name: "Table" }).click();
  await expect(environment.getByRole("spinbutton", { name: "scale x" })).toHaveValue("1.2");
  await expect(environment.getByRole("spinbutton", { name: "position z" })).toHaveValue("-0.02");

  // Removed, and a file of another kind refused.
  await environment.getByRole("button", { name: "Remove" }).click();
  await expect(live).toHaveAttribute("data-environment", "1");
  await environment.getByLabel("Load a mesh").setInputFiles({ name: "cell.dae", mimeType: "model/vnd.collada+xml", buffer: Buffer.from("<COLLADA/>") });
  await expect(environment.getByRole("alert")).toContainText("cell.dae isn't a mesh this view loads");
  expect(elsewhere).toEqual([]);
});

test("the robot is framed as it stands, kept in view as it moves, and framed again from the button or F", async ({ page }) => {
  test.setTimeout(90_000);
  const elsewhere = requestsLeavingTheMachine(page);
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Arrange" })).toBeVisible({ timeout: 20_000 });
  const panel = (kind: string, more: object = {}) => ({ kind, height: 1, fields: [], ...more });
  // Two narrow views beside a column of plots.
  await showLayout(page, "Two narrow views", [
    { width: 2, panels: [panel("robot", { view: "front" })] },
    { width: 2, panels: [panel("robot", { view: "side" })] },
    { width: 2, panels: [panel("plot", { fields: ["role:gripper.opening"] })] },
  ]);
  const panels = page.getByRole("group", { name: "The view's panels" });
  const live = panels.getByTitle("Live view of the robot");
  const other = panels.getByTitle("Another view of the robot");
  await expect(live.getByText(/^Live( · \d+\sms)?$/)).toBeVisible({ timeout: 20_000 });
  // Framed once, as it first stands.
  await expect(live).toHaveAttribute("data-framings", "1");
  const scene = await (await page.request.get("/api/robot/scene")).json();
  expect(scene.reach.radius).toBeGreaterThan(0);

  // Framed as it stands now, the arm fills most of each narrow panel's
  // width, or its height while the arm points along the view and is narrow
  // in it: its white and steel shapes alone, its dark drums aside, take over
  // a third of it, where framed by its whole reach they took a fifth.
  await page.keyboard.press("f");
  await expect(live).toHaveAttribute("data-framings", "2");
  for (const view of [live, other]) {
    expect((await view.boundingBox())!.width).toBeLessThan((await view.boundingBox())!.height);
    const span = (await robotSpan(view))!;
    expect(Math.max(span.right - span.left, span.bottom - span.top), "the arm filling a narrow panel").toBeGreaterThan(0.35);
  }

  // As it sweeps across, each view widens to keep all of it in, without framing it again.
  const widenings = async (view: Locator) => Number((await view.getAttribute("data-widenings")) ?? 0);
  // How far the arm is from the panel's nearest edge, as a share of it: none when it touches one.
  const room = async (view: Locator) => {
    const span = await robotSpan(view);
    return span ? Math.min(span.left, span.top, 1 - span.right, 1 - span.bottom) : -1;
  };
  for (const until = Date.now() + 8_000; Date.now() < until; ) {
    for (const view of [live, other]) {
      expect(await room(view), "the arm wholly within the panel").toBeGreaterThan(0.005);
    }
  }
  expect((await widenings(live)) + (await widenings(other))).toBeGreaterThan(0);
  await expect(live).toHaveAttribute("data-framings", "2");

  // Zoomed in by hand, a view is the operator's: it isn't widened again, until framed again from its button.
  // How far in one turn of the wheel takes it doesn't say where the arm is
  // in its sweep, drawn small or large: turned on until the arm reaches an
  // edge, whenever in its sweep this runs. Reaching one is coming within a
  // pixel of it, the room the views kept in view leave beyond: past the
  // left edge the arm is drawn from the panel's second column of pixels.
  const reached = 0.005;
  await other.locator(".orbit").hover();
  await page.mouse.wheel(0, -2_000);
  for (let turns = 0; (await room(other)) >= reached && turns < 8; turns += 1) {
    await page.mouse.wheel(0, -300);
  }
  expect(await room(other), "the arm past the zoomed panel's edge").toBeLessThan(reached);
  const zoomed = await widenings(other);
  await page.waitForTimeout(3_000);
  expect(await widenings(other)).toBe(zoomed);
  // Moving on, the arm is drawn smaller and back away from the edge at
  // times, but within one sweep (12 s) it is back where it reached it;
  // a view widened to keep it in would leave room around it all along.
  await expect
    .poll(() => room(other), { message: "the arm past the zoomed panel's edge as it sweeps", timeout: 13_000 })
    .toBeLessThan(reached);
  await other.getByRole("button", { name: "Frame robot" }).click();
  await expect(live).toHaveAttribute("data-framings", "3");
  await expect.poll(() => room(other), { message: "the arm in view again" }).toBeGreaterThan(0.005);
  await page.keyboard.press("f");
  await expect(live).toHaveAttribute("data-framings", "4");
  // Not while typing.
  await page.getByRole("button", { name: "Environment" }).click();
  await page.getByRole("button", { name: "Add box" }).click();
  await page.getByRole("textbox", { name: "Name" }).press("f");
  await expect(live).toHaveAttribute("data-framings", "4");
  await forgetLayouts(page);
  expect(elsewhere).toEqual([]);
});

test("the robot framed while its view has no size is drawn once the view is shown, at a tablet's width", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 768 });
  await page.goto("/");
  const live = page.getByTitle("Live view of the robot");
  await expect(live.getByText(/^Live( · \d+\sms)?$/)).toBeVisible({ timeout: 20_000 });
  await expect.poll(() => drawnShare(live), { message: "the robot drawn as the page opens" }).toBeGreaterThan(0.02);
  // Hidden, its size is none, and framing it then must not leave it out of sight once shown.
  await live.evaluate((view) => ((view as HTMLElement).style.display = "none"));
  await page.keyboard.press("f");
  await expect(live).toHaveAttribute("data-framings", "2");
  await live.evaluate((view) => ((view as HTMLElement).style.display = ""));
  await expect.poll(() => drawnShare(live), { message: "the robot drawn again once shown" }).toBeGreaterThan(0.02);
});

test("an operator records, looks back and comes back to now from the keyboard, and finds the keys with ?", async ({
  page,
}) => {
  const elsewhere = requestsLeavingTheMachine(page);
  await page.goto("/");
  const live = page.getByTitle("Live view of the robot");
  await expect(live.getByText(/^Live( · \d+\sms)?$/)).toBeVisible({ timeout: 20_000 });
  await page.waitForTimeout(3_000);

  // The keys, listed on ? and hidden on Esc.
  await page.keyboard.press("?");
  const keys = page.getByRole("dialog", { name: "Keyboard shortcuts" });
  await expect(keys).toContainText("Record an episode, or stop recording it");
  await page.keyboard.press("Escape");
  await expect(keys).toBeHidden();

  // R records, and R again stops.
  await page.keyboard.press("r");
  await expect(page.getByText(/^Recording ·/)).toBeVisible();
  await page.waitForTimeout(1_500);
  await page.keyboard.press("r");
  await expect(page.getByText("Live, not recording")).toBeVisible();

  // Space pauses; a few seconds back, Space plays back; Esc comes back to now.
  await page.keyboard.press(" ");
  await expect(live).not.toHaveAttribute("data-showing", "live");
  const held = Number(await live.getAttribute("data-showing"));
  await page.getByRole("slider", { name: "Moment shown" }).fill(String(held - 3_000));
  await page.locator("body").click({ position: { x: 5, y: 5 } });
  await page.keyboard.press(" ");
  await expect(live).toHaveAttribute("data-playing", "yes");
  await page.keyboard.press("Escape");
  await expect(live).toHaveAttribute("data-showing", "live");

  // Not while typing: R in a field types an r, and records nothing.
  await page.getByRole("button", { name: "Environment" }).click();
  await page.getByRole("button", { name: "Add box" }).click();
  const name = page.getByRole("textbox", { name: "Name" });
  await name.press("End");
  await name.press("r");
  await expect(name).toHaveValue("Boxr");
  await page.waitForTimeout(1_000);
  await expect(page.getByText("Live, not recording")).toBeVisible();
  expect(elsewhere).toEqual([]);
});

test("the side panel folds to a strip for a wider view, by its button or P, kept across a reload, and opens again on a tab", async ({
  page,
}) => {
  const elsewhere = requestsLeavingTheMachine(page);
  await page.goto("/");
  const live = page.getByTitle("Live view of the robot");
  await expect(live.getByText(/^Live( · \d+\sms)?$/)).toBeVisible({ timeout: 20_000 });
  const width = async () => (await live.boundingBox())?.width ?? 0;
  const open = await width();
  const panel = page.getByRole("tabpanel");
  const strip = page.getByRole("complementary", { name: "Side panel" });

  // Folded from its edge: the tabs' icons left, the view wider, the header there.
  await page.getByRole("button", { name: "Fold the side panel" }).click();
  await expect(panel).toBeHidden();
  await expect(strip.getByRole("button", { name: "Uploads" })).toBeVisible();
  await expect.poll(width).toBeGreaterThan(open + 200);
  await expect(page.getByRole("banner").getByRole("button", { name: /^Health: / })).toBeVisible();
  await expect(page.getByRole("banner").getByRole("button", { name: "Record", exact: true })).toBeVisible();

  // Kept across a reload, in this browser.
  await page.reload();
  await expect(strip.getByRole("button", { name: "Uploads" })).toBeVisible();
  await expect(panel).toBeHidden();

  // P opens it, and folds it again; the keys say so.
  await page.keyboard.press("p");
  await expect(panel).toBeVisible();
  await page.keyboard.press("p");
  await expect(panel).toBeHidden();
  await page.keyboard.press("?");
  await expect(page.getByRole("dialog", { name: "Keyboard shortcuts" })).toContainText("Fold the side panel");
  await page.keyboard.press("Escape");

  // A tab in the strip opens the panel on that tab.
  await strip.getByRole("button", { name: "Uploads" }).click();
  await expect(page.getByRole("tab", { name: /^Uploads/ })).toHaveAttribute("aria-selected", "true");
  await expect(panel).toBeVisible();
  await expect.poll(width).toBeLessThan(open + 50);

  // The health chip opens it on the tab it points at.
  await page.getByRole("button", { name: "Fold the side panel" }).click();
  await expect(panel).toBeHidden();
  await page.getByRole("banner").getByRole("button", { name: /^Health: / }).click();
  await expect(panel).toBeVisible();
  expect(elsewhere).toEqual([]);
});

test("episodes go up to each destination, one that can't take them says why and is retried, and each is tested", async ({
  page,
}) => {
  const elsewhere = requestsLeavingTheMachine(page);
  await page.goto("/");
  await expect(page.getByText("Live, not recording")).toBeVisible();
  // An episode of its own, uploaded once it is finished and checked.
  await page.getByRole("button", { name: "Record" }).click();
  await expect(page.getByText(/^Recording ·/)).toBeVisible();
  await page.waitForTimeout(2_000);
  await page.getByRole("button", { name: "Stop" }).click();
  await expect(page.getByText("Live, not recording")).toBeVisible();

  await open(page, /^Uploads/);
  // xtask configures a folder, and one under a file, which can't be made.
  const archive = page.getByRole("listitem", { name: "archive", exact: true });
  const nas = page.getByRole("listitem", { name: "nas", exact: true });
  await expect(archive).toContainText(/[1-9]\d* uploaded/, { timeout: 60_000 });
  await expect(nas.getByText(/^[1-9]\d* failed$/)).toHaveClass(/problem/, { timeout: 60_000 });
  await expect(page.getByRole("tab", { name: "Uploads" })).toHaveClass(/alert/);
  const failed = page.getByRole("listitem", { name: / to nas$/ }).first();
  await expect(failed).toContainText("upload.destination_unusable");

  // Retried now rather than in an hour: queued again for the upload lane.
  const retried = page.waitForResponse((response) => response.url().endsWith("/uploads/retry"));
  await failed.getByRole("button", { name: "Retry now" }).click();
  expect((await retried).status()).toBe(202);

  await archive.getByRole("button", { name: "Test" }).click();
  await expect(archive.getByRole("status")).toContainText(/Works: a probe written, read back and removed in \d+ ms/);
  await nas.getByRole("button", { name: "Test" }).click();
  await expect(nas.getByRole("alert")).toBeVisible();
  await expect(nas).toContainText("upload.destination_unusable");

  // The episode's own details say where each of its objects went.
  await open(page, /^Episodes/);
  await page.getByRole("listitem").filter({ has: page.getByTitle("Show this episode in full") }).first().getByTitle("Show this episode in full").click();
  const there = page.getByRole("region", { name: "Upload to archive" });
  await expect(there).toContainText(/uploaded \d{4}-/);
  await expect(there).toContainText(/file:\/\/\/.*\/archive\//);
  await expect(there.getByRole("button", { name: "Copy folder URI" })).toBeVisible();
  // Each object behind how many there are.
  const objects = there.getByRole("table", { name: "Objects at archive" });
  await expect(objects).toBeHidden();
  await there.locator("summary").filter({ hasText: /\d+\s+files\s+·/ }).click();
  await expect(objects.getByRole("row", { name: /recording\.mcap/ })).toBeVisible();
  await expect(objects.getByRole("row", { name: /episode\.json/ })).toBeVisible();
  await expect(page.getByRole("region", { name: "Upload to nas" })).toContainText("upload.destination_unusable");
  // The failed upload is in the summary, unfolded, with a retry beside it.
  const summary = page.getByRole("region", { name: /^Episode / }).getByRole("definition").filter({ hasText: /nas\s+failed/ });
  await expect(summary).toBeVisible();
  const retriedHere = page.waitForResponse((response) => response.url().endsWith("/uploads/retry"));
  await summary.getByRole("button", { name: "Retry" }).click();
  expect((await retriedHere).status()).toBe(202);
  expect(elsewhere).toEqual([]);
});

test("a package's own layout arranges the view, a panel naming what the package lacks saying so", async ({ page }) => {
  // The demo's package as if its layout.toml put the plots first and named
  // a camera it doesn't have.
  await page.route("**/api/layouts", async (route) => {
    const response = await route.fetch();
    const list = (await response.json()) as { package: object | null };
    const panel = (kind: string, more: object = {}) => ({ kind, height: 1, fields: [], missing: [], ...more });
    list.package = {
      source: "package",
      columns: [
        { width: 2, panels: [panel("plot", { fields: ["role:gripper.opening"] }), panel("camera", { stream: "head_camera", missing: ["no stream `head_camera`"] })] },
        { width: 3, panels: [panel("robot", { height: 2 }), panel("events")] },
      ],
    };
    await route.fulfill({ response, json: list });
  });
  await page.goto("/");
  const panels = page.getByRole("group", { name: "The view's panels" });
  // Without a Default, the package's own is the one opened on.
  await expect(page.getByRole("button", { name: /^Layout: / })).toHaveAccessibleName("Layout: Package's", { timeout: 20_000 });
  await expect(panels.getByRole("note")).toHaveText(
    "The camera head_camera can't be shown: no stream `head_camera`. Change the package's layout.toml, or what it declares.",
  );
  await expect(panels.getByRole("region", { name: "Plot of role:gripper.opening" })).toBeVisible();
  // The robot, moved to the second column, still moves.
  await expect(panels.getByTitle("Live view of the robot").getByText(/^Live( · \d+\sms)?$/)).toBeVisible({ timeout: 20_000 });
  await expect(panels.getByRole("region", { name: "What happened" })).toBeVisible();
  // Nothing the layout leaves out is shown: not the demo's wrist camera.
  await expect(panels.getByRole("region", { name: "Cameras" })).toHaveCount(0);
});

test("a replay is arranged by the layout chosen, offering the one its episode was recorded with once", async ({ page }) => {
  // Making the replay, three times over, waits for the worker's other jobs.
  test.setTimeout(240_000);
  await page.goto("/");
  await expect(page.getByText("Live, not recording")).toBeVisible();
  const json = { headers: { "Content-Type": "application/json" }, data: "{}" };
  expect((await page.request.post("/api/episodes/start", json)).status()).toBe(201);
  await page.waitForTimeout(2_000);
  expect((await page.request.post("/api/episodes/stop", json)).status()).toBe(200);
  // As if the episode had been recorded with a layout of its own, naming a
  // camera its package didn't have.
  await page.route("**/replay/opening", async (route) => {
    const response = await route.fetch();
    const opening = (await response.json()) as { layout: object };
    const panel = (kind: string, more: object = {}) => ({ kind, height: 1, fields: [], missing: [], ...more });
    opening.layout = {
      source: "package",
      columns: [{ width: 1, panels: [panel("robot"), panel("camera", { stream: "head_camera", missing: ["no stream `head_camera`"] })] }],
    };
    await route.fulfill({ response, json: opening });
  });
  const saved = (await savedLayouts(page)).length;
  await open(page, /^Episodes/);
  const episode = page.getByRole("listitem").filter({ has: page.getByTitle("Show this episode in full") }).first();
  await episode.getByTitle("Show this episode in full").click();
  const replay = page.getByRole("button", { name: "Replay", exact: true });
  const bar = page.getByRole("status", { name: "Replay" });
  const back = page.getByRole("banner").getByRole("button", { name: "Back to live" });
  const panels = page.getByRole("group", { name: "The view's panels" });
  const gripper = panels.getByRole("region", { name: "Plot of role:gripper.opening" });
  const offer = page.getByRole("region", { name: "Another layout" });
  await replay.click();
  await expect(bar).toContainText(/Episode over/, { timeout: 90_000 });
  // Arranged as the live view is, the episode's own offered, never applied.
  await expect(offer).toContainText("This episode was recorded with another layout than the one shown.");
  await expect(gripper).toBeVisible();
  await expect(panels.getByRole("note")).toHaveCount(0);
  // Above the panels, covering none of them; nothing to arrange on a replay.
  const above = (await offer.boundingBox())!;
  expect(above.y + above.height).toBeLessThanOrEqual((await panels.boundingBox())!.y);
  await expect(page.getByRole("button", { name: "Arrange" })).toHaveCount(0);
  await offer.getByRole("button", { name: "Use the episode's" }).click();
  await expect(offer).toHaveCount(0);
  await expect(panels.getByRole("note")).toContainText("The camera head_camera can't be shown");
  await expect(gripper).toHaveCount(0);
  // For that replay only: nothing saved, and the live view as it was.
  expect(await savedLayouts(page)).toHaveLength(saved);
  await back.click();
  await expect(gripper).toBeVisible();
  // Asked once per episode: replayed again, it is arranged by the one chosen and not asked.
  await replay.click();
  await expect(bar).toContainText(/Episode over/, { timeout: 90_000 });
  await expect(gripper).toBeVisible();
  await expect(offer).toHaveCount(0);
  await back.click();

  // Asked again in a browser that hasn't answered, it is saved as a named layout, then shown.
  await page.evaluate(() => localStorage.removeItem("kapto.layout-answered"));
  await page.reload();
  await open(page, /^Episodes/);
  await episode.getByTitle("Show this episode in full").click();
  await replay.click();
  await expect(bar).toContainText(/Episode over/, { timeout: 90_000 });
  await offer.getByRole("button", { name: "Save it as…" }).click();
  const name = offer.getByRole("textbox", { name: "Name" });
  await expect(name).toHaveValue("Episode's");
  await name.fill("Head camera view");
  await offer.getByRole("button", { name: "Save", exact: true }).click();
  await expect(offer).toHaveCount(0);
  await expect(panels.getByRole("note")).toContainText("The camera head_camera can't be shown");
  const kept = (await savedLayouts(page)).find((each) => each.name === "Head camera view");
  expect(kept?.layout.columns[0]?.panels.map((each) => each.kind)).toEqual(["robot", "camera"]);
  await back.click();
  await expect(page.getByRole("button", { name: /^Layout: / })).toHaveAccessibleName("Layout: Head camera view");
  await forgetLayouts(page);
});

test("a package's layout changed since the browser saw it is offered, never applied, and the old one kept under a name", async ({
  page,
}) => {
  // The demo's package as if its layout.toml were edited between loads.
  const panel = (kind: string) => ({ kind, height: 1, fields: [], missing: [] });
  const own = (...kinds: string[]) => ({ source: "package", columns: [{ width: 1, panels: kinds.map(panel) }] });
  let shipped = own("robot", "events");
  await page.route("**/api/layouts", async (route) => {
    if (route.request().method() !== "GET") {
      return route.fallback();
    }
    const response = await route.fetch();
    const list = (await response.json()) as { package: object | null };
    list.package = shipped;
    await route.fulfill({ response, json: list });
  });
  await page.goto("/");
  const panels = page.getByRole("group", { name: "The view's panels" });
  const list = page.getByRole("button", { name: /^Layout: / });
  const offer = page.getByRole("region", { name: "Another layout" });
  await showLayout(page, "Mine", [
    {
      width: 1,
      panels: [
        { kind: "robot", height: 1 },
        { kind: "plot", height: 1, fields: ["role:gripper.opening"] },
      ],
    },
  ]);
  await expect(list).toHaveAccessibleName("Layout: Mine", { timeout: 20_000 });
  // The first time, the package's is kept as seen without asking.
  await expect(panels.getByRole("region", { name: "Plot of role:gripper.opening" })).toBeVisible();
  await expect(offer).toHaveCount(0);

  // Changed, it is offered above the panels, the one shown kept until a choice is made.
  shipped = own("robot", "health");
  await page.reload();
  await expect(offer).toContainText("The package's layout has changed since this browser last showed it.", { timeout: 20_000 });
  await expect(list).toHaveAccessibleName("Layout: Mine");
  const above = (await offer.boundingBox())!;
  expect(above.y + above.height).toBeLessThanOrEqual((await panels.boundingBox())!.y);
  // A name taken is refused, saying why; another saves the old one, then the new one is shown.
  await offer.getByRole("button", { name: "Save the old one as…" }).click();
  const name = offer.getByRole("textbox", { name: "Name" });
  await expect(name).toHaveValue("Package's (old)");
  await name.fill("mine");
  await offer.getByRole("button", { name: "Save", exact: true }).click();
  await expect(offer.getByRole("alert")).toContainText("Another layout has that name");
  await name.fill("Package's (old)");
  await offer.getByRole("button", { name: "Save", exact: true }).click();
  await expect(offer).toHaveCount(0);
  await expect(list).toHaveAccessibleName("Layout: Package's");
  const old = (await savedLayouts(page)).find((each) => each.name === "Package's (old)");
  expect(old?.layout.columns[0]?.panels.map((each) => each.kind)).toEqual(["robot", "events"]);
  await page.reload();
  await expect(list).toHaveAccessibleName("Layout: Package's", { timeout: 20_000 });
  await expect(offer).toHaveCount(0);

  // Kept as it is, it isn't offered again.
  await list.click();
  await page.getByRole("menuitemradio", { name: "Mine", exact: true }).click();
  shipped = own("health", "robot");
  await page.reload();
  await offer.getByRole("button", { name: "Keep this one" }).click({ timeout: 20_000 });
  await expect(offer).toHaveCount(0);
  await expect(list).toHaveAccessibleName("Layout: Mine");
  await page.reload();
  await expect(list).toHaveAccessibleName("Layout: Mine", { timeout: 20_000 });
  await expect(offer).toHaveCount(0);

  // Used, the new one is shown.
  shipped = own("events", "robot");
  await page.reload();
  await offer.getByRole("button", { name: "Use the new one" }).click({ timeout: 20_000 });
  await expect(list).toHaveAccessibleName("Layout: Package's");
  await expect(panels.getByRole("region", { name: "What happened" })).toBeVisible();
  await forgetLayouts(page);
});

test("Arrange is at the view's top right, above its panels, and pressed while its editor is open under it", async ({ page }) => {
  await page.goto("/");
  const panels = page.getByRole("group", { name: "The view's panels" });
  const arrange = page.getByRole("button", { name: "Arrange" });
  const editor = page.getByRole("region", { name: "Arrange the view" });
  await expect(panels.getByRole("region", { name: "Plot of role:gripper.opening" })).toBeVisible({ timeout: 20_000 });
  const viewport = page.viewportSize();
  for (const size of [
    { width: 1400, height: 900 },
    { width: 1024, height: 768 },
  ]) {
    await page.setViewportSize(size);
    const at = `at ${size.width}×${size.height}`;
    const button = (await arrange.boundingBox())!;
    const view = (await panels.boundingBox())!;
    // At the right edge of the view, on a line of its own above the panels:
    // nothing a panel shows is under it.
    expect(Math.abs(button.x + button.width - (view.x + view.width)), `its right edge ${at}`).toBeLessThan(2);
    expect(button.y + button.height, `its bottom ${at}`).toBeLessThanOrEqual(view.y);
    await expect(arrange).toHaveAttribute("aria-pressed", "false");

    await arrange.click();
    await expect(arrange).toHaveAttribute("aria-pressed", "true");
    await expect(arrange).toHaveAttribute("aria-expanded", "true");
    await expect(editor).toBeVisible();
    // The editor opens right under its button, its right edge on the button's;
    // measured by the box the button opens, its bar and all.
    const box = (await page.locator(`#${await arrange.getAttribute("aria-controls")}`).boundingBox())!;
    const pressed = (await arrange.boundingBox())!;
    expect(box.y - (pressed.y + pressed.height), `the editor's gap under it ${at}`).toBeGreaterThanOrEqual(0);
    expect(box.y - (pressed.y + pressed.height), `the editor's gap under it ${at}`).toBeLessThan(12);
    expect(Math.abs(box.x + box.width - (pressed.x + pressed.width)), `the editor's right edge ${at}`).toBeLessThan(2);
    // Over the panels where there is room, which keep the width they are
    // shown at; above them, never over them, where there isn't.
    const after = (await panels.boundingBox())!;
    if (size.width === 1024) {
      expect(after.y, `the panels' top ${at}`).toBeGreaterThanOrEqual(box.y + box.height);
    } else {
      expect(Math.abs(after.width - view.width), `the panels' width ${at}`).toBeLessThan(1);
      expect(Math.abs(after.x + after.width - (box.x + box.width)), `the panels' right edge ${at}`).toBeLessThan(2);
      expect(box.y + box.height, `the editor over the panels ${at}`).toBeGreaterThan(after.y);
      // Drawn above them, not under: what is at its middle is the editor.
      const over = await page.evaluate(
        ([x, y]) => Boolean(document.elementFromPoint(x!, y!)?.closest("#arranging")),
        [box.x + box.width / 2, box.y + box.height / 2],
      );
      expect(over, `the editor drawn over the panels ${at}`).toBe(true);
    }

    await arrange.click();
    await expect(arrange).toHaveAttribute("aria-pressed", "false");
    await expect(editor).toHaveCount(0);
  }
  if (viewport) {
    await page.setViewportSize(viewport);
  }
});

test("the arranging editor floats over the view at its full width, folds, moves aside, is kept after a reload, and never blocks an edge dragged under it", async ({
  page,
}) => {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Arrange" })).toBeVisible({ timeout: 20_000 });
  const panel = (kind: string, more: object = {}) => ({ kind, height: 1, fields: [], ...more });
  const id = await showLayout(page, "Floating", [
    { width: 1, panels: [panel("robot")] },
    { width: 1, panels: [panel("plot", { fields: ["role:gripper.opening"] })] },
  ]);
  const arrange = page.getByRole("button", { name: "Arrange" });
  const panels = page.getByRole("group", { name: "The view's panels" });
  const editor = page.getByRole("region", { name: "Arrange the view" });
  const box = page.locator("#arranging");
  /** The panels' width, and the columns' and edges' between them, end to end. */
  const widths = () =>
    panels.evaluate((group) => ({
      group: group.getBoundingClientRect().width,
      spanned: group.lastElementChild!.getBoundingClientRect().right - group.firstElementChild!.getBoundingClientRect().left,
    }));
  await expect(panels.getByRole("region", { name: "Plot of role:gripper.opening" })).toBeVisible();
  const shown = (await panels.boundingBox())!;

  // Arranged at the width shown: nothing set aside for the editor.
  await arrange.click();
  await expect(editor).toBeVisible();
  const arranged = (await panels.boundingBox())!;
  expect(Math.abs(arranged.width - shown.width)).toBeLessThan(1);
  const { group, spanned } = await widths();
  expect(Math.abs(spanned - group)).toBeLessThan(1);
  const right = (await box.boundingBox())!;
  expect(Math.abs(right.x + right.width - (arranged.x + arranged.width))).toBeLessThan(2);

  // Folded to its bar, then moved to the view's left.
  const fold = page.getByRole("button", { name: "Fold the editor" });
  await expect(fold).toHaveAttribute("aria-expanded", "true");
  await fold.click();
  const unfold = page.getByRole("button", { name: "Unfold the editor" });
  await expect(unfold).toHaveAttribute("aria-expanded", "false");
  await expect(editor).toBeHidden();
  expect((await box.boundingBox())!.height).toBeLessThan(48);
  // Its bar in the row with Arrange, left of the list of layouts, over no
  // panel: the plot's remove button at the view's top right is reached.
  const folded = (await box.boundingBox())!;
  const list = (await page.getByRole("group", { name: "Layouts" }).boundingBox())!;
  expect(folded.height, "the folded bar as tall as its buttons").toBeGreaterThan(20);
  expect(folded.y + folded.height, "the folded bar above the panels").toBeLessThanOrEqual(arranged.y + 1);
  expect(folded.x + folded.width, "the folded bar left of the list").toBeLessThanOrEqual(list.x + 1);
  await panels.getByRole("button", { name: "Remove the plot of role:gripper.opening" }).click({ trial: true });
  await page.getByRole("button", { name: "Move to the left" }).click();
  await expect.poll(async () => Math.abs((await box.boundingBox())!.x - arranged.x)).toBeLessThan(2);
  expect((await box.boundingBox())!.y + (await box.boundingBox())!.height, "moved left, still above the panels").toBeLessThanOrEqual(arranged.y + 1);

  // Both kept after a reload, in this browser.
  await page.reload();
  await arrange.click();
  await expect(unfold).toHaveAttribute("aria-expanded", "false");
  await expect(editor).toBeHidden();
  await expect.poll(async () => Math.abs((await box.boundingBox())!.x - arranged.x)).toBeLessThan(2);
  await unfold.click();
  await expect(editor).toBeVisible();
  await page.getByRole("button", { name: "Move to the right" }).click();
  await expect.poll(async () => Math.abs((await box.boundingBox())!.x + (await box.boundingBox())!.width - (arranged.x + arranged.width))).toBeLessThan(2);

  // The edge between the columns taken from under the editor into it: it
  // lets the pointer through while held, and the edge is let go there.
  const editorBox = (await box.boundingBox())!;
  const edge = (await panels.getByRole("separator", { name: "Between columns 1 and 2" }).boundingBox())!;
  const from = { x: edge.x + edge.width / 2, y: editorBox.y + editorBox.height + 30 };
  const to = { x: editorBox.x + editorBox.width / 2, y: editorBox.y + editorBox.height / 2 };
  expect(to.x).toBeGreaterThan(from.x);
  expect(from.y).toBeLessThan(edge.y + edge.height);
  const covered = (x: number, y: number) =>
    page.evaluate(([x, y]) => Boolean(document.elementFromPoint(x!, y!)?.closest("#arranging")), [x, y]);
  expect(await covered(to.x, to.y), "the editor covers where the edge is taken to").toBe(true);
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(to.x, to.y, { steps: 8 });
  await expect(box).toHaveCSS("pointer-events", "none");
  expect(await covered(to.x, to.y), "the editor in the way while the edge is held").toBe(false);
  await expect(page.getByText(/^\d+ : \d+$/)).toBeVisible();
  await page.mouse.up();
  await expect(box).toHaveCSS("pointer-events", "auto");
  await expect.poll(async () => (await savedLayout(page, id)).map((column) => column.width)).toEqual([12, expect.any(Number)]);
  const [wide, narrow] = (await savedLayout(page, id)).map((column) => column.width);
  expect(narrow).toBeLessThan(wide!);
  await forgetLayouts(page);
});

/** The list of layouts beside Arrange on `page`: its button, what it says, and picking or doing what it offers. */
function layoutList(page: Page) {
  const list = page.getByRole("button", { name: /^Layout: / });
  const box = page.getByRole("group", { name: "Layouts" });
  return {
    list,
    box,
    pick: async (name: string) => {
      await list.click();
      await page.getByRole("menuitemradio", { name, exact: true }).click();
    },
    act: async (name: string) => {
      await list.click();
      await page.getByRole("menuitem", { name, exact: true }).click();
    },
  };
}

test("layouts are picked from the list beside Arrange, saved as arranged, renamed, duplicated, deleted and saved as Default", async ({
  page,
  browser,
}) => {
  await page.goto("/");
  const panels = page.getByRole("group", { name: "The view's panels" });
  const gripper = panels.getByRole("region", { name: "Plot of role:gripper.opening" });
  await expect(gripper).toBeVisible({ timeout: 20_000 });
  const { list, box, pick, act } = layoutList(page);
  // Without a layout.toml or a Default, the demo's package opens on the one made from its roles.
  await expect(list).toHaveAccessibleName("Layout: Made from roles");
  await list.click();
  await expect(page.getByRole("menuitemradio", { name: "Made from roles" })).toHaveAttribute("aria-checked", "true");
  await page.keyboard.press("Escape");

  // Arranged, it is first saved as a layout of its own, which is then the one shown.
  const arrange = page.getByRole("button", { name: "Arrange" });
  await arrangeFolded(page);
  await panels.getByRole("button", { name: "Remove the plot of role:gripper.opening" }).click();
  await expect(list).toHaveAccessibleName("Layout: Made from roles (edited)");
  await expect(gripper).toHaveCount(0);
  await arrange.click();
  // The one shown is remembered by this browser.
  await page.reload();
  await expect(list).toHaveAccessibleName("Layout: Made from roles (edited)", { timeout: 20_000 });
  await expect(gripper).toHaveCount(0);
  // The one made from roles is still as it was.
  await pick("Made from roles");
  await expect(gripper).toBeVisible();
  await pick("Made from roles (edited)");
  await expect(gripper).toHaveCount(0);

  await act("Rename…");
  const rename = box.getByRole("form", { name: "Rename the layout" });
  await rename.getByRole("textbox").fill("Without the gripper");
  await rename.getByRole("button", { name: "Rename" }).click();
  await expect(list).toHaveAccessibleName("Layout: Without the gripper");
  await expect(box.getByRole("status")).toHaveText("Renamed Without the gripper.");

  // A named one is saved over as it is arranged, keeping its name.
  const [renamed] = await savedLayouts(page);
  const count = (columns: Column[]) => columns.reduce((total, column) => total + column.panels.length, 0);
  await arrange.click();
  await panels.getByRole("button", { name: /^Remove / }).last().click();
  await expect.poll(async () => count(await savedLayout(page, renamed!.id))).toBe(count(renamed!.layout.columns) - 1);
  await arrange.click();
  await expect(list).toHaveAccessibleName("Layout: Without the gripper");

  await act("Duplicate");
  await expect(list).toHaveAccessibleName("Layout: Without the gripper (copy)");
  await act("Delete…");
  await box.getByRole("form", { name: "Delete the layout" }).getByRole("button", { name: "Delete" }).click();
  await expect(box.getByRole("status")).toHaveText("Deleted Without the gripper (copy).");
  await expect(list).toHaveAccessibleName("Layout: Made from roles");
  await list.click();
  await expect(page.getByRole("menuitemradio")).toHaveText([/Without the gripper$/, /Made from roles$/]);
  await page.keyboard.press("Escape");

  // Saved as Default, a browser that hasn't picked one opens on it.
  await pick("Without the gripper");
  await act("Save as Default");
  await expect(box.getByRole("status")).toHaveText("Saved as Default: a browser that hasn't picked a layout opens on it.");
  const other = await browser.newContext({ baseURL: test.info().project.use.baseURL });
  const elsewhere = await other.newPage();
  await elsewhere.goto("/");
  await expect(layoutList(elsewhere).list).toHaveAccessibleName("Layout: Default", { timeout: 20_000 });
  await expect(elsewhere.getByRole("group", { name: "The view's panels" }).getByRole("region", { name: "Plot of role:gripper.opening" })).toHaveCount(0);
  await other.close();
  await forgetLayouts(page);
});

test("a layout exported as a file is imported on a page that never had it as a new named layout", async ({ page, browser }) => {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Arrange" })).toBeVisible({ timeout: 20_000 });
  const panel = (kind: string, more: object = {}) => ({ kind, height: 1, fields: [], ...more });
  await showLayout(page, "Wrist view", [{ width: 1, panels: [panel("robot"), panel("events", { title: "Marks" })] }]);
  const { list, act } = layoutList(page);
  await expect(list).toHaveAccessibleName("Layout: Wrist view", { timeout: 20_000 });
  const downloading = page.waitForEvent("download");
  await act("Export");
  const download = await downloading;
  expect(download.suggestedFilename()).toBe("wrist-view.toml");
  const text = await readFile(await download.path(), "utf8");
  expect(text).toMatch(/^name = "Wrist view"\n\n\[\[columns\]\]\n/);
  await forgetLayouts(page);

  // On a page that never had it, as on another machine.
  const other = await browser.newContext({ baseURL: test.info().project.use.baseURL });
  const fresh = await other.newPage();
  await fresh.goto("/");
  const there = layoutList(fresh);
  await expect(there.list).toHaveAccessibleName("Layout: Made from roles", { timeout: 20_000 });
  const choosing = fresh.waitForEvent("filechooser");
  await there.act("Import…");
  await (await choosing).setFiles({ name: "wrist-view.toml", mimeType: "application/toml", buffer: Buffer.from(text) });
  await expect(there.list).toHaveAccessibleName("Layout: Wrist view");
  await expect(there.box.getByRole("status")).toHaveText("Imported Wrist view.");
  await expect(fresh.getByRole("group", { name: "The view's panels" }).getByRole("region", { name: "Marks" })).toBeVisible();
  await other.close();
  await forgetLayouts(page);
});

test("a layout imported under a name another has is asked for another, and a file that isn't one says where", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Arrange" })).toBeVisible({ timeout: 20_000 });
  await showLayout(page, "Night", [{ width: 1, panels: [{ kind: "health", height: 1 }] }]);
  const { list, box, act } = layoutList(page);
  await expect(list).toHaveAccessibleName("Layout: Night", { timeout: 20_000 });
  const importing = async (name: string, text: string) => {
    const choosing = page.waitForEvent("filechooser");
    await act("Import…");
    await (await choosing).setFiles({ name, mimeType: "application/toml", buffer: Buffer.from(text) });
  };

  await importing("night.toml", 'name = "night"\n\n[[columns]]\npanels = [{ kind = "events", title = "Marks" }]\n');
  const asked = box.getByRole("form", { name: "Import as" });
  await expect(box.getByRole("alert")).toHaveText(/^Another layout has that name: `night` is taken by `night.toml`\. Choose another name/);
  await expect(asked.getByRole("textbox")).toHaveValue("night");
  // Nothing is saved, nor shown, until it has a name of its own.
  await expect(list).toHaveAccessibleName("Layout: Night");
  await asked.getByRole("textbox").fill("Night, imported");
  await asked.getByRole("button", { name: "Import" }).click();
  await expect(list).toHaveAccessibleName("Layout: Night, imported");
  await expect(box.getByRole("status")).toHaveText("Imported Night, imported.");
  await expect(page.getByRole("group", { name: "The view's panels" }).getByRole("region", { name: "Marks" })).toBeVisible();

  await importing("broken.toml", "[[columns]]\npanels = [{ kind = \"radar\" }]\n");
  await expect(box.getByRole("alert")).toHaveText(/^`broken\.toml` line 2: /);
  await expect(list).toHaveAccessibleName("Layout: Night, imported");
  await forgetLayouts(page);
});

test("the operator arranges the view by dragging its panels and the edges between them", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Arrange" })).toBeVisible({ timeout: 20_000 });
  const panel = (kind: string, more: object = {}) => ({ kind, height: 1, fields: [], ...more });
  const id = await showLayout(page, "Dragged", [
    { width: 1, panels: [panel("robot")] },
    { width: 1, panels: [panel("plot", { fields: ["role:gripper.opening"] }), panel("events")] },
  ]);
  const kept = async () => ({ columns: await savedLayout(page, id) });
  const kinds = async () => (await kept()).columns.map((column) => column.panels.map((each) => each.kind));
  await arrangeFolded(page);
  const panels = page.getByRole("group", { name: "The view's panels" });
  const drag = async (from: { x: number; y: number }, to: { x: number; y: number }) => {
    await page.mouse.move(from.x, from.y);
    await page.mouse.down();
    await page.mouse.move(to.x, to.y, { steps: 8 });
    await page.mouse.up();
    await settled(page);
  };
  const middle = (box: { x: number; y: number; width: number; height: number } | null) => ({
    x: (box?.x ?? 0) + (box?.width ?? 0) / 2,
    y: (box?.y ?? 0) + (box?.height ?? 0) / 2,
  });

  // The marks' panel dragged by its grip to the robot's left side: a
  // column of its own there.
  const robot = await panels
    .locator(".panel")
    .filter({ has: page.getByRole("button", { name: "Drag the robot panel to another place" }) })
    .boundingBox();
  await drag(middle(await panels.getByRole("button", { name: "Drag the events panel to another place" }).boundingBox()), {
    x: (robot?.x ?? 0) + 4,
    y: (robot?.y ?? 0) + 150,
  });
  await expect.poll(kinds).toEqual([["events"], ["robot"], ["plot"]]);

  // Dropped on its own place, nothing moves.
  const before = await kept();
  const grip = middle(await panels.getByRole("button", { name: "Drag the robot panel to another place" }).boundingBox());
  await drag(grip, { x: grip.x, y: grip.y + 5 });
  expect(await kept()).toEqual(before);

  // The edge between the robot and the plot dragged right: the robot's
  // column wider than the plot's, the same whole shares kept.
  const edge = panels.getByRole("separator", { name: "Between columns 2 and 3" });
  const at = middle(await edge.boundingBox());
  // The shares it gives said by the pointer while it is held, gone once let go.
  const said = page.getByText(/^\d+ : \d+$/);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await page.mouse.move(at.x + 200, at.y, { steps: 8 });
  await expect(said).toHaveText(/^12 : \d+$/);
  await page.mouse.up();
  await expect(said).toHaveCount(0);
  await expect.poll(async () => (await kept()).columns.map((column) => column.width)).toEqual([expect.any(Number), 12, expect.any(Number)]);
  const [, wide, narrow] = (await kept()).columns.map((column) => column.width);
  expect(narrow).toBeLessThan(wide!);
  // And by the keyboard, a share at a time.
  await edge.focus();
  await page.keyboard.press("ArrowLeft");
  await expect.poll(async () => (await kept()).columns[1]!.width).toBe(11);
  await expect(edge).toHaveAttribute("aria-valuenow", "11");
  // Said for a moment after the key, then gone.
  await expect(said).toHaveText(/^11 : \d+$/);
  await expect(said).toHaveCount(0, { timeout: 5_000 });

  // A grip moved by the arrow keys keeps the focus as its panel goes: the
  // plot to the robot's column, under it, then removed from the view.
  const plot = panels.getByRole("button", { name: "Drag the plot of role:gripper.opening to another place" });
  await plot.focus();
  await page.keyboard.press("ArrowLeft");
  await expect.poll(kinds).toEqual([["events"], ["robot", "plot"]]);
  await expect(plot).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await expect.poll(kinds).toEqual([["events"], ["plot", "robot"]]);
  await expect(plot).toBeFocused();
  // Already first in the first place it can go: nothing moves.
  await page.keyboard.press("ArrowUp");
  expect(await kinds()).toEqual([["events"], ["plot", "robot"]]);
  // The folded editor sits beside Arrange, so the plot's corner at the view's top right is reached as it is.
  await panels.getByRole("button", { name: "Remove the plot of role:gripper.opening" }).click();
  await expect.poll(kinds).toEqual([["events"], ["robot"]]);
  await forgetLayouts(page);
});

test("a panel carried follows the pointer, the others making room for it before the drop, Escape putting them back, the keyboard sliding them too", async ({
  page,
}) => {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Arrange" })).toBeVisible({ timeout: 20_000 });
  const panel = (kind: string, more: object = {}) => ({ kind, height: 1, fields: [], ...more });
  const id = await showLayout(page, "Carried", [
    { width: 1, panels: [panel("robot")] },
    { width: 1, panels: [panel("plot", { fields: ["role:gripper.opening"] }), panel("events")] },
  ]);
  const kinds = async () => (await savedLayout(page, id)).map((column) => column.panels.map((each) => each.kind));
  await arrangeFolded(page);
  const panels = page.getByRole("group", { name: "The view's panels" });
  /** The panels as the page shows them now, column by column, the one carried in brackets where it would land. */
  const shown = () =>
    panels.evaluate((group) =>
      [...group.querySelectorAll(":scope > .column")].map((column) =>
        [...column.querySelectorAll(":scope > .panel")].map((each) => {
          const kind = /^Drag the (\w+)/.exec(each.querySelector(".grip:not(.remove)")?.getAttribute("aria-label") ?? "")?.[1] ?? "?";
          return each.classList.contains("shadow") ? `(${kind})` : kind;
        }),
      ),
    );
  // Every slide the page starts, by the key of what slides.
  await page.evaluate(() => {
    const slid: string[] = [];
    (window as unknown as { slid: string[] }).slid = slid;
    const animate = Element.prototype.animate;
    Element.prototype.animate = function (this: HTMLElement, ...given: Parameters<Element["animate"]>) {
      slid.push(this.dataset.key ?? "");
      return animate.apply(this, given);
    };
  });
  const slides = () => page.evaluate(() => (window as unknown as { slid: string[] }).slid.length);
  const middle = (box: { x: number; y: number; width: number; height: number } | null) => ({
    x: (box?.x ?? 0) + (box?.width ?? 0) / 2,
    y: (box?.y ?? 0) + (box?.height ?? 0) / 2,
  });
  const robot = panels.locator(".panel").filter({ has: page.getByRole("button", { name: "Drag the robot panel to another place" }) });
  const grip = panels.getByRole("button", { name: "Drag the events panel to another place" });
  const copy = page.locator(".carried-copy");
  const tall = (await robot.boundingBox())!;
  const under = { x: tall.x + tall.width / 2, y: tall.y + tall.height * 0.9 };

  // Held and carried under the robot: a see-through copy of it under the
  // pointer, the robot making room for it and the plot taking its
  // column, before anything is let go of or saved.
  const from = middle(await grip.boundingBox());
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(under.x, under.y, { steps: 8 });
  await expect(copy).toBeVisible();
  await expect(copy).toContainText("Marks");
  const held = (await copy.boundingBox())!;
  expect(under.x).toBeGreaterThan(held.x);
  expect(under.x).toBeLessThan(held.x + held.width);
  expect(under.y).toBeGreaterThan(held.y);
  expect(under.y).toBeLessThan(held.y + held.height);
  await expect.poll(shown).toEqual([["robot", "(events)"], ["plot"]]);
  expect((await robot.boundingBox())!.height).toBeLessThan(tall.height * 0.75);
  expect(await slides()).toBeGreaterThan(0);
  expect(await kinds()).toEqual([["robot"], ["plot", "events"]]);

  // Escape puts everything back, and letting go after changes nothing.
  await page.keyboard.press("Escape");
  await expect(copy).toHaveCount(0);
  await expect.poll(shown).toEqual([["robot"], ["plot", "events"]]);
  await page.mouse.up();
  expect(await kinds()).toEqual([["robot"], ["plot", "events"]]);
  await expect(page.getByRole("button", { name: "Arrange" })).toHaveAttribute("aria-pressed", "true");
  await settled(page);

  // Carried there again and dropped: it lands as it was shown.
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(under.x, under.y, { steps: 8 });
  await expect.poll(shown).toEqual([["robot", "(events)"], ["plot"]]);
  await page.mouse.up();
  await expect(copy).toHaveCount(0);
  await expect.poll(shown).toEqual([["robot", "events"], ["plot"]]);
  await expect.poll(kinds).toEqual([["robot", "events"], ["plot"]]);

  // By the keyboard, the panels slide to each new place the same way.
  const before = await slides();
  await panels.getByRole("button", { name: "Drag the events panel to another place" }).focus();
  await page.keyboard.press("ArrowUp");
  await expect.poll(kinds).toEqual([["events", "robot"], ["plot"]]);
  expect(await slides()).toBeGreaterThan(before);
  // Not where the operator asked for less motion.
  await page.emulateMedia({ reducedMotion: "reduce" });
  const still = await slides();
  await page.keyboard.press("ArrowDown");
  await expect.poll(kinds).toEqual([["robot", "events"], ["plot"]]);
  expect(await slides()).toBe(still);
  await page.emulateMedia({ reducedMotion: null });
  await settled(page);

  // At a tablet's width, the columns one under another, the same turned:
  // the plot carried to the right of the robot, its row making room.
  const viewport = page.viewportSize();
  await page.setViewportSize({ width: 1024, height: 768 });
  const row = (await robot.boundingBox())!;
  const plot = middle(await panels.getByRole("button", { name: "Drag the plot of role:gripper.opening to another place" }).boundingBox());
  await page.mouse.move(plot.x, plot.y);
  await page.mouse.down();
  await page.mouse.move(row.x + row.width * 0.9, row.y + row.height / 2, { steps: 8 });
  await expect.poll(shown).toEqual([["robot", "(plot)", "events"]]);
  expect((await robot.boundingBox())!.width).toBeLessThan(row.width * 0.75);
  await page.mouse.up();
  await expect.poll(kinds).toEqual([["robot", "plot", "events"]]);
  if (viewport) {
    await page.setViewportSize(viewport);
  }
  await forgetLayouts(page);
});

test("a panel is given a title of its own by clicking its name while arranging, kept after a reload, and cleared again", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Arrange" })).toBeVisible({ timeout: 20_000 });
  const panel = (kind: string, more: object = {}) => ({ kind, height: 1, fields: [], ...more });
  const id = await showLayout(page, "Titled", [
    { width: 1, panels: [panel("robot")] },
    { width: 1, panels: [panel("plot", { fields: ["role:gripper.opening"] }), panel("events")] },
  ]);
  const panels = page.getByRole("group", { name: "The view's panels" });
  const kept = async () => (await savedLayout(page, id)).map((column) => column.panels.map((each) => each.title ?? null));
  await arrangeFolded(page);

  // Its name clicked: a field in its place, the made name shown while empty.
  await panels.getByRole("button", { name: "Drag the plot of role:gripper.opening to another place" }).click();
  const field = panels.getByRole("textbox", { name: "Title of the plot of role:gripper.opening" });
  await expect(field).toBeFocused();
  await expect(field).toHaveAttribute("placeholder", "role:gripper.opening");
  await field.fill("Gripper");
  await field.press("Enter");
  await expect.poll(kept).toEqual([[null], ["Gripper", null]]);
  const grip = panels.getByRole("button", { name: "Drag the panel Gripper to another place" });
  await expect(grip).toHaveText("Gripper");
  await expect(grip).toBeFocused();

  // Escape leaves it as it was; Enter on the grip opens the field as a click does.
  await grip.press("Enter");
  await panels.getByRole("textbox", { name: "Title of the panel Gripper" }).fill("Something else");
  await page.keyboard.press("Escape");
  await expect(grip).toBeVisible();
  expect(await kept()).toEqual([[null], ["Gripper", null]]);
  // The events' panel titled, saved as the field is left.
  await panels.getByRole("button", { name: "Drag the events panel to another place" }).click();
  await panels.getByRole("textbox", { name: "Title of the events panel" }).fill("What the operator marked");
  await page.getByRole("button", { name: "Arrange" }).click();
  await expect.poll(kept).toEqual([[null], ["Gripper", "What the operator marked"]]);

  // After a reload, shown in place of the ones made from what they show.
  await page.reload();
  await expect(panels.getByRole("region", { name: "Gripper, plot of role:gripper.opening" })).toBeVisible({ timeout: 20_000 });
  await expect(panels.getByRole("region", { name: "What the operator marked" })).toBeVisible();
  await expect(panels.getByText("What the operator marked", { exact: true })).toBeVisible();

  // Emptied, the plot is named from what it shows again.
  await page.getByRole("button", { name: "Arrange" }).click();
  await panels.getByRole("button", { name: "Drag the panel Gripper to another place" }).click();
  await panels.getByRole("textbox", { name: "Title of the panel Gripper" }).fill("");
  await page.keyboard.press("Enter");
  await expect.poll(kept).toEqual([[null], [null, "What the operator marked"]]);
  await expect(panels.getByRole("button", { name: "Drag the plot of role:gripper.opening to another place" })).toHaveText("role:gripper.opening");
  await forgetLayouts(page);
});

test("a named layout naming a field the package lacks says so in its place", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Arrange" })).toBeVisible({ timeout: 20_000 });
  const panel = (kind: string, more: object = {}) => ({ kind, height: 1, fields: [], ...more });
  await showLayout(page, "Torques", [{ width: 1, panels: [panel("robot"), panel("plot", { fields: ["arm_joints.torques"] })] }]);
  const panels = page.getByRole("group", { name: "The view's panels" });
  await expect(panels.getByRole("note")).toHaveText(
    "The plot of arm_joints.torques can't be shown: `arm_joints` decodes no field `torques`. Remove it, or change it, with Arrange.",
    { timeout: 20_000 },
  );
  await forgetLayouts(page);
});

test("pointing at a plot says the time there and each value, and stops when the pointer leaves", async ({ page }) => {
  await page.goto("/");
  const plot = page.getByRole("region", { name: "Plot of role:gripper.opening" });
  // Its first samples come a moment after the page opens.
  await expect.poll(async () => Number(await plot.getAttribute("data-points")), { timeout: 20_000 }).toBeGreaterThan(0);
  await keepsDrawing(plot);
  const tip = plot.getByRole("tooltip");
  await expect(tip).toBeHidden();
  const chart = plot.locator(".u-over").first();
  const box = (await chart.boundingBox())!;
  await page.mouse.move(box.x + box.width * 0.75, box.y + box.height / 2);
  await expect(tip).toBeVisible();
  await expect(tip).toContainText(/^arm_joints · \d{2}:\d{2}:\d{2}\.\d{3}/);
  await expect(tip.locator("dt")).toHaveText(["gripper.opening"]);
  await expect(tip.locator("dd")).toHaveText([/^-?\d/]);
  // Beside the pointer, inside the plot.
  const shown = (await tip.boundingBox())!;
  const panel = (await plot.boundingBox())!;
  expect(shown.x).toBeGreaterThanOrEqual(panel.x);
  expect(shown.x + shown.width).toBeLessThanOrEqual(panel.x + panel.width + 1);
  await page.mouse.move(box.x + box.width / 2, box.y - 40);
  await expect(tip).toBeHidden();
});

test("an episode deleted goes to the bin, is restored from it, and a refused deletion says why", async ({ page }) => {
  const json = { headers: { "Content-Type": "application/json" }, data: "{}" };
  await page.goto("/");
  await expect(page.getByText("Live, not recording")).toBeVisible({ timeout: 20_000 });
  expect((await page.request.post("/api/episodes/start", json)).status()).toBe(201);
  await page.waitForTimeout(1_500);
  expect((await page.request.post("/api/episodes/stop", json)).status()).toBe(200);
  await open(page, /^Episodes/);
  const listed = page.getByRole("listitem").filter({ has: page.getByTitle("Show this episode in full") });
  await listed.first().getByTitle("Show this episode in full").click();
  const details = page.getByRole("region", { name: /^Episode / });
  const id = ((await details.getAttribute("aria-label")) ?? "").replace("Episode ", "");
  const row = page.getByRole("listitem").filter({ has: page.getByRole("region", { name: `Episode ${id}` }) });

  // Refused: the page says why, and the episode stays.
  await page.route(`**/api/episodes/${id}`, async (route) => {
    if (route.request().method() !== "DELETE") {
      return route.continue();
    }
    return route.fulfill({
      status: 409,
      json: { code: "api.episode_in_bin", message: "The episode is in the bin already", remedy: "Put it back with POST /api/episodes/{id}/restore." },
    });
  });
  await details.getByRole("button", { name: "Delete…" }).click();
  await details.getByRole("group", { name: "Delete this episode" }).getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByRole("alert").filter({ hasText: "Put it back with" })).toBeVisible();
  await page.unroute(`**/api/episodes/${id}`);

  // Deleted, the episode still open: gone from the list, in the bin, restored.
  await details.getByRole("button", { name: "Delete…" }).click();
  await details.getByRole("group", { name: "Delete this episode" }).getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByRole("button", { name: new RegExp(id.slice(0, 8)) })).toHaveCount(0);
  await expect(row).toHaveCount(0);
  await page.getByRole("button", { name: "In the bin" }).click();
  await expect(page.getByRole("button", { name: "In the bin" })).toHaveAttribute("aria-pressed", "true");
  await listed.first().getByTitle("Show this episode in full").click();
  const binned = page.getByRole("region", { name: `Episode ${id}` });
  await expect(binned.getByRole("group", { name: "In the bin" })).toContainText("deleted for good about");
  await binned.getByRole("button", { name: "Restore" }).click();
  await expect(page.getByText("The bin is empty.")).toBeVisible();
  await page.getByRole("button", { name: "In the bin" }).click();
  await expect(listed.first()).toBeVisible();
});

test("the robot isn't drawn while no panel shows it, and is drawn standing as it does now once one does", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Arrange" })).toBeVisible({ timeout: 20_000 });
  const panel = (kind: string, more: object = {}) => ({ kind, height: 1, fields: [], ...more });
  await showLayout(page, "Robot and a plot", [
    { width: 1, panels: [panel("robot")] },
    { width: 1, panels: [panel("plot", { fields: ["role:gripper.opening"] })] },
  ]);
  const live = page.getByTitle("Live view of the robot");
  const count = async (name: string) => Number(await live.getAttribute(name));
  await expect.poll(() => count("data-draws"), { timeout: 20_000 }).toBeGreaterThan(10);

  // The robot's panel removed: frames keep coming, and the robot is posed by
  // them, but nothing of it is drawn.
  await arrangeFolded(page);
  const panels = page.getByRole("group", { name: "The view's panels" });
  await panels.getByRole("button", { name: "Remove the robot panel" }).click();
  await expect(panels.locator(".slot")).toHaveCount(0);
  // A frame for anything drawn before it went.
  await page.waitForTimeout(100);
  const draws = await count("data-draws");
  const frames = await count("data-frames");
  await expect.poll(() => count("data-frames")).toBeGreaterThan(frames + 20);
  expect(await count("data-draws")).toBe(draws);

  // Shown again: drawn at once, standing as the newest frame has it.
  const since = await count("data-frames");
  await page.getByRole("button", { name: "Unfold the editor" }).click();
  await choose(page, "Shows", /^Robot$/);
  await choose(page, "In", "a new column");
  await page.getByRole("region", { name: "Arrange the view" }).getByRole("button", { name: "Add" }).click();
  await expect(panels.getByTitle("Live view of the robot")).toBeVisible();
  await expect.poll(() => count("data-draws"), { timeout: 1_000 }).toBeGreaterThan(draws);
  expect(await count("data-drawn-frame")).toBeGreaterThanOrEqual(since);
  await forgetLayouts(page);
});

test("the robot is seen from two sides at once, both views moving with it, and a fifth view is refused", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Arrange" })).toBeVisible({ timeout: 20_000 });
  const panel = (kind: string, more: object = {}) => ({ kind, height: 1, fields: [], ...more });
  await showLayout(page, "Two sides", [
    { width: 1, panels: [panel("robot", { view: "front" })] },
    { width: 1, panels: [panel("robot", { view: "top" })] },
  ]);
  const panels = page.getByRole("group", { name: "The view's panels" });
  const front = panels.getByTitle("Live view of the robot");
  const top = panels.getByTitle("Another view of the robot");
  await expect(front.getByText(/^Live( · \d+\sms)?$/)).toBeVisible({ timeout: 20_000 });
  // Each panel draws the robot, from its own side: the two pictures differ.
  await expect.poll(() => drawnShare(front), { message: "the robot drawn from the front" }).toBeGreaterThan(0.02);
  await expect.poll(() => drawnShare(top), { message: "the robot drawn from above" }).toBeGreaterThan(0.02);
  expect(await changedShare(top, await pictureOf(front))).toBeGreaterThan(0.02);
  // One scene posed once a frame: both views move as the arm does.
  const [frontBefore, topBefore] = [await pictureOf(front), await pictureOf(top)];
  await expect.poll(() => changedShare(front, frontBefore), { message: "the front view moving" }).toBeGreaterThan(0.001);
  await expect.poll(() => changedShare(top, topBefore), { message: "the view from above moving" }).toBeGreaterThan(0.001);
  // Each view framed from its own button, and every view by F, each counted once.
  const framings = Number(await front.getAttribute("data-framings"));
  await top.getByRole("button", { name: "Frame robot" }).click();
  await expect(front).toHaveAttribute("data-framings", String(framings + 1));
  await page.keyboard.press("f");
  await expect(front).toHaveAttribute("data-framings", String(framings + 2));

  // Four views at most: a fifth isn't offered, and the server refuses a layout with one.
  await showLayout(page, "Four sides", [{ width: 1, panels: ["front", "side", "top", null].map((view) => panel("robot", { view })) }]);
  await page.getByRole("button", { name: "Arrange" }).click();
  await choose(page, "Shows", /^Robot$/);
  const editor = page.getByRole("region", { name: "Arrange the view" });
  await expect(editor.getByText("4 views of the robot is as many as the page draws.")).toBeVisible();
  await expect(editor.getByRole("button", { name: "Add" })).toBeDisabled();
  const five = { columns: [{ width: 1, panels: Array.from({ length: 5 }, () => panel("robot")) }] };
  const refused = await page.request.post("/api/layout/check", { data: five });
  expect(refused.status()).toBe(409);
  expect(((await refused.json()) as { code: string }).code).toBe("layout.too_many_views");
  await forgetLayouts(page);
});

test("where an operator leaves a view of the robot while arranging is kept with the layout, and only then", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Arrange" })).toBeVisible({ timeout: 20_000 });
  const panel = (kind: string, more: object = {}) => ({ kind, height: 1, fields: [], ...more });
  const id = await showLayout(page, "Left there", [
    { width: 1, panels: [panel("robot")] },
    { width: 1, panels: [panel("robot", { view: "side" })] },
  ]);
  const panels = page.getByRole("group", { name: "The view's panels" });
  const other = panels.getByTitle("Another view of the robot");
  await expect(panels.getByTitle("Live view of the robot").getByText(/^Live( · \d+\sms)?$/)).toBeVisible({ timeout: 20_000 });
  const turn = async () => {
    const box = (await other.locator(".orbit").boundingBox())!;
    await page.mouse.move(box.x + box.width / 2, box.y + box.height * 0.7);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width / 2 - 120, box.y + box.height * 0.6, { steps: 8 });
    await page.mouse.up();
  };
  // Turned while only looking: the layout stays as it was.
  await turn();
  await page.waitForTimeout(500);
  expect((await savedLayout(page, id))[1]!.panels[0]!.view).toBe("side");

  // Turned while arranging: kept as where it was left, in the robot's frame.
  await arrangeFolded(page);
  await turn();
  await expect.poll(async () => (await savedLayout(page, id))[1]!.panels[0]!.view).toMatchObject({ from: expect.any(Array), at: expect.any(Array) });
  const left = (await savedLayout(page, id))[1]!.panels[0]!.view as { from: number[]; at: number[] };
  expect(left.from).toHaveLength(3);
  // Turned away from its side: no longer looking along y alone.
  expect(Math.abs(left.from[0]! - left.at[0]!)).toBeGreaterThan(0.005);
  // The other view kept framing the robot by default.
  expect((await savedLayout(page, id))[0]!.panels[0]!.view ?? null).toBeNull();
  // Opened again, the view is where it was left, and is drawn.
  await page.reload();
  await expect(other).toBeVisible({ timeout: 20_000 });
  await expect.poll(() => drawnShare(other), { message: "the view drawn from where it was left" }).toBeGreaterThan(0.02);
  await forgetLayouts(page);
});

test("a column of more plots than fit scrolls, each plot keeping room for its chart", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Arrange" })).toBeVisible({ timeout: 20_000 });
  const panel = (kind: string, more: object = {}) => ({ kind, height: 1, fields: [], ...more });
  // As a robot of many streams is shown by the layout made for it.
  const plots = Array.from({ length: 13 }, () => panel("plot", { fields: ["arm_joints.joint_positions", "role:gripper.opening"] }));
  await showLayout(page, "Many plots", [{ width: 3, panels: [panel("robot")] }, { width: 2, panels: plots }]);
  const charts = page.getByRole("group", { name: "The view's panels" }).locator(".uplot canvas");
  await expect(charts).toHaveCount(13, { timeout: 20_000 });
  for (const chart of await charts.all()) {
    await chart.scrollIntoViewIfNeeded();
    await expect(chart).toBeInViewport({ ratio: 1 });
    expect((await chart.boundingBox())?.height).toBeGreaterThanOrEqual(80);
  }
  await forgetLayouts(page);
});

test("the edge between two plots in a column of more than fit resizes them both", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Arrange" })).toBeVisible({ timeout: 20_000 });
  const panel = (kind: string, more: object = {}) => ({ kind, height: 1, fields: [], ...more });
  // As a robot of many streams is shown by the layout made for it.
  const plots = Array.from({ length: 13 }, () => panel("plot", { fields: ["arm_joints.joint_positions", "role:gripper.opening"] }));
  await showLayout(page, "Many plots", [{ width: 3, panels: [panel("robot")] }, { width: 2, panels: plots }]);
  await arrangeFolded(page);
  const panels = page.getByRole("group", { name: "The view's panels" });
  const column = panels.locator(".column").nth(1);
  const heights = async () => Promise.all([0, 1, 2].map(async (at) => (await column.locator(":scope > .panel").nth(at).boundingBox())?.height ?? 0));
  const shares = async () => (await heights()).map((each) => Math.round(each / least!));
  const edge = column.getByRole("separator").first();
  const drag = async (by: number) => {
    const box = (await edge.boundingBox())!;
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2 + by, { steps: 8 });
    await page.mouse.up();
  };
  // Every plot at its least height, one share: more than the column holds.
  const [least] = await heights();
  expect(await column.evaluate((box) => box.scrollHeight > box.clientHeight)).toBe(true);

  // Dragged down, the plot above grows by a share, the one below kept at its least.
  await drag(least! * 1.2);
  await expect.poll(heights).toEqual([expect.closeTo(least! * 2, 0), expect.closeTo(least!, 0), expect.closeTo(least!, 0)]);
  // Dragged back up past it, the plot above shrinks and the one below grows.
  await drag(-least! * 1.2);
  await expect.poll(shares).toEqual([1, 2, 1]);
  // And by the keyboard, a share at a time, even between two at their least.
  await edge.focus();
  await page.keyboard.press("ArrowDown");
  await expect.poll(shares).toEqual([2, 1, 1]);
  await column.getByRole("separator").nth(1).focus();
  await page.keyboard.press("ArrowUp");
  await expect.poll(shares).toEqual([2, 1, 2]);
  await forgetLayouts(page);
});

test("streams with long names still fit the side panel with every count", async ({ page }) => {
  const long = { arm_joints: "front_left_actuator_calibration_offsets", wrist_camera: "rear_conveyor_belt_motor_temperatures" };
  await page.route("**/api/status", async (route) => {
    const status = await (await route.fetch()).json();
    for (const stream of status.capture?.streams ?? []) {
      stream.stream = long[stream.stream as keyof typeof long] ?? stream.stream;
      // As after days of recording at 2 kHz.
      stream.received = 999_999_999;
    }
    await route.fulfill({ json: status });
  });
  for (const size of [
    { width: 1400, height: 900 },
    { width: 1024, height: 768 },
  ]) {
    await page.setViewportSize(size);
    await page.goto("/");
    await open(page, /^Live/);
    await expect(page.locator("aside").getByRole("rowheader", { name: /^front_left_actuator/ })).toBeVisible({ timeout: 20_000 });
    await fitsPanel(page, `with long stream names at ${size.width}×${size.height}`);
    // A name breaks only after an underscore: no word of it is split.
    const split = await page.locator("aside .name").evaluateAll((names) =>
      names.flatMap((name) =>
        [...name.childNodes]
          .filter((node) => node.nodeType === Node.TEXT_NODE)
          .filter((node) => {
            const range = document.createRange();
            range.selectNodeContents(node);
            return range.getClientRects().length > 1;
          })
          .map((node) => node.textContent),
      ),
    );
    expect(split, `words split at ${size.width}×${size.height}`).toEqual([]);
  }
});

test("the demo's wrist camera is shown live beside the arm", async ({ page }) => {
  const elsewhere = requestsLeavingTheMachine(page);
  await page.goto("/");
  const cameras = page.getByRole("region", { name: "Cameras" });
  const picture = cameras.getByRole("img", { name: "wrist_camera, its newest picture" });
  await expect(picture).toBeVisible({ timeout: 20_000 });
  // Its pictures keep coming, decoded by the browser at the width they are
  // shown at, never wider than the camera's 640.
  const figure = cameras.locator("figure").first();
  const seen = Number(await figure.getAttribute("data-pictures"));
  await expect.poll(async () => Number(await figure.getAttribute("data-pictures"))).toBeGreaterThan(seen + 10);
  const shownWidth = await picture.evaluate((element) => Math.ceil(element.clientWidth * window.devicePixelRatio));
  await expect.poll(() => picture.locator("canvas").evaluate((canvas: HTMLCanvasElement) => canvas.width)).toBe(Math.min(shownWidth, 640));
  // How far behind it is, kept for whoever asks: said only once it is long.
  await expect(figure).toHaveAttribute("data-delay-ms", /^\d+$/);
  // Beside the robot, which still moves.
  await expect(page.getByTitle("Live view of the robot").getByText(/^Live( · \d+\sms)?$/)).toBeVisible();
  // Its caption says on hover what became of its frames on their way to
  // the page, in capture and in the viewer bridge, and of its pictures for
  // this page; the side panel's loss table doesn't.
  await expect(figure.locator("figcaption")).toHaveAttribute("title", /Live view: .+ of .+ frames sent/);
  await expect(figure.locator("figcaption")).toHaveAttribute(
    "title",
    /Viewer bridge: [\d\s,]+ frames read.*\nThis page: [\d\s,]+ pictures sent/,
  );
  await open(page, /^Live/);
  await expect(page.locator("aside").getByRole("row", { name: /wrist_camera/ })).toBeVisible();
  await expect(page.locator("aside").getByText(/^Live view:/)).toHaveCount(0);
  expect(elsewhere).toEqual([]);
});

test("a live view far behind Kapto says by how much, and a camera whose frames the view skipped says how many", async ({
  page,
}) => {
  // This page's clock a second ahead of Kapto's: every message a second late.
  await page.addInitScript(() => {
    const now = Date.now.bind(Date);
    Date.now = () => now() + 1000;
  });
  // The viewer slow: most of the camera's frames replaced on the way.
  await page.route("**/api/status", async (route) => {
    const status = await (await route.fetch()).json();
    for (const stream of status.capture?.streams ?? []) {
      if (stream.live_view) {
        stream.live_view = { offered: 800, sent: 500, superseded: 280, skipped: 20, not_sent: 0 };
      }
    }
    await route.fulfill({ json: status });
  });
  await page.goto("/");
  const live = page.getByTitle("Live view of the robot");
  const late = live.locator(".said .late");
  await expect(late).toHaveText(/^ · \d{4}\u00a0ms$/, { timeout: 20_000 });
  expect(Number(await live.getAttribute("data-delay-ms"))).toBeGreaterThan(150);
  const figure = page.getByRole("region", { name: "Cameras" }).locator("figure").first();
  await expect(figure.getByText(/^\d{4}\u00a0ms$/)).toBeVisible();
  await expect(figure.getByText("300 not shown")).toBeVisible();
});

test("paused, the demo's camera shows the picture kept nearest the moment, and its newest again back at now", async ({ page }) => {
  await page.goto("/");
  const cameras = page.getByRole("region", { name: "Cameras" });
  await expect(cameras.getByRole("img", { name: "wrist_camera, its newest picture" })).toBeVisible({ timeout: 20_000 });
  // A few seconds of pictures kept, then the view held a moment back.
  await page.waitForTimeout(3_000);
  await page.getByRole("button", { name: "Pause" }).click();
  const kept = cameras.getByRole("img", { name: /^wrist_camera, its picture at \d{2}:\d{2}:\d{2}\.\d{3}$/ });
  // Made smaller by a debug build here, many times slower than a release.
  await expect(kept).toBeVisible({ timeout: 15_000 });
  await expect(cameras.getByText(/^at \d{2}:\d{2}:\d{2}\.\d{3}$/)).toBeVisible();
  // Kept smaller, never wider than the camera's 640.
  expect(await kept.locator("canvas").evaluate((canvas: HTMLCanvasElement) => canvas.width)).toBeLessThanOrEqual(640);
  await page.getByRole("button", { name: "Back to now" }).click();
  await expect(cameras.getByRole("img", { name: "wrist_camera, its newest picture" })).toBeVisible();
});

test("a camera whose pictures can't be shown says why instead", async ({ page }) => {
  const why = "raw pictures in `yuv422`, which the live view can't show: only rgb8, bgr8, rgba8, bgra8 and mono8";
  // The bridge as it is when a camera sends an encoding it can't show: its
  // pictures stop, and the page is told why.
  await page.routeWebSocket(/:\d+\/$/, (page) => {
    const bridge = page.connectToServer();
    bridge.onMessage((message) => {
      if (typeof message !== "string") {
        if (message.subarray(0, 4).toString() === "KVPC") {
          return;
        }
        page.send(message);
        return;
      }
      page.send(message);
      if (message.includes('"links"')) {
        page.send(JSON.stringify({ camera: { stream: 1, unshown: why } }));
      }
    });
  });
  await page.goto("/");
  const cameras = page.getByRole("region", { name: "Cameras" });
  await expect(cameras.getByRole("status")).toHaveText(why, { timeout: 20_000 });
  await expect(cameras.getByRole("img")).toHaveCount(0);
  // The robot is shown all the same.
  await expect(page.getByTitle("Live view of the robot").getByText(/^Live( · \d+\sms)?$/)).toBeVisible();
});

test("a replayed camera steps through every frame recorded, and says why one can't be shown", async ({ page }) => {
  // Making the replay waits for the worker's other jobs.
  test.setTimeout(120_000);
  const elsewhere = requestsLeavingTheMachine(page);
  await page.goto("/");
  await expect(page.getByText("Live, not recording")).toBeVisible();
  const json = { headers: { "Content-Type": "application/json" }, data: "{}" };
  expect((await page.request.post("/api/episodes/start", json)).status()).toBe(201);
  await page.waitForTimeout(3_000);
  expect((await page.request.post("/api/episodes/stop", json)).status()).toBe(200);

  await open(page, /^Episodes/);
  const episode = page.getByRole("listitem").filter({ has: page.getByTitle("Show this episode in full") }).first();
  await episode.getByTitle("Show this episode in full").click();
  await page.getByRole("button", { name: "Replay", exact: true }).click();
  const bar = page.getByRole("status", { name: "Replay" });
  await expect(bar).toContainText(/Episode over/, { timeout: 90_000 });

  // Held on its last moment, the camera shows its frame then: its last,
  // or the one before if the camera sent last, after the arm's last message.
  const cameras = page.getByRole("region", { name: "Cameras" });
  const caption = cameras.getByText(/^frame \d+ of \d+$/);
  await expect(caption).toBeVisible();
  await page.waitForTimeout(500);
  const [last, of] = ((await caption.textContent()) ?? "").match(/\d+/g)?.map(Number) ?? [];
  expect(of! - last!).toBeLessThanOrEqual(1);
  // About thirty a second for three seconds: every frame recorded.
  expect(of).toBeGreaterThan(60);
  await cameras.getByRole("button", { name: "wrist_camera: the frame before" }).click();
  await expect(caption).toHaveText(`frame ${(last ?? 0) - 1} of ${of}`);
  await expect(cameras.getByRole("img", { name: `wrist_camera, frame ${(last ?? 0) - 1}` })).toBeVisible();
  await cameras.getByRole("button", { name: "wrist_camera: the frame before" }).click();
  await expect(caption).toHaveText(`frame ${(last ?? 0) - 2} of ${of}`);
  await cameras.getByRole("button", { name: "wrist_camera: the frame after" }).click();
  await expect(caption).toHaveText(`frame ${(last ?? 0) - 1} of ${of}`);
  // Stepping holds the replay where the frame is.
  await expect(bar).not.toContainText("Playing");

  // A frame that can't be shown says why. The demo's always can, so that
  // answer is given here.
  await page.route("**/cameras/*/frames/*", (route) =>
    route.fulfill({
      status: 409,
      json: {
        code: "viewer.picture_unshown",
        message: "raw pictures in `yuv422`, which the live view can't show: only rgb8, bgr8, rgba8, bgra8 and mono8",
        remedy: "The message says why.",
      },
    }),
  );
  await cameras.getByRole("button", { name: "wrist_camera: the frame before" }).click();
  await expect(cameras.getByRole("status")).toContainText("yuv422");
  expect(elsewhere).toEqual([]);
});

test("nothing in the side panel is cut off, at a laptop's width or a tablet's", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByText("Live, not recording")).toBeVisible();
  // An episode to open, with its details and uploads.
  const json = { headers: { "Content-Type": "application/json" }, data: "{}" };
  expect((await page.request.post("/api/episodes/start", json)).status()).toBe(201);
  await page.waitForTimeout(1_500);
  expect((await page.request.post("/api/episodes/stop", json)).status()).toBe(200);
  for (const size of [
    { width: 1400, height: 900 },
    { width: 1024, height: 768 },
  ]) {
    await page.setViewportSize(size);
    const at = `at ${size.width}×${size.height}`;
    await open(page, /^Live/);
    await expect(page.locator("aside").getByRole("row", { name: /wrist_camera/ })).toBeVisible();
    await fitsPanel(page, `in the Live tab ${at}`);
    // The page fills the window and no more: the footer is in it.
    await expect(page.locator("footer")).toBeInViewport({ ratio: 1 });
    expect(await page.evaluate(() => document.documentElement.scrollHeight), `the page's height ${at}`).toBeLessThanOrEqual(size.height);
    // Each stream's dot stays beside its name, measured together: the
    // counts beside them change every second and may wrap the name again.
    for (const name of ["arm_joints", "wrist_camera"]) {
      const row = page.locator("aside").getByRole("rowheader", { name: new RegExp(`^${name}`) });
      // It shows once the stream's rate is known.
      await expect(row.getByRole("img")).toBeVisible();
      const apart = await row.evaluate((header) => {
        const middle = (element: Element | null) => {
          const box = element?.getBoundingClientRect();
          return box ? box.top + box.height / 2 : Number.NaN;
        };
        return Math.abs(middle(header.querySelector(".name")) - middle(header.querySelector(".dot")));
      });
      expect(apart, `${name}'s dot ${at}`).toBeLessThan(4);
    }
    await open(page, /^Episodes/);
    const episode = page.getByRole("listitem").filter({ has: page.getByTitle("Show this episode in full") }).first();
    if ((await episode.getByRole("button", { expanded: true }).count()) === 0) {
      await episode.getByTitle("Show this episode in full").click();
    }
    await expect(page.getByRole("region", { name: /^Episode / })).toBeVisible();
    await fitsPanel(page, `in the Episodes tab, an episode open, ${at}`);
    await open(page, /^Uploads/);
    await fitsPanel(page, `in the Uploads tab ${at}`);
    await open(page, /^Robot/);
    await fitsPanel(page, `in the Robot tab ${at}`);
    await open(page, /^System/);
    const settings = page.locator("summary").filter({ hasText: /settings, \d+ changed/ });
    if ((await page.getByRole("searchbox").count()) === 0) {
      await settings.click();
    }
    await expect(page.getByRole("searchbox")).toBeVisible();
    await fitsPanel(page, `in the System tab, its settings open, ${at}`);
  }
});


test("a replay of a simulation that paused and was reset plays in its simulated time once asked", async ({ page }) => {
  test.setTimeout(120_000);
  await page.goto("/");
  await expect(page.getByText("Live, not recording")).toBeVisible();
  const json = { headers: { "Content-Type": "application/json" }, data: "{}" };
  expect((await page.request.post("/api/episodes/start", json)).status()).toBe(201);
  await page.waitForTimeout(4_000);
  expect((await page.request.post("/api/episodes/stop", json)).status()).toBe(200);

  await answerSimulation(page);

  await open(page, /^Episodes/);
  const episode = page.getByRole("listitem").filter({ has: page.getByTitle("Show this episode in full") }).first();
  await episode.getByTitle("Show this episode in full").click();
  await page.getByRole("button", { name: "Replay", exact: true }).click();
  const bar = page.getByRole("status", { name: "Replay" });
  await expect(bar).toContainText("Replay of the episode recorded", { timeout: 90_000 });
  // Its pause and its reset are marked on the timeline.
  await expect(page.getByRole("button", { name: "Simulation paused at 0.5 s" })).toHaveCount(1);
  await expect(page.getByRole("button", { name: /^Simulation reset from 0\.5 s to 0\.0 s$/ })).toHaveCount(1);

  // As received, it lasts its four seconds or so.
  await expect(bar).toContainText(/Episode over · 0:0[345](?! simulated)/, { timeout: 30_000 });
  const toggle = bar.getByRole("button", { name: "Simulated time" });
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-pressed", "true");
  // In the simulation's time, a second shorter: the pause takes none, the
  // first second half; it ends in the segment after the reset.
  await expect(bar).toContainText(/Episode over · 0:0[234] simulated/);
  await bar.getByRole("button", { name: "Play again" }).click();
  await expect(bar).toContainText(/Playing 0:0\d of 0:0[234] simulated/);
  await expect(bar).toContainText("Episode over", { timeout: 30_000 });
  await expect(page.getByRole("slider", { name: "Moment shown" })).toHaveAttribute("aria-valuetext", /after reset 1$/);
});

test("the live view says a simulation's time beside now, from the value its mapping gives the role", async ({ page }) => {
  await answerSimulatedClock(page);
  await page.goto("/");
  await expect(page.getByText("Live, not recording")).toBeVisible();
  const moment = page.getByRole("slider", { name: "Moment shown" });
  await expect(moment).toHaveAttribute("aria-valuetext", /^now · simulated \d+\.\d\u00a0s$/, { timeout: 30_000 });
  const first = Number((await moment.getAttribute("aria-valuetext"))?.match(/(\d+\.\d)\u00a0s$/)?.[1]);
  // It moves on with the clock.
  await expect
    .poll(async () => Number((await moment.getAttribute("aria-valuetext"))?.match(/(\d+\.\d)\u00a0s$/)?.[1]))
    .toBeGreaterThan(first);
  // Looking back, the moment shown is said instead.
  await page.locator(".timeline").getByRole("button", { name: "Pause", exact: true }).click();
  await expect(moment).toHaveAttribute("aria-valuetext", /^−/);
});
