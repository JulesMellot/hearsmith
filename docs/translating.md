# Translating Hearsmith

All text lives in [Fluent](https://projectfluent.org/) files:
`locales/<language>/main.ftl`. Nothing is written in the code.

## Add a language

1. Copy `locales/en/main.ftl` to `locales/<tag>/main.ftl` (`es`, `de`,
   `pt-BR`, `it`, `zh-Hans`, `ja`…).
2. Translate the values, keep the ids (`finding-atmos-available = …`) and
   the variables (`{ $device }`) untouched.
3. Set `language-name` to the language's own name (`Español`, `Deutsch`).
4. Set the formatting messages: `number-decimal-separator`,
   `number-group-separator`, `format-date`, `list-and`, `unit-*`.
5. `cargo test -p hearsmith-core` checks that the file parses and that no
   message is missing.

That's all: the build picks up new folders automatically. Hearsmith selects
the language from Windows (`GetUserPreferredUILanguages`) and falls back to
English; users can override it from the tray menu.

## Style

- The reader is not a technician. "Your headphones switched to phone
  quality", not "HFP endpoint active".
- Short sentences. German and others run longer: the dialogs wrap, but keep
  button labels under ~40 characters.
- French uses *tu*.
- Brand and format names (Dolby Atmos, DTS:X, aptX, LDAC) are never
  translated.

## Weblate

Community translations are meant to go through Weblate (free hosting for
open-source projects). Component settings for the maintainer:

| Setting                 | Value                    |
| ----------------------- | ------------------------ |
| File format             | Fluent                   |
| File mask               | `locales/*/main.ftl`     |
| Monolingual base file   | `locales/en/main.ftl`    |
| Template for new files  | `locales/en/main.ftl`    |
| Language code style     | BCP-47 (`pt-BR`)         |

Next languages: Spanish, German, Portuguese (Brazil), Italian, Simplified
Chinese, Japanese.
