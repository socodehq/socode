# Artifacts

When a chat publishes an artifact (the agent's `Artifact` tool), SOCode keeps
a copy of the published file and shows it in the app. An artifact therefore
stays readable after its file is moved or deleted, without going to claude.ai.
Documents a chat makes with the Claude Docs connector are listed with them.

## Links

A click on an artifact's claude.ai address opens its tab in SOCode, with "Open
in a side panel" on or off, whatever the link rules say and whether or not SOCode
knows the artifact. It never leads to a login page. This holds for replies, terminals, tool rows, Outputs, Mono
documents and tabs in windows of their own. Shift-click still opens a link in
the other browser. Not covered are a link inside a web page, and one that another
app hands to SOCode as the default browser. If SOCode is the default browser, that
includes Open on claude.ai.

## The library

The **Artifacts** tab lists every artifact the project's chats published, the
Claude Docs documents they made or read, and the documents its Monos wrote. Open it from **Artifacts** in the side panel's
start view or its `+` menu, from **Library** in the header of Outputs in the
activity panel, or with **Open Artifacts** in the command palette. With "Open
in a side panel" off it is a normal tab, and **Move to Tab** makes the panel's
tab one.

- **Order.** Newest first, with those of the chat in front before the others.
- **Search** looks in titles, descriptions, project names and Mono names;
  Return opens the first result. The menu beside it shows This Chat, This
  Project or All Projects.
- **An entry** has an icon for its type, its title, the chat (or the project,
  or the Mono that wrote it), when it was published and how many versions there
  are. "Not saved here" means that SOCode has the address but no copy.
- **The menu of an entry** (the … button or a right click): Open, Open Source,
  Go to Chat, Copy Link, Open on claude.ai, Share and Remove from Library.

## The viewer

A click opens the artifact in a tab of its own; one artifact keeps one tab.
It has no bar of its own: while it is in front, the versions (when there are
several), Reload and Share are at the right end of the tab strip, in the side
panel, a group or a window alike. **View Source** is in the Share menu.
Published again, the tab shows the new version, unless an older one was picked.
Without a copy it shows the artifact on claude.ai, once that is connected.

A Claude Docs document has no file. SOCode shows its text only when the call that
made it holds all of it, with the date it is from, and drops that text when the
chat changes the document afterwards. An outline with parts still to be written
is not shown as the document, and one is never put together from edits. Text
that a chat reads or exports later is not recognized yet.

Markdown is drawn like the editor's preview. An HTML page is untrusted: it runs
in a WebKit view of its own that keeps nothing, in a sandboxed frame without an
origin.

- It **can** run its own scripts, load scripts and styles from the six hosts
  claude.ai allows and fonts from Google Fonts, and follow links within itself.
- It **cannot** read local files, cookies, storage or sign-ins, make requests
  (`fetch`), load other remote images, call SOCode or open a page by itself. A
  link the user clicks opens where links open.

Pages are drawn on macOS only; elsewhere the viewer offers Open on claude.ai. A
page that uses `window.claude` is drawn with a line saying that parts of it
only work there.

## Outputs

What a chat made is at the top of Outputs in the activity panel, newest first and
before files and visuals, as soon as its call has finished, while the turn still
runs. A click opens the tab. A closed activity panel stays closed.

## Connecting claude.ai

An artifact without a saved copy, or of a kind SOCode does not draw, is read on
claude.ai itself, inside the artifact's tab (macOS only). That takes one sign-in:

- **Not connected**, the tab offers **Connect claude.ai**, Open on claude.ai (in
  the default browser) and Copy Link. No login page shows unless Connect is
  pressed.
- **Connect** opens claude.ai's own sign-in page in the tab, with the host of the
  page above it and Cancel. The user signs in there; SOCode has no part in it.
  Windows the sign-in opens are browser tabs. When it is done, the tab goes on
  to the artifact.
- **Connected**, such artifacts open directly. The page loads out of sight first:
  if claude.ai asks for a sign-in instead, because the session expired, the tab
  offers Connect again and does not show the login.
- **Disconnect** is in Settings > Browser > claude.ai connection. After asking, it
  deletes the cookies of claude.ai and the hosts under it, and no others.

The tab shows the artifact, not the rest of claude.ai:

- **It stays there.** Once shown, the page cannot leave the artifact's address,
  whether by a link, a script, a change of its history or the back and forward
  keys, and it has no history to go back to. A link to another artifact opens that
  one's tab, and any other link, also one for a new window, opens like a web link
  in a reply. Where claude.ai opens another page instead of the artifact, the tab
  says so.
- **It fills the tab.** SOCode looks for the largest frame on the page, else for
  its main landmark, and lays that over the whole tab; the sidebar, the header
  and the chat are hidden. Dialogs and menus of the page still show. It goes by
  the shape of the page, not by claude.ai's names, and it reads no text. A page
  with neither is shown as it is. Until this is settled (at most 8 seconds after
  the page has loaded) the tab shows a spinner.

The page uses the shared default profile of SOCode's browser, whose cookies stay
after a restart, whatever profile the project has. Who signed in to claude.ai in
that browser, or imported the cookies from another one, is therefore connected
already. SOCode stores no sign-in and no flag of its own: it looks whether the
profile has claude.ai's session cookie, by its name and never its value, and at
the address the page ends up at. It does not use the agents' own sign-in. The
tab's page is not among the agents' browser tabs, and its visits are not in the
browser's history. A sign-in in the shared profile does count for every tab that
uses it, though, also for one that an agent opens; a project with an isolated
browser profile keeps its agents out of it.

A saved copy always opens from the copy, without a sign-in and without looking for
one, in the isolated viewer that shares nothing with the browser's profile.
Once SOCode knows that claude.ai is connected, the Share menu of a saved
artifact has **Live Version**, which shows claude.ai's page instead.

## Share

The Share menu is in the tab strip and in an entry's menu:

- **Copy Link** copies the claude.ai address. An artifact is private until its
  owner shares it there. When it was private at its last publish, SOCode says
  that others can open it only after it is shared; it does not know whether
  that changed since.
- **Share on claude.ai** opens it in the default browser, where its owner can
  change who sees it.
- **Save As…** writes the shown version to a file named after the title: a
  complete HTML page that opens anywhere, or the Markdown as it is.
- **Share File…** (macOS) opens the system's share menu with that same file.

A Mono's document has no address and shows only the last two; an artifact that
is not saved here shows only the first two. SOCode uploads nothing itself and
changes no permission on claude.ai.

## What is kept, and where

- **Files.** Copies are beside the database, in `socode.db.artifacts` in
  SOCode's data folder (`~/Library/Application Support/SOCode`, or
  "SOCode Development"): one folder per artifact, one read-only file per
  version. The list is in `socode.db.gpui.sqlite3`. Database backups do not
  contain the copies. Nothing is written into the project.
