# Usage data

Arc applications can send a short summary of how they are used, if the person at the computer allows
it. Both parts are off by default. This page is the complete list; what is not here is not sent. The
code is [`crates/arc-app/src/telemetry.rs`](../crates/arc-app/src/telemetry.rs), the decision
[ADR-0019](adr/0019-opt-in-usage-data.md).

## How it works

- Each application asks once, at its first start. Closing the question means no. Both switches stand
  in the settings and can be changed at any time; an administrator can lock them.
- Counts are summed on the computer. One summary a day goes out over an encrypted connection, the next
  time the application runs. On the day of consent a first summary goes at once, and the whole day
  replaces it later. Without a connection up to 14 summaries wait.
- The settings show what was sent, take a new identifier, and have everything deleted that was sent
  under the present identifier, which also turns both parts off. Summaries under an earlier identifier
  stay until their time ends.
- The question and the settings name the privacy policy, which the receiver serves at `/privacy`.
- Turning a part off drops what was counted for it and not sent yet.
- A build without the address of a receiver neither asks, nor records, nor connects. That holds for
  every build made from the source, unless its maker sets an address.

## Basic summary

| Field | Example | Meaning |
|---|---|---|
| `schema` | `1` | The version of this form |
| `id` | 32 hexadecimal digits | A random identifier of this installation, made from nothing about the computer or the person; each application has its own |
| `app`, `version` | `archbuilder`, `0.2.39` | The application |
| `day` | `2026-12-31` | The day of the summary (UTC) |
| `first` | `2026-12` | The month of the first summary |
| `os`, `arch` | `windows 10.0.26100`, `x86_64` | The operating system and the kind of processor |
| `language` | `tr` | The interface language |
| `sessions` | `3` | How often the application was started or the data was turned on |
| `minutes` | `60-120` | The time the application was open, as a range |
| `unclean` | `1` | How often it ended without being closed |

The receiver adds the country, which it derives from the address of the request. The address itself is
not stored.

## Advanced summary

Only together with the basic one. Everything stands under `advanced`.

| Field | Example | Meaning |
|---|---|---|
| `commands` | `archbuilder.wall.create`: `[42, 5, 1, 2]` | Per command: done, undone, left before it did anything, failed |
| `tables.errors` | `cmd.path.io`: `2` | Error codes |
| `tables.origins` | `button`: `30` | How commands were started: `button`, `menu`, `shortcut`, `typed` |
| `tables.views` | `plan`: `6` | The kinds of views that were opened |
| `tables.windows` | `archbuilder.materials.browser`: `1` | Windows and tools of the interface |
| `tables.files` | `archbuilder.file.export_ifc ifc done`: `1` | Commands with a file: the known format and whether it worked. An unknown format is `other` |
| `tables.speed` | `save 0.5-1`: `3` | Seconds of the start, of opening and of saving, as ranges |
| `frames` | `[5200, 14]` | Pictures of the window, and those that took more than 50 ms |
| `objects` | `1000-5000` | The most objects of a saved document, as a range |
| `learned` | `archbuilder.sheet.create`: `3` | Commands used for the first time, and the day after the first summary |
| `facts` | `gpu`, `screen`, `theme`, `scale`, `assistant` | The name of the graphics card, the size of the main screen, the theme and scale of the interface, and whether an assistant is set up (`on`, `off`) |
| `faults` | `crates/arc-app/src/x.rs:7` | The place in the code where a fault happened and the names of up to 20 commands before it, without the message of the fault |

## Never sent

- The content of documents: geometry, dimensions, coordinates, texts, pictures.
- The names of files, folders, projects, storeys, materials, families or anything else a person named.
- What is typed, and conversations with an assistant.
- Names, e-mail addresses, the name of the computer, serial numbers.

This is held by construction: a command is counted only when the registry of the application has it,
an error only by its fixed code, a file only by an ending from a fixed list, and every other word is
part of the program. The receiver refuses a summary with any other field.
