# Database

The **Database** view (left menu) is a PostgreSQL, MongoDB and SQLite client
modelled on IntelliJ's Database tool: the data source tree on the left, SQL consoles at
the top right and the result grid at the bottom right.

## Data sources

- Add, edit, remove and **Test Connection** a data source from the tree. A new
  source is **read-only** by default (`default_transaction_read_only=on` for
  PostgreSQL; MongoDB rejects write methods; a SQLite file is opened
  read-only); turning that off is a deliberate choice in the dialog.
- Fields: name, host, port, database, user, password (optionally saved in the
  keychain), read-only, color (for example red for production), comment, and
  under Advanced `application_name`, `statement_timeout` and `search_path`.
- The tree lists data source → schema → tables / views / materialized views →
  columns, loaded when a node is expanded, with Refresh in each node's context
  menu. Introspection uses its own connection, so it never touches a console's
  transaction.
- A **SQLite** source is a file: **Choose…** picks one, **New…** makes an empty
  database (a file that exists is never replaced), and there is no host, user,
  password or tunnel. Connecting never creates a file. An encrypted file does
  not open. Attached files show as schemas beside `main`.
- The Database tab is named after the selected source's database (a SQLite
  file's name), with the source's name in front when another source has a
  database of that name (`prod · shop`). A source with no database to name
  (Redis, a connection string) shows its own name, and with no data source
  the tab reads **Database**.

## Consoles and results

- Each data source has any number of consoles, each with its own connection:
  a long query does not block another console, and `SET`, temporary tables and
  transactions stay inside their console. Console texts are saved on disk.
- `Cmd+Enter` runs the selection or the statement under the cursor,
  `Cmd+Shift+Enter` the whole script in order (it stops at the first error),
  `Esc` cancels the running query.
- `Cmd`-click (or **Go to Definition**) on a table, a view or its alias in a
  PostgreSQL console opens its definition in a read-only tab beside the
  consoles: the `CREATE` script with columns, constraints, indexes and
  triggers. Names are links once the source is connected. A name several
  schemas have is taken from the source's `search_path`, then from `public`.
  It works the same in a SQLite console, and in a MongoDB console on a
  collection's name (`db.orders`, `getCollection("orders")`,
  `from: "orders"`), which opens the calls that make it again, with its
  validator and indexes.
- **Parameters** in a statement are asked for before it runs, and the values
  are remembered: `$1`, `:name` in PostgreSQL; `?`, `?1`, `:name`, `@name`,
  `$name` in SQLite; `{{name}}` in MongoDB, where `$name` is an operator. A
  value is written as the console's language has it (`'text'`, `"text"`, 42).
- **Explain** shows the plan as a tree, and **Analyze** runs the statement and
  adds what was measured. Only the columns the server fills are drawn:
  MongoDB estimates no costs, and SQLite gives neither costs nor times per
  step, only the whole statement's time and rows. Analyze takes only
  statements that read, except in MongoDB, whose explain never applies a write.
- **Export** writes CSV, TSV, JSON, Markdown and inserts: `INSERT` statements,
  or `insertOne` calls for MongoDB. Every row of a SQLite or MongoDB result is
  exported with its stored types.
- The grid shows up to the chosen row limit (100, 500, 1000 or 5000; 500 by
  default) and says when there is more. `NULL` is shown dimmed, numbers are
  right-aligned, double-click or `Space` previews a cell (JSON pretty-printed).
  Drag a column header's right edge to size the column; double-click the edge
  to fit it. `Cmd+C` copies a cell, `Shift+Cmd+C` a row.
- The status line shows the time to the first response and in total, the row
  count and affected rows. An error shows its message, detail and hint, and
  marks its position in the editor.

| Shortcut | Action |
|---|---|
| `Cmd+Enter` | run the statement / selection |
| `Cmd+Shift+Enter` | run the whole script |
| `Esc` | cancel the running query |
| `Cmd+T` | new console |
| `Cmd+W` | close the console |
| `Cmd+C` / `Shift+Cmd+C` | copy cell / row |
| `Cmd+V` | paste over the selected cells |
| `Cmd+R` | refresh the selected tree node |

## Editing rows

