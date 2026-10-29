# Svelte and TypeScript for the web UI, built in Docker, embedded in the binary

## Context

Operators use Kapto from a browser: they watch the robot and its streams,
start and stop recordings, review episodes, see where uploads are, and
replay them. The UI talks to the local API
([API reference](../reference/api.md)) and draws the robot with its own
viewer ([viewer](a-viewer-of-our-own.md)).

Kapto ships as one binary and promises that Docker is the only thing needed
to build it. Contributors to the engine shouldn't need Node.js, and a UI
that disagrees with the API it was built against must say so rather than
fail in odd ways.

## Approach

- **Svelte 5 and TypeScript, built with Vite.** Svelte compiles components
  to small plain JavaScript without a runtime framework, which suits a
  dashboard that mostly shows live numbers. TypeScript is strict.
- **API types are generated, never written by hand.** `cargo xtask gen`
  writes `ui/src/lib/api-types.ts` from the API's OpenAPI document, with a
  small generator in the repository, so the engine's checks need no Node.js
  and CI fails when the types are stale.
- **Node.js runs in Docker only.** `cargo xtask ui` builds, checks and tests
  the UI in a pinned Node image, and the image build has a UI stage. Exact
  versions of every UI dependency are pinned, with a lockfile.
- **The built UI is embedded in the `kapto` binary** and served by
  `kapto serve` on the API's origin, under a Content-Security-Policy that
  allows nothing but that origin and the viewer, and images written into
  the page (`data:`). A binary built without the
  UI serves a page saying how to build it.
- **The UI checks `/api/version` when it loads** and refuses to run against
  another API version.
- **The viewer is a Svelte component of the UI's own page,** under the
  same policy, reaching only the viewer bridge's stream.
- **Interactive controls are Bits UI's**, headless components that bring
  the behaviour and none of the look: selects, popovers, dialogs, toggles,
  menus and tooltips that say more than a name, with their keyboard use,
  focus and roles for screen readers. Two tooltips that follow the pointer
  over a drawing are the exceptions, the page's own `role="tooltip"`
  placed from script: the timeline's marks, one shared by every mark in
  the strip, and a plot's values at the time pointed at. Folds are the browser's own
  `<details>`, and a button or value that only needs naming is named by
  its `title`: both come with keyboard use and roles already. Each is styled with the tokens of `ui/src/app.css`, so the
  page keeps one look of its own, and works under the content policy as it
  is, without styles written into the page. A wrapper of Kapto's own
  (`ui/src/lib/controls/`: `Choice` for selects, `Hint` for tooltips)
  gives a control used in many places the same look and behaviour
  everywhere. Plots stay uPlot's and the robot three.js's: they
  draw many times a second, which components drawing with the page's
  elements can't.
- **Logic that must match the server exactly** (validation, rule checks)
  comes from Rust compiled to WebAssembly (`kapto-wasm`) *(planned)*.
  Until then the layout editor repeats the server's limits on a layout
  (panels, fields, shares, title length) in TypeScript, and the server
  checks them again on save.

## Consequences

- A contributor working on the engine never installs Node.js, and `cargo
  build` works without the UI.
- The UI is always the one built with the binary, so they can't drift apart.
- A UI change needs a Docker run to build and test (`cargo xtask ui build`,
  `cargo xtask ui test`), slower than a local Node.js setup.
- The generator handles the shapes the API uses (objects, arrays, numbers,
  strings, optional and nullable fields, references); a richer API may need
  it extended, or replaced by a Node.js tool run in Docker.

## Alternatives considered

- **React or Vue:** larger runtimes and more code for the same dashboard;
  nothing Kapto needs is missing from Svelte.
- **A Rust UI framework (Leptos, Dioxus):** one language, but a smaller
  ecosystem of components.
- **shadcn-svelte, or another styled library (Skeleton, Flowbite):** a
  finished look at once, but each brings Tailwind, a second way of styling
  beside the tokens, for a look that would have to be made Kapto's anyway.
- **Melt UI:** headless like Bits UI, but as builders spread onto markup
  written out for each control: more code per control, and less of it
  ready for Svelte 5.
- **The browser's own controls, and controls of Kapto's own:** native
  selects can't be styled or show more than a line per option, and every
  control written by hand needs its keyboard use and roles written and
  tested again.
- **`openapi-typescript` for the types:** the usual tool, but it would bring
  Node.js into `cargo xtask gen` and the engine's CI.
- **Serving the UI from the filesystem:** easier to swap, but the UI and the
  binary could then come from different versions.
