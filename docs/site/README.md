# The documentation on socode.dev/docs

These pages are what `https://socode.dev/docs` shows. The site
(`socodehq/socode.dev`, folder `docs/`) builds them with Fumadocs, so a change
to a feature and to its page belong in the same pull request. `docs/native/`
stays the place for design contracts and notes for contributors; nothing there
is published.

This file is not a page. Every other `.mdx` file is, at its path without the
extension (`agents/composer.mdx` is `/docs/agents/composer`), and `meta.json`
in each folder sets the order of the sidebar.

## Writing a page

- Start with frontmatter: `title` (a short name, sentence case, also the
  page's H1 and sidebar label) and `description` (one sentence, at most 160
  characters, without repeating the title). Never add an H1 in the body.
- Write for a person using SOCode, not for its contributors: what it is for,
  then how to do it, then details and limits. No source paths, crate names,
  decision numbers, phases, dates of renames or migration history.
- Say only what the released app does. Check every label, shortcut, default
  and setting path against the code, and write labels exactly as the app
  shows them, in **bold**; paths through the app are **Settings → General**.
- Plain, short sentences and active voice. No marketing words, no "simply",
  no exclamation marks, no emoji.
- Shortcuts are written with `<Kbd>`: `<Kbd>⌘K</Kbd>`,
  `<Kbd>⌘⇧D</Kbd>`.
- H2 for sections, H3 sparingly. Two to six H2s; split a page that needs more
  than about 1,200 words, reference pages aside.
- Link other pages with absolute paths, `/docs/projects/worktrees`. End a
  guide with a `## Next` section of two or three `<Card>`s.
- English only, like the rest of the repository.

## Components

These are available without an import; use nothing else, and no `import`,
`export` or `style`:

```mdx
<Callout title="Optional title">A note.</Callout>
<Callout type="warn">Something that can lose work or grant access.</Callout>

<Steps>
<Step>

### Do the first thing

Text.

</Step>
</Steps>

<Cards>
  <Card title="Worktrees" href="/docs/projects/worktrees" description="One sentence." />
</Cards>

<Tabs items={['JavaScript', 'Go']}>
<Tab value="JavaScript">

Content.

</Tab>
</Tabs>

<Accordions>
<Accordion title="A question?">An answer.</Accordion>
</Accordions>
```

`<AppWindow scene="database" caption="..." />` shows the site's drawing of the
app's window. Scenes: `agents`, `browser`, `emulator`, `database`, `apps`
(the API client), `plugins`, `code`. At most one a page, and only where the
drawing still matches the app.

Code fences take a language and, optionally, `title="socode.yaml"`. This is
MDX: outside code, write `\{`, `\<` or put the text in backticks, and write
comments as `{/* ... */}`.
