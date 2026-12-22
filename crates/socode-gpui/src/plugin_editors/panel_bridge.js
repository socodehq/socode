// The message bridge of a plugin's HTML panel (docs/native/plugins/ui.md §10).
// Served as the page's first script, before any of its own: it defines
// `window.socode`. It talks to SOCode over its own origin:
//   POST /__socode/api      {op: "post", message} -> {ok, value} | {ok:false, error}
//   GET  /__socode/events                         -> [event, ...] (long poll)
// `post` goes to the plugin's worker (`panel.message`); what the worker
// sends with `panel.post` arrives as `message` events. Messages are JSON,
// at most 64 KiB each.
(() => {
  'use strict';
  const cfg = globalThis.__SOCODE_CFG;
  delete globalThis.__SOCODE_CFG;
  const root = document.documentElement;
  const MAX_MESSAGE = 64 * 1024;

  const style = document.createElement('style');
  style.id = 'socode-design-tokens';
  (document.head || root).appendChild(style);
  let theme = cfg.theme;
  const themeListeners = new Set();
  const applyTheme = (next) => {
    theme = next;
    root.classList.toggle('dark', next.dark);
    root.classList.toggle('light', !next.dark);
    root.style.colorScheme = next.dark ? 'dark' : 'light';
    style.textContent = `:root{${next.tokens}}`;
  };
  applyTheme(theme);

  const headers = { 'x-socode-session': cfg.session };
  const call = async (op, body = {}) => {
    const response = await fetch('/__socode/api', {
      method: 'POST',
      headers: { ...headers, 'content-type': 'application/json' },
      body: JSON.stringify({ op, ...body }),
    });
    if (!response.ok) {
      const error = new Error(`SOCode refused the call (${response.status})`);
      error.code = response.status === 400 ? 'too_large' : 'unavailable';
      throw error;
    }
    const reply = await response.json();
    if (!reply.ok) {
      const error = new Error(reply.error?.message || 'SOCode refused the call');
      error.code = reply.error?.code || 'action_failed';
      throw error;
    }
    return reply.value;
  };

  const messageListeners = new Set();
  const handle = (event) => {
    if (event.type === 'message') {
      for (const listener of [...messageListeners]) {
        try {
          listener(event.message);
        } catch (error) {
          console.error(error);
        }
      }
    } else if (event.type === 'theme') {
      applyTheme(event.theme);
      for (const listener of [...themeListeners]) {
        try {
          listener({ dark: theme.dark });
        } catch (error) {
          console.error(error);
        }
      }
    }
  };
  (async () => {
    for (;;) {
      let events;
      try {
        const response = await fetch('/__socode/events', { headers });
        if (response.status === 410) return;
        events = await response.json();
      } catch {
        await new Promise((resolve) => setTimeout(resolve, 500));
        continue;
      }
      for (const event of events) handle(event);
    }
  })();

  // A message to the plugin's worker; resolves with what its handler
  // returned. Only JSON travels, at most 64 KiB.
  const post = async (message) => {
    const text = JSON.stringify(message === undefined ? null : message);
    if (text === undefined) throw new TypeError('socode.post: the message is not JSON');
    if (new TextEncoder().encode(text).length > MAX_MESSAGE) {
      const error = new Error('The message is larger than 64 KiB.');
      error.code = 'too_large';
      throw error;
    }
    return call('post', { message: JSON.parse(text) });
  };

  const methods = ['post', 'onMessage'];
  const api = Object.freeze({
    post,
    onMessage(listener) {
      if (typeof listener !== 'function') throw new TypeError('socode.onMessage: a function');
      messageListeners.add(listener);
      return { dispose: () => messageListeners.delete(listener) };
    },
    theme: Object.freeze({
      get dark() {
        return theme.dark;
      },
      onChange(listener) {
        themeListeners.add(listener);
        return { dispose: () => themeListeners.delete(listener) };
      },
    }),
    panel: Object.freeze({ view: cfg.view, contribution: cfg.contribution }),
    host: Object.freeze({ has: (method) => methods.includes(method) }),
    locale: cfg.locale,
  });
  Object.defineProperty(globalThis, 'socode', { value: api });
})();
