# A package is previewed by the viewer bridge sweeping its joints, with no capture

## Context

Someone bringing their robot to Kapto writes or imports a package: a URDF
with its meshes, the streams it sends, and the mapping from those streams'
fields to its joints. Before the robot sends anything, they want to see that
the package is right: the meshes found and placed, each joint turning about
the axis it should and within its limits, the frames where the robot has
them. `kapto package lint` says what is wrong in words; it can't show a
joint turning the wrong way, or a mesh that loads but sits a metre off.

What Kapto shows of a robot today needs it running: the page draws the
link poses the viewer bridge sends, which the bridge works out from the
robot's own data with Kapto's forward kinematics. The page has no
kinematics of its own (`kapto-wasm` is still empty), and a preview needs no
recording, no worker and no data from the robot. It should work for any
package, whatever its streams are (UDP, TCP, ROS 2, cameras), on the
machine where the package is written, with nothing to set up.

## Approach

`kapto package preview <package>` (an ID, or a folder: a package or a ROS
description folder, as `kapto serve` takes it) runs the API and the web UI
and the viewer bridge with that package, and nothing else: no capture, no
worker, no runtime database of the user's, nothing written to the data
directory. It prints the package's lint report first, as `kapto package
lint` does, and the address to open, and runs until Ctrl-C.

- **The bridge sweeps the joints.** In place of the live tap, the bridge
  moves the robot itself: each moving joint in turn, in the order the URDF
  declares them, from its rest through its lower limit to its upper and
  back, over a few seconds, then the next, round and round. A continuous
  joint turns once; a joint without limits, or whose limits give it no
  range (a URDF's `<limit>` without `lower` and `upper` is 0 to 0), sweeps
  a quarter turn, or a tenth of a metre, either way, so its axis can still
  be seen. The poses go through the same forward
  kinematics and the same stream to the page as a live robot's, so what
  the page shows is what Kapto would show of the robot sending exactly
  those positions.
- **The page shows it as a preview.** The status the page polls says it
  is a preview, of which package, and which joint is moving. The header
  names the preview and the joint in place of Record and the session
  pickers; the panels arranged by the package's layout show the robot.
  Its plots, cameras and other streams are shown waiting: they draw the
  streams' fields, which nothing sends, and the sweep moves the joints
  directly. Orders meant for capture (Start, Stop, pre-flight) are
  answered `server.preview_only`. The Robot tab lists
  the lint report's warnings, as it does for a running robot.
- **A package that can't be loaded** is shown as serve shows one it can't
  serve: the robot's report in place of the live view, and the command
  fails once stopped. A ROS 2 robot is previewed by a Kapto built without
  ROS 2 all the same: nothing is received, so a stream it couldn't
  receive is no reason not to show the robot.

## Consequences

- A package is checked by eye before any robot runs: meshes, axes, limits
  and frames, with the same drawing the live view and replays use.
- `kapto package preview` takes `serve`'s address and port settings, and a
  temporary data folder of its own, so it can run beside a `kapto serve`
  on another port.
- The viewer bridge gains a second source of joint positions besides the
  tap; the server gains a preview status. Both are additive: the status's
  preview fields are optional, and a page that doesn't know them shows a
  live view with no capture.
- What the sweep can't show: whether the robot's streams decode as the
  package says, and whether the mapping sends the right field to each
  joint. Those need data; `kapto serve` with the robot, or a recording, shows
  them.

## Alternatives considered

- **The demo with the package**: a synthetic robot sending each of the
  package's streams. It would check the mapping too, but only for streams
  Kapto can synthesise (a struct layout over UDP or TCP), not ROS 2, JSON
  or a robot's own message types, which most packages use.
- **Kinematics in the page**, through `kapto-wasm`, sweeping the joints in
  the browser from the robot's scene: no bridge, but a second place the
  forward kinematics run, and the scene would have to carry each joint's
  axis and limits, for a check the bridge already does.
- **No preview**: `kapto package lint` and `kapto serve --package` already
  cover it. Serve needs the robot running to show anything, and runs every
  process; a preview is for before that.
