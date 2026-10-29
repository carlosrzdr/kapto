import { render, screen, within } from "@testing-library/svelte";
import { describe, expect, it } from "vitest";

import RobotReport from "./RobotReport.svelte";

const invalid = {
  code: "robot.urdf_invalid",
  message: "The robot description isn't valid URDF: expected 'link' tag, not 'robot' at 1:37",
  remedy: "Check that the file is plain URDF XML with a <robot> element.",
};
const unbuilt = {
  code: "transport.ros2.not_built",
  message: "This Kapto was built without ROS 2",
  remedy: "Use the `kapto-ros2` image.",
};

describe("RobotReport", () => {
  it("says the robot can't be served, and each problem with what to do and its cause code", () => {
    render(RobotReport, { errors: [invalid, unbuilt] });
    const report = screen.getByRole("region", { name: "The robot can't be served" });
    expect(report.textContent).toContain("until these are fixed and kapto serve is started again");
    const items = within(report).getAllByRole("listitem");
    expect(items).toHaveLength(2);
    expect(items[0]?.textContent).toContain("isn't valid URDF");
    expect(items[0]?.textContent).toContain("plain URDF XML");
    expect(within(items[0] as HTMLElement).getByText("robot.urdf_invalid")).toBeTruthy();
    expect(within(items[1] as HTMLElement).getByText("transport.ros2.not_built")).toBeTruthy();
  });

  it("speaks of one problem as one", () => {
    render(RobotReport, { errors: [invalid] });
    expect(screen.getByRole("region").textContent).toContain("until this is fixed");
  });
});