- **Limits.** A file over 24 MiB is not copied, and an artifact keeps its last
  10 versions. Pages agents write are far smaller than that, so the first limit
  only stops data that ended up in one; ten versions are enough to go back
  without letting a page that is published all day take more and more room.
- **Private.** Copies stay on this computer. They are not sent anywhere,
  logged or counted.
- **Mono documents** are not copied. The library shows the ones Monos keep.
- **Removing.** Remove from Library deletes SOCode's copies of one artifact
  after asking. claude.ai and the agent's own file are not changed; publishing
  it again brings it back. To remove every copy, quit SOCode and delete the
  `socode.db.artifacts` folder. Deleting a chat keeps its artifacts; they only
  lose Go to Chat.

## Artifacts from before the library

Once, in the background, SOCode reads the finished `Artifact` and Claude Docs
calls in its own stored chats. It copies the file when it is still there. When it is not, or when
it was published again since, SOCode rebuilds the published text from the chat's
own Write and Edit calls, but only when nothing else could have changed it in
between: after a shell command, for example, it does not guess. The rest is
listed as "Not saved here". A library filled before it knew artifacts without a file gets
those in a second look, which leaves the other entries alone. Nothing is fetched from claude.ai, and the agents'
own transcript files are not read.

## In the code

- `crates/socode-core/src/artifacts.rs`: what a call published, the limits and
  the one-time fill (`fill`).
- `crates/socode-core/src/store/artifacts.rs`: the list and the copies.
- `crates/socode-gpui/src/artifact.rs` and `artifact/`: the viewer, the
  library, its tab and the Share menu.
- `crates/socode-gpui/src/artifact/live.rs`: the connection to claude.ai and its
  page in the tab; `live.js` keeps that page at the artifact and makes it fill
  the tab, and `BrowserView::lock` in `crates/socode-cef` cancels what leaves it.
- `crates/socode-gpui/src/shell/artifacts.rs`: opening them from everywhere.
