# Desktop file boundaries

Desktop HTML, wiki and user-bundle exports stay inside the active repository's
`.codeexplorer` storage directory. The default wiki destination is now
`.codeexplorer/wiki/`. A rejected destination is checked before creating its
directories. Existing symlinks in an export or import destination are rejected.

User bundles restore the named top-level JSON files and first-level `.json`
files in `notebooks/`, `dashboards/` and `workflows/`. Nested files, executable
extensions and traversal paths are skipped. The existing 32 MiB per-entry
decompression bound also applies. Imports do not restore the manifest itself.

Desktop source views and research snippets use the same read boundary: the
resolved file must remain in the repository, sensitive files such as `.env`
are denied, and reads larger than 1 MiB fail rather than silently truncating.

NexusBrain grants access only to a vault selected with its native folder picker.
A path supplied by JavaScript cannot grant or replace that authorization. Note
reads and writes stay inside the selected vault, require Markdown files, and
are limited to 1 MiB. Shell and filesystem plugins are not exposed to the web
view; its script CSP permits only packaged scripts.

These checks cover IPC inputs and existing paths. They are not an operating
system sandbox against another local process concurrently replacing directories.
