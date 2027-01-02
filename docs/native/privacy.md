# Privacy: anonymous usage counts

SOCode counts how many people use it, and nothing more. This
page lists everything it sends for that, and how to turn it off.

## What is sent

Four values:

| Value | Example | What it is |
|---|---|---|
| `id` | `3b241101-e2bb-4255-8caf-4136c566a962` | A random install ID (UUID v4), made once on your Mac and kept in SOCode's data folder (`install-id`). It is not derived from your hardware, your name, your account or anything else, so it cannot be traced back to you. |
| `v` | `0.2.0` | The SOCode version. |
| `os` | `26.1` | The macOS version. |
| `arch` | `arm64` | The processor type (`arm64` or `x86_64`). |

They are sent in two ways, both to `updates.socode.dev`:

- **The update check** appends them to the update feed's address
  (`/appcast.xml?id=…&v=…&os=…&arch=…`). This counts installs and daily
  active users.
- **A heartbeat** posts them as JSON to `/v1/heartbeat` shortly after launch
  and then every ten minutes while SOCode runs. This counts how many are
  online now.

Once a day, SOCode also counts plugins: it posts the names of the plugins
you installed from the plugin store and have turned on
(`{"plugins":["socode.dracula-theme"]}`) to
`plugins.socode.dev/v1/active`, so the store can show how many people use
one. This goes without the install ID. Plugins from a folder and plugins that
are off are never named. The server adds one to a total per plugin and day
and does not keep which plugins were named together. To count you once a
day, it holds the scrambled network address described under
[The plugin store](#the-plugin-store) for each plugin until midnight UTC.

Nothing else is ever sent for this: no name, email, account, project, file, folder,
URL, setting or anything you type. The server stores no IP addresses.

Development builds and runs on any data folder other than the installed
app's send nothing.

## The plugin store

While SOCode runs it downloads the plugin store's list and the list of
stopped plugins from `plugins.socode.dev`, and a plugin's files when you
install it. Opening a plugin's page downloads that page and its pictures,
and checking for updates downloads the pages of plugins that have one. These
are plain downloads: the request names the file and the SOCode version, with
no install ID and no list of the plugins you have (the daily plugin count
above is separate, and you can turn it off). The server keeps no
request logs. Development builds download them too.

A plugin's download also says whether it is an install, an update or a
repair, so the store can show how often a plugin was installed. The server
keeps totals per plugin and day. To count a plugin once per person and day,
it holds a scrambled form of the network address (a hash with a random value
made for that day) and deletes both at midnight UTC. The address itself is
never stored. Cloudflare, which runs the server, can restore deleted data of
this kind for 30 days.

### Rating plugins

The answer to that download carries a receipt, which SOCode keeps on your
Mac until you uninstall the plugin. The server does not note who got one.
Opening a plugin's Ratings tab downloads its ratings.

Rating a plugin or reporting a review needs an account, made when you sign
in with GitHub. The server asks GitHub for your public profile and public
organizations, then forgets GitHub's token. It stores your GitHub number and
name, when your GitHub account was made, those organizations, a scrambled
form of the session your Mac keeps in the keychain, and your ratings,
reviews and reports. Your GitHub name is shown beside your rating;
organizations and reports are not shown. When you rate, the server gets the
receipt of that one plugin and keeps a scrambled form of it. Your network
address is used to limit requests, in memory only.

"Delete account" under Plugins > Installed deletes all of this; Cloudflare
can restore deleted data of this kind for 30 days. If SOCode's reviewers
removed a rating of yours or blocked the account, your GitHub number, when
that account was made, and the plugin and stars of the removed rating stay,
without your name or text.

### Reporting a plugin

"Report a problem" opens a form on socode.dev and needs no account. The
server keeps the plugin, its version, what you chose and wrote, and your
email address if you give one (a copyright report needs it). Only SOCode's
reviewers read it, and it is deleted once it is dealt with. Your network
address is used to limit requests, in memory only.

## The GitHub star

If you use the GitHub CLI (`gh`), SOCode asks GitHub through it, shortly after
launch, whether your active account starred SOCode's repository. Only GitHub
gets this question; SOCode's servers do not, and SOCode never sees your token.
If there is no star, a card asks for one. The star is given only when you
press its button. Once you have starred, or chose "Don't show again", SOCode
does not ask GitHub again.

## Turning it off

Settings > General > Privacy > "Share anonymous usage counts". Off, the
heartbeat and the plugin count stop and the update check goes out without
these values (updates keep working). No install ID is created while it is off.
