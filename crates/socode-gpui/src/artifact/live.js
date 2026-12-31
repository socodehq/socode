// Keeps claude.ai's page of the artifact `id` at the artifact, and its content
// over the whole page. Runs at the start of each document, in the Layers'
// world. It finds the content by its shape and reads no text of the page.
((id) => {
  const here = (url) => {
    const at = new URL(url);
    return at.origin === location.origin
      && at.pathname.split("/").some((part) => part === id || part.endsWith(`-${id}`));
  };
  if (window.top !== window || globalThis.socodePlaced || !here(location.href)) return;

  // What the page's own router does not hear, Chromium does as a navigation,
  // which the app sees and stops.
  addEventListener("click", (event) => {
    const link = event.composedPath().find((el) => el.matches?.("a[href]"));
    if (/^https?:$/.test(link?.protocol) && !here(link.href)) event.stopImmediatePropagation();
  }, true);
  navigation.addEventListener("navigate", (event) => {
    const { sameDocument, url } = event.destination;
    if (here(url)) return;
    event.stopImmediatePropagation();
    if (!sameDocument) return;
    if (event.cancelable) event.preventDefault();
    if (event.navigationType !== "traverse") setTimeout(() => { location.href = url; });
  });

  // What the content opens at the end of the body.
  const OPEN = ":is([role=dialog],[role=alertdialog],[role=menu],[role=listbox],[role=tooltip],"
    + "dialog[open],[popover])";
  const WAITING = "html { opacity: 0 !important }";
  const FILLED = `
    body :not([data-socode-path], [data-socode-fill], [data-socode-fill] *, ${OPEN}, ${OPEN} *) {
      visibility: hidden !important;
    }
    :where(${OPEN}) { visibility: visible }
    [data-socode-path], [data-socode-fill] {
      transform: none !important;
      translate: none !important;
      rotate: none !important;
      scale: none !important;
      filter: none !important;
      backdrop-filter: none !important;
      perspective: none !important;
      contain: none !important;
      content-visibility: visible !important;
      will-change: auto !important;
      clip-path: none !important;
      mask: none !important;
      opacity: 1 !important;
      animation: none !important;
      transition: none !important;
    }
    [data-socode-path] { container-type: normal !important }
    [data-socode-fill] {
      position: fixed !important;
      inset: 0 !important;
      z-index: 0 !important;
      display: block !important;
      width: 100% !important;
      height: 100% !important;
      min-width: 0 !important;
      min-height: 0 !important;
      max-width: none !important;
      max-height: none !important;
      margin: 0 !important;
      border: 0 !important;
      border-radius: 0 !important;
    }
    [data-socode-fill]:not(iframe) { overflow: auto !important; box-sizing: border-box !important }`;

  const sheet = new CSSStyleSheet();
  let target = null;
  let frames = 0;
  // When the document was complete, or lost its target after that.
  let since;
  let settle;
  globalThis.socodePlaced = new Promise((resolve) => { settle = resolve; });

  const largest = (selector) => {
    let best = { area: 0 };
    for (const el of document.querySelectorAll(selector)) {
      if (!el.checkVisibility({ visibilityProperty: true, opacityProperty: true })) continue;
      const box = el.getBoundingClientRect();
      const width = Math.min(box.right, innerWidth) - Math.max(box.left, 0);
      const height = Math.min(box.bottom, innerHeight) - Math.max(box.top, 0);
      const area = Math.max(width, 0) * Math.max(height, 0);
      if (area > best.area) best = { area, el };
    }
    return best;
  };
  const pick = () => {
    const enough = innerWidth * innerHeight * 0.25;
    const frame = largest("iframe");
    const main = largest("main, [role=main]");
    const minor = main.el?.contains(frame.el) && frame.area < main.area * 0.4;
    if (frame.el && frame.area >= enough && !minor) return frame.el;
    return main.area >= enough ? main.el ?? null : null;
  };
  const clear = () => {
    sheet.replaceSync("");
    for (const name of ["data-socode-fill", "data-socode-path"]) {
      for (const el of document.querySelectorAll(`[${name}]`)) el.removeAttribute(name);
    }
  };
  const fit = () => {
    if (!document.adoptedStyleSheets.includes(sheet)) document.adoptedStyleSheets.push(sheet);
    const count = document.querySelectorAll("iframe").length;
    if (target?.isConnected && target.checkVisibility({ visibilityProperty: true })) {
      if (target.localName === "iframe" || count === frames) return;
    } else if (target) {
      since = undefined;
    }
    clear();
    if (document.readyState === "complete") since ??= performance.now();
    const waited = since === undefined ? 0 : performance.now() - since;
    target = pick();
    frames = count;
    // A frame may still come.
    if (target && target.localName !== "iframe" && waited < 2000) target = null;
    if (target) {
      target.setAttribute("data-socode-fill", "");
      for (let el = target.parentElement; el && el !== document.documentElement; el = el.parentElement) {
        el.setAttribute("data-socode-path", "");
      }
      sheet.replaceSync(FILLED);
    } else if (waited < 8000) {
      return sheet.replaceSync(WAITING);
    }
    settle();
  };
  const tick = () => {
    try {
      fit();
    } catch {
      clearInterval(timer);
      settle();
      clear();
    }
  };
  const timer = setInterval(tick, 250);
  tick();
})
