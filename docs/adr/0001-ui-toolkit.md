# ADR 0001 — UI toolkit: Win32 task dialogs

- **Status:** accepted (milestone 1)
- **Options considered:** Slint, direct Win32 (custom window), Win32 task dialogs

## Context

Hearsmith must stay a few MB of RAM and ~0 % CPU at rest, with no web view.
Its screens are deliberately tiny: one sentence and one button per problem,
technical details folded away, a progress bar while something runs, a
language picker.

## Decision

Use the native **`TaskDialogIndirect`** (Common Controls 6) for every
screen, plus a notification-area icon (`Shell_NotifyIconW`) and a popup
menu.

A task dialog already provides, for free:

- main instruction + content text, i.e. "one sentence";
- *command links* (big buttons with a second line), i.e. "one button";
- an expandable *Details* section, folded by default;
- a checkbox ("Let Hearsmith watch this device");
- radio buttons (language picker);
- a marquee progress bar driven from a callback;
- localisation of system buttons, DPI scaling, high contrast, screen
  readers, dark title bar on recent Windows.

## Consequences

- No UI framework in the binary; nothing is loaded while the app sleeps.
- Layout is fixed by Windows. Annotated screenshots for guided steps would
  need a custom window; for now guided steps are short instructions with
  buttons that open the right app or settings page.
- If richer screens become necessary (e.g. a codec / latency panel for M3),
  revisit with Slint (software renderer) for that window only.
