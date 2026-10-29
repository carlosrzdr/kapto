# Docker is the only build prerequisite; automation is `cargo xtask`

## Context

Kapto is a Rust engine, a Svelte UI built with Node.js, a ROS 2 build
linked against a ROS 2 installation, and tools around them: fuzzing on a
nightly toolchain, a profiler that needs `CAP_PERFMON`, a browser for the
UI's flows, an S3 server for uploads. Each wants its own toolchain at its
own version. Someone trying Kapto, or a robot's machine building it, should
not have to install any of them, and a contributor's machine should build
and check exactly what CI builds and checks.

The tasks around the code (checks, tests in containers, generated
references, benchmarks, fuzzing) need to run the same on every machine,
with arguments, and to fail with a clear reason.

## Approach

- **Docker with BuildKit is all a build needs.** One Dockerfile
  (`docker/Dockerfile`) has a stage per toolchain: the UI in a pinned Node
  image, the engine in a pinned Rust image, the ROS 2 build on a pinned ROS
  2 base, and the stages tools need (`fuzz`, `profiler`). `docker compose
  build` builds both images, `kapto` and `kapto-ros2`, from it. A tool
  that only runs, as it comes, is run from its own image, pinned in the
  `cargo xtask` command that runs it: Playwright for the UI's flows,
  oasdiff for the API's changes, ROS 2 and buf for the golden files; the
  storage servers the uploads are tested against, RustFS and Azurite, are
  pinned in `compose.yaml`, which the demo runs too; the UI's tasks run
  the Node image the Dockerfile pins, without a stage of their own. Every
  image is pinned.
- **Node.js runs only in Docker.** Building, checking and testing the UI,
  and its flows in a browser, run in containers, so a contributor working
  on Rust needs no Node.js, and one working on the UI needs no particular
  version of it.
- **Every task is a `cargo xtask` command**, Rust in `tools/xtask`, never a
  shell script or a Makefile: the checks before a pull request (`ci`), the
  ROS 2 build and tests (`ros2`), uploads against RustFS and Azurite
  (`storage`), the
  UI (`ui`), the generated references (`gen`), fuzzing, benchmarks and
  profiling. Each starts the containers it needs itself.
- **Working on the Rust code directly** needs a Rust toolchain and the
  tools the checks use (`cargo-nextest`, `cargo-deny`); anything beyond
  them runs in Docker.

## Consequences

- One command builds Kapto on any machine with Docker; the robot's machine
  can build the image it runs.
- CI and a contributor's machine run the same commands, so a check that
  passes locally passes in CI.
- `cargo xtask` is one more crate to maintain, and starting containers
  makes some tasks slower than a native tool would be.
- Everything about a task, its arguments and its errors, is in Rust, with
  the workspace's lints and tests.

## Alternatives considered

- **Native toolchains, documented:** fastest when they are installed, but
  every contributor and robot needs Rust, Node.js and ROS 2 at the right
  versions, and CI drifts from what they have.
- **Shell scripts or a Makefile:** short to write, but they differ between
  shells and platforms, have no types or tests, and their failures say
  little.
- **A task runner of another language (just, npm scripts, Python):** one
  more toolchain to install, beside Rust, for what Rust does itself.
