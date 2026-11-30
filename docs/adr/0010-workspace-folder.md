# 0010: A workspace is a folder

- Status: accepted
- Date: 2026-11-30
- Issue: #9

## Context

A workspace holds the graph, the layout and settings, the journals of live sessions (DESIGN §7),
and each plugin's private storage (the `storage` permission, DESIGN §8). These differ in size and
in how they are written: the graph is small and edited by people, journals are appended to on
every step, and plugin storage is whatever a plugin keeps.

## Options

1. **A single SQLite file.** Writes are atomic, and it is one file to share. It brings a C
   library, can't be diffed or read without tools, and every reader needs SQLite.
2. **A folder of JSON plus Parquet.** The graph is readable and diffable. Parquet suits large
   column data but pulls in Arrow, a large dependency, before anything needs it.
3. **A folder of JSON plus MessagePack journals.** As option 2, with journals in the encoding the
   plugin ABI already uses.

## Decision

Option 3:

```text
my-workspace/
  workspace.json     graph, layout and settings, with a format version
  journals/          one append-only MessagePack file per session
  plugins/<id>/      each plugin's storage area
```

To share a workspace, zip the folder into one file. Parquet comes back as an option when a
market-data cache needs it.

The engine defines what goes in `workspace.json` (node descriptions from ADR 0008, and wires) and
how journal records are encoded. Choosing where workspaces live and how to open them is the app's
job.

## Consequences

- `workspace.json` carries a version, and the engine reads every older version.
- A journal written up to a crash can be read back up to its last whole record.
- A plugin can only reach its own `plugins/<id>/` folder, and only with the `storage` permission.
