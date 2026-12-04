# Contributing to Hearsmith

Thanks for helping! The most useful contribution right now is **real-world
testing**: open an issue with your device model, what Hearsmith said, and
the *Details* section of the device screen.

## Ground rules (from the project spec)

- **Simple first.** Every screen must pass the test: "would my mother know
  what to do?". One problem = one sentence + one button.
- **Light.** No polling, everything event-driven. No Electron, no web view.
- **Ask before acting.** Detection and proposals are free; any change to the
  system waits for a click.
- **Per device, reversible.** Every system action goes through
  `core::actions` (the journal) with its inverse.
- **Least privilege.** The app runs as a standard user; admin-only actions
  are added to the helper's whitelist, one by one.
- **No proprietary redistribution.** Never bundle Dolby, DTS or vendor
  binaries.

## Conventions

- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/)
  (`feat(hdmi): …`, `fix(bt): …`, `docs: …`).
- UI text only in `locales/<lang>/*.ftl`. A new string is added in **at
  least `en` and `fr` in the same commit** (`cargo test` enforces that every
  language has every English message).
- Tests: EDID/SAD parsing uses real EDIDs in
  `modules/hdmi/tests/fixtures` (add yours!), the rules engine and the
  journal have unit tests.
- `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo test --workspace` must pass (CI runs them on Linux and Windows).

## Adding an EDID fixture

On Windows, the EDID is in
`HKLM\SYSTEM\CurrentControlSet\Enum\DISPLAY\<model>\<instance>\Device Parameters\EDID`.
Export the binary value to `modules/hdmi/tests/fixtures/<brand-model-port>.bin`
and add a test describing what the device supports.

## Kernel code (M3)

See [modules/bt-driver/README.md](modules/bt-driver/README.md): VM only,
Driver Verifier on, no floating point, IRQL annotations, zero static-analysis
warnings.

## Releases

See [docs/updates.md](docs/updates.md#for-maintainers-cutting-a-release).
