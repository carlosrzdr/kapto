import { expect, test } from "@playwright/test";

import { open, shot } from "./screens";

// The page of `kapto serve` running without its robot, as it can't serve
// it: `cargo xtask ui e2e` starts serve with each such robot in turn and
// says which (`KAPTO_ROBOT_CASE`).
const CASE = process.env.KAPTO_ROBOT_CASE ?? "broken";
const CODE: Record<string, string> = {
  broken: "robot.urdf_invalid",
  "without-ros2": "transport.ros2.not_built",
  // `kapto package preview` of a package that can't be loaded.
  "preview-broken": "robot.urdf_invalid",
};

test(`the robot's report in place of the live view (${CASE})`, async ({ page }) => {
  const nothingLeft = await open(page);
  const report = page.getByRole("region", { name: "The robot can't be served" });
  await expect(report).toBeVisible({ timeout: 30_000 });
  // Each problem with what to do and its cause code.
  await expect(report.getByText(CODE[CASE] ?? "", { exact: true })).toBeVisible();
  await expect(report.getByRole("listitem").first().locator(".remedy")).not.toBeEmpty();
  // Recording held, saying why; the header names the robot, never Kapto as
  // unreachable, and no banner repeats what the report says.
  const banner = page.getByRole("banner");
  await expect(banner.getByRole("button", { name: "Record" })).toBeDisabled();
  await expect(banner.getByRole("button", { name: /^Health: Robot can't be served/ })).toBeVisible();
  await expect(page.getByText(/not reachable/)).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveCount(0);
  await shot(page, `robot-invalid-${CASE}`);
  nothingLeft();
});