A PostgreSQL or SQLite result can be edited in the grid when the data source is
not read-only, every column comes from one table and the result shows the
table's whole primary key; a MongoDB result when it holds documents as they are
stored, with their `_id` (see [MongoDB](#mongodb) and [SQLite](#sqlite) for
what differs). Nothing is written until **Submit**; until then the changes
are staged on the result, and running, paging, sorting or closing the console
is refused while any result tab holds some.

- **Cells.** Double-click or `Enter` edits a cell in place; `Space` opens it in
  a popover (JSON and values on several lines). A boolean and an enum are
  picked from a list. `Backspace` sets the selected cells to NULL, and the
  cell menu (right click) has **Set DEFAULT**. With several cells selected, a
  typed or picked value goes to every editable cell of the block, which
  shows it as it is typed (an editor
  closed as it was opened changes nothing). Nothing typed is NULL, except in
  a text column, where it is the empty string. Generated columns are not
  edited.
- **Copy and paste.** `Cmd+C` copies the selected cells and `Cmd+V` pastes
  over the selection: one value goes to every selected cell, a block is laid
  from the top left corner. A copied NULL stays NULL. Tables copied from a
  spreadsheet paste the same way.
- **Rows.** The strip above the grid adds a row, clones the selected rows
  (keys the server fills are left to it), marks rows for deletion and opens
  the row form. A new row is green and its untouched cells say `default`
  (`generated` where the server computes the value); a
  row to delete is red and struck through, and the same key takes the mark
  off. **Clone** needs every column of the table in the result; **Add** needs
  every column the server cannot fill.
- **The row form** (`Cmd+E`) shows every column of one row with its type; a
  field can be typed, set to NULL or left to its default. It also adds a row.
- **What is staged.** A changed cell is tinted and its tooltip says what it
  was; the strip counts the changes. `Cmd+Z` and `Shift+Cmd+Z` step through
  what was staged, **Revert cell** and **Revert row** are in the cell menu and
  **Revert** drops everything. Each result tab keeps its own changes (a dot
  marks a tab that has some).
- **Preview changes** lists the statements in the order they run (deletes,
  updates, inserts), to copy or send to the console. Submit opens it first on
  a production source, where `SUBMIT` has to be typed, and when a foreign key
  in another table would carry the change on (`ON DELETE` / `ON UPDATE`
  `CASCADE`, `SET NULL`, `SET DEFAULT`): the preview names those tables.
  Triggers are not looked at.
- **Submit** runs the statements in one transaction, or under a savepoint
  inside a transaction the console has open (then `COMMIT` keeps them). Every
  statement must change exactly one row. An update also checks that the
  changed columns still hold what was loaded, and a delete that every shown
  column of the row does: if not, nothing is saved, the row is marked and a
  panel under the strip says why, with the server's own detail and hint.
  Afterwards the grid shows the rows as the server stored them (defaults,
  generated columns, keys of new rows). While a submit runs, the result
  tabs and what is staged stay as they are.
- **Undo last submit** runs the reverse statements, after showing them. Rows
  the database removed or changed in other tables are not restored. The undo
  is gone once the source is disconnected.
- **Foreign keys.** `Cmd`-click (or **Go to referenced row** in the cell menu,
  or `F4`) opens the row a foreign key cell refers to as another result tab of
  the console; such a tab can be closed, and edited like any other.
- **Go to row in table…** in the cell menu does the same without a foreign
  key, for any cell that is not NULL and any result, also on read-only
  sources. In MongoDB the value is matched in every type it can be read as. It lists the tables and views (type to filter; the arrows, `Enter`
  and `Esc` work) and opens the row whose primary key holds the cell's value.
  When the table has no primary key or one of several columns, it asks for
  the column to match. An error, such as text looked for in a number column,
  is shown as a notice and leaves an open transaction as it was.
- **Copy row as** in the cell menu puts every row the selection touches on
  the clipboard as **SQL INSERT**, **SQL UPDATE** (MongoDB: **insertOne**,
  **updateOne**), **JSON**, **CSV**, **TSV**
  or **Markdown**, with staged values as the grid shows them. The statements
  need a result that comes from one table and name the columns that can be
  written; the other formats work for any result and hold all its columns.
  One row as JSON is an object, several are an array. CSV, TSV and Markdown
  start with the column names. All of it works on read-only sources as well.

### SQLite

- A table without a primary key can be edited when the result shows its
  `rowid` (`select rowid, * from log`). The rows of a `UNION`, `INTERSECT` or
  `EXCEPT` cannot.
- SQLite stores a type per value, and the grid shows text. A column holding
  something its text does not say exactly (a blob over 4 KB, text that is not
  UTF-8, text that reads like a number in a column that takes both) is not
  edited and not compared; the rest of the row still is. Undoing a delete
  restores such values exactly.
- `CHECK (status IN ('new', 'sent'))` makes a column's values a list to pick
  from. **Set DEFAULT** writes the column's default expression.
- SQLite has no routines or sequences, so the tree shows none.

### MongoDB

- The rows of a `find`, a `findOne` or an `aggregate` whose stages only filter,
  sort, skip and limit can be edited; a view's, a time series collection's and
  grouped or projected documents' cannot. Fields whose names hold a dot or
  start with `$` are not edited.
- A value keeps the BSON type it had, and a field that held nothing takes the
  type it mostly has in the collection: `5` typed over a `NumberLong` stays a
  long. Text that is no value of that type is refused by the shell, not stored
  as a string. A type can be named: `NumberDecimal("1.50")`, `ISODate("…")`.
- **Remove field**, in place of Set DEFAULT, takes the field out of the
  document. A missing field and `null` both show as NULL; an undo restores
  which of the two it was.
- **Submit** runs in one transaction on a replica set or a sharded cluster. A
  standalone server has none: every document is checked before the first
  write, and when a later one fails the earlier ones are taken back in reverse.
  If that fails too, the panel says that some changes were saved. A
  transaction opened in the console with a session is not joined.
- MongoDB has no foreign keys. A field leads to another document when it is a
  `DBRef`, or when its name says which collection its value is an `_id` of
  (`owner_id` and `ownerId` lead to `owners`, and so does an `owner` that holds
  an ObjectId).
- It has no routines or sequences either.

### Keys

| Shortcut (grid focused) | Action |
|---|---|
| `Enter` / `Space` | edit the cell in place / in a popover |
| `Tab` / `Shift+Tab` | keep the value and edit the next / previous cell |
| `Enter` (while editing) | keep the value and move down |
| `Esc` | drop what was typed; close the form, the preview or a menu |
| `Backspace` | set the selected cells to NULL |
| `Cmd+N` / `Cmd+D` | add a row / clone the selected rows |
| `Cmd+Backspace` | mark the selected rows for deletion, or take the mark off |
| `Cmd+E` | edit the row in a form |
| `Cmd+Z` / `Shift+Cmd+Z` | undo / redo a staged change |
| `Shift+Cmd+P` | preview changes |
| `Cmd+Enter` | submit |

These keys are the grid's only where a result can be edited; elsewhere they
keep their meaning in the app.

## Tunnels

A data source can carry a tunnel: `alloydb` (AlloyDB Auth Proxy), `cloudsql`
(Cloud SQL Auth Proxy), `kubectl` (port-forward) or `custom` (a shell
command). The local port is the source's port on loopback; sources on the same
port share one tunnel. Connecting opens the tunnel first when the port is not
listening, for the console, the tree, Test Connection and agents alike. The
proxy runs in its own session and keeps running after SOCode quits; its status
(running, opening, failed with the log's last line, port taken by something
else) comes from `lsof`.

## Footer

**Databases**, left of the branch button, lists the project's sources with a
status dot (green connected, blue tunnel open, yellow opening, red error,
orange port taken). Its menu connects and disconnects, opens and stops tunnels,
shows the tunnel log, sets agent access (Off, Read, Read & write with each
write asked, Read & write never asking) and offers
**Find existing connections…**, which reads:

- aliases and functions in `~/.zshrc` and the other shell start-up files that
  run `cloud-sql-proxy`, `alloydb-auth-proxy` or `kubectl port-forward`
  (`source` is followed one level deep; lines holding a password or token are
  skipped);
- proxies and port-forwards running right now.

Connections that are already data sources are left out; the rest are added
in one go, with their passwords in the keychain.

## Agents (`socode_db`)

An agent session gets the built-in `socode_db` MCP server when its project has
a source whose agent access is not Off, and sees only those. A source shared
later reaches an open conversation with its next turn. Without one the agent
is only told where to add it (`missing_tools.rs`, for the sprint board too). Its tools are
`db_list_sources`, `db_list_databases`, `db_list_schemas`, `db_list_tables`,
`db_describe_table`, `db_search`, `db_query`, `db_explain` and `db_execute`.
Reads always run read-only, one statement at a time, limited in rows, time and
size. `db_execute` works only on **Read & write** sources. A SQLite source gives
agents its one file: another `database` and `ATTACH` are refused.

SOCode asks the user itself, in a dialog over the window, whatever the
session's permission mode (Full access included):

- before an agent's call connects to a source nothing is connected to yet
  (opening its tunnel if it is stopped). Once allowed, or once the user
  connects in the Database view, agents use it until it is disconnected or
  edited, or SOCode quits;
- before every `db_execute`, showing the statement formatted. Only the
  **Read & write, never ask** access runs writes without asking; it is
  picked in the footer's menu, the data source dialog or onboarding, never by
  default.

A question unanswered for five minutes refuses the call, and Escape refuses
it; nothing allows it from the keyboard. Every agent statement lands with its result in the source's
**Agent** console, and an audit log is kept in `<data>/db/mcp-audit.jsonl`.

## Storage

Files live in `db/` in the app's data directory
(`~/Library/Application Support/SOCode/db/` for release builds, `SOCode
Development` or `SOCODE_NATIVE_DATA_DIR` for development builds):

| File | Contents |
|---|---|
| `datasources.json` | the data sources, without passwords |
| `consoles/<source-id>/<n>.sql` | console texts (0600) |
| `state.json` | open consoles, widths and dividers, the selected node, the row limit |
| `tunnels/{logs,pids,locks}` | tunnel logs, process ids and per-port locks |

Saved passwords are kept in the keychain under the service
`dev.socode.desktop.db`, as one item (account `passwords`) holding a JSON map
keyed by source id. A password that is not saved is kept in memory and asked
for again after a restart. Passwords are never logged.
