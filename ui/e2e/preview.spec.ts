import { expect, test } from "@playwright/test";

import { open, shot } from "./screens";

// The page of `kapto package preview` of the sample arm: `cargo xtask ui
// e2e` starts it after the demo's steps. The viewer bridge sweeps the
// robot's joints one by one; nothing is received or recorded.
test("a package previewed: what moves named in the header, nothing to record", async ({ page }) => {
  const nothingLeft = await open(page);
  const banner = page.getByRole("banner");
  const said = banner.getByText(/^Preview of arm7 · moving joint_\d+$/);
  await expect(said).toBeVisible({ timeout: 30_000 });
  // Nothing to record and no session to choose: neither is offered.
  await expect(banner.getByRole("button", { name: /^Record/ })).toHaveCount(0);
  await expect(banner.getByText("Profile")).toHaveCount(0);
  await expect(page.getByText("Live, not recording")).toHaveCount(0);
  // Nothing recorded, nothing to mark.
  await expect(page.getByRole("button", { name: /^Mark / })).toBeHidden();
  // The sweep goes on to the next joint, and the header says so.
  const first = await said.textContent();
  await expect(said).not.toHaveText(first ?? "", { timeout: 15_000 });
  // The robot is drawn, as live.
  await expect(page.locator("canvas").first()).toBeVisible();
  await page.waitForTimeout(1_000);
  await shot(page, "preview");
  await expect(page.getByRole("alert")).toHaveCount(0);
  nothingLeft();
});
