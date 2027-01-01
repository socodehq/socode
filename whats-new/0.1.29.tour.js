// SOCode 0.1.29's feature tour: one draw function per step of `tour.steps`
// in 0.1.29.md. Each returns the shapes of an 800×450 stage `t` seconds after
// the step opened. The first two steps show pictures of the app itself, taken
// with made-up projects and served from updates.socode.dev/tour/0.1.29/; the
// others are drawn in the colors of the user's theme (whats-new/README.md,
// "Feature tour").

const clamp = x => Math.max(0, Math.min(1, x));
// How far `t` is between `a` and `b`, 0–1.
const seg = (t, a, b) => clamp((t - a) / (b - a));
const ease = x => 1 - Math.pow(1 - x, 3);
const glide = x => x * x * (3 - 2 * x);
const mix = (a, b, x) => a + (b - a) * x;
// 1 between `a` and `b`, fading in and out over `f` seconds.
const during = (t, a, b, f = .25) => seg(t, a, a + f) * (1 - seg(t, b - f, b));
// The part of `value` typed so far.
const typed = (value, t, start, each = .09) => value.slice(0, Math.max(0, Math.floor((t - start) / each)));

const box = (x, y, w, h, color, opacity, radius = 0) => opacity <= 0 || w <= 0 || h <= 0 ? [] : [
  visual.rect(x, y, w, h, {color, opacity: Math.min(1, opacity), radius}),
];
const edge = (x, y, w, h, opacity, radius = 0, color = 'ink', stroke = 1) => opacity <= 0 ? [] : [
  visual.rect(x, y, w, h, {color, stroke, opacity: Math.min(1, opacity), radius}),
];
const rule = (x1, y1, x2, y2, on) => on <= 0 ? [] : [visual.line(x1, y1, x2, y2, {width: 1, color: 'ink', opacity: .12 * on})];
const text = (x, y, value, on, o = {}) => on <= 0 || value === '' ? [] : [
  visual.label(x, y, value, {size: o.size ?? 12, color: o.color ?? 'ink', weight: o.weight ?? 'regular',
    align: o.align ?? 'left', opacity: Math.min(1, on)}),
];
const quiet = (x, y, value, on, o = {}) => text(x, y, value, on, {color: 'muted', size: 11, ...o});
const picture = (name, x, y, w, h, opacity, o = {}) => opacity <= 0 ? [] : [
  visual.image(name, x, y, w, h, {opacity: Math.min(1, opacity), radius: o.radius ?? 10, frame: o.frame ?? true}),
];
// A solid pane with a hairline around it.
const pane = (x, y, w, h, on, radius = 12, tint = .045) => [
  ...box(x, y, w, h, 'surface', on, radius), ...box(x, y, w, h, 'ink', tint * on, radius), ...edge(x, y, w, h, .15 * on, radius),
];
const ring = (x, y, w, h, on, color = 'accent', radius = 8) => [
  ...box(x, y, w, h, color, .1 * on, radius), ...edge(x, y, w, h, on, radius, color, 1.5),
];
// A click at x, y: a ring that grows and fades.
const pulse = (x, y, t, start, color = 'accent') => {
  const p = seg(t, start, start + .6);
  return p <= 0 || p >= 1 ? [] : [
    visual.circle(x, y, 6 + 20 * ease(p), {color, stroke: 2.5, opacity: 1 - p}),
    visual.circle(x, y, 6, {color, opacity: .8 * (1 - p)}),
  ];
};
// The heading of a scene, with a short line under it.
const say = (title, line, on) => on <= 0 ? [] : [
  ...text(400, 20 + 8 * (1 - ease(on)), title, on, {size: 21, weight: 'bold', align: 'center'}),
  ...text(400, 52 + 8 * (1 - ease(on)), line, on, {size: 14, color: 'muted', align: 'center'}),
];
// Soft light behind a scene: stacked translucent circles that drift.
const glow = (cx, cy, r, color, t) => [1, .82, .64, .46, .28].map(k =>
  visual.circle(cx + 10 * Math.sin(t * .6), cy + 8 * Math.cos(t * .5), r * k, {color, opacity: .03}));
const chip = (x, y, w, value, on, active) => [
  ...box(x, y, w, 24, 'ink', (active ? .14 : .05) * on, 7),
  ...text(x + w / 2, y + 5, value, on, {size: 11.5, align: 'center', color: active ? 'ink' : 'muted', weight: active ? 'medium' : 'regular'}),
];
// A key, lit while `lit` is above 0 and pressed down as it is hit.
const key = (x, y, w, value, on, lit) => {
  const down = 2 * during(lit, .01, .99, .4);
  return [
    ...box(x, y + 3, w, 32, 'ink', .2 * on, 8),
    ...box(x, y + down, w, 32, 'surface', on, 8), ...box(x, y + down, w, 32, 'ink', .1 * on, 8),
    ...box(x, y + down, w, 32, 'accent', .35 * on * Math.min(1, lit * 3), 8),
    ...edge(x, y + down, w, 32, .25 * on, 8),
    ...text(x + w / 2, y + 7 + down, value, on, {size: 15, weight: 'semibold', align: 'center'}),
  ];
};

// 1. The new setup's steps pass by; below, how those who already use SOCode
// open it, played through on the command palette.
const SCREENS = ['1-welcome', '1-appearance', '1-layout', '1-agents', '1-plugins'];
const PRESS = 7.9, TYPE = 8.7, ENTER = 10.9;
const setup = t => {
  const out = [...glow(180, 170, 250, 'accent', t), ...glow(630, 180, 250, 'series3', t)];
  // The steps, the one in front largest.
  const gone = glide(seg(t, 7.2, 7.7)), come = ease(seg(t, 0, .6));
  const at = [1.7, 3.1, 4.5, 5.9].reduce((sum, start) => sum + glide(seg(t, start, start + .55)), 0);
  const W = 496, H = W * 709 / 1100, middle = 180;
  SCREENS.map((name, i) => ({name, off: i - at}))
    .filter(({off}) => Math.abs(off) < 1.9)
    .sort((a, b) => Math.abs(b.off) - Math.abs(a.off))
    .forEach(({name, off}) => {
      const near = Math.min(1, Math.abs(off)), k = mix(1, .74, near) * mix(.94, 1, come) * mix(1, .94, gone);
      const on = (1 - seg(Math.abs(off), 1.25, 1.85)) * come * (1 - gone), x = 400 + 318 * off - W * k / 2, y = middle - H * k / 2;
      // Those behind are shaded, not see-through.
      out.push(...picture(name, x, y, W * k, H * k, on, {radius: 8 * k}), ...box(x, y, W * k, H * k, 'surface', .62 * near * on, 8 * k));
    });
  // The command palette: empty, then with what was typed.
  const palette = ease(seg(t, PRESS + .25, PRESS + .55)), found = glide(seg(t, TYPE + .5, TYPE + .95)), chosen = seg(t, ENTER + .15, ENTER + .4);
  const w0 = 380, w1 = 590, h1 = w1 * 378 / 1081;
  out.push(...picture('1-palette', 400 - w0 / 2, 18 + 10 * (1 - palette), w0, w0 * 920 / 1081, palette * (1 - found), {radius: 9}));
  const grown = mix(.86, 1, found);
  out.push(...picture('1-onboard', 400 - w1 * grown / 2, 76, w1 * grown, h1 * grown, found * (1 - chosen), {radius: 12}));
  out.push(...pulse(400 - w1 / 2 + 150, 76 + h1 * .38, t, ENTER));
  // The setup, as it opens for them.
  const again = ease(seg(t, ENTER + .25, ENTER + .75)), k = mix(.92, 1, again);
  out.push(...picture('1-again', 400 - W * k / 2, middle - H * k / 2, W * k, H * k, again, {radius: 8}));
  // How to open it, in view the whole time.
  const on = ease(seg(t, .5, 1)), x = 24, y = 362 + 14 * (1 - on), w = 752, h = 72;
  const call = seg(t, 7.2, 7.6);
  out.push(...pane(x, y, w, h, on, 14, .06), ...box(x, y, w, h, 'accent', .07 * on, 14), ...edge(x, y, w, h, mix(.35, .9, call) * on, 14, 'accent', 1.5));
  out.push(...text(x + 22, y + 16, 'Already using SOCode?', on, {size: 15.5, weight: 'bold'}));
  out.push(...quiet(x + 22, y + 39, 'Open the new setup whenever you like.', on, {size: 12.5}));
  const row = y + 18, pressed = during(t, PRESS, PRESS + .7, .15), entered = during(t, ENTER - .1, ENTER + .6, .15);
  out.push(...quiet(x + 318, row + 9, 'Press', on, {size: 13}), ...key(x + 358, row, 34, '⌘', on, pressed), ...key(x + 397, row, 34, 'P', on, pressed));
  const word = t < TYPE - .3 ? 'onboard' : typed('onboard', t, TYPE - .1, .08), typing = during(t, TYPE - .3, ENTER - .2, .2);
  out.push(...quiet(x + 444, row + 9, 'type', on, {size: 13}), ...box(x + 476, row, 96, 34, 'surface', on, 8), ...box(x + 476, row, 96, 34, 'ink', .05 * on, 8));
  out.push(...edge(x + 476, row, 96, 34, .25 * on, 8), ...edge(x + 476, row, 96, 34, typing * on, 8, 'accent', 1.5));
  out.push(...text(x + 488, row + 8, word, on, {size: 14, weight: 'semibold', color: 'accent'}));
  out.push(...quiet(x + 585, row + 9, 'and press', on, {size: 13}), ...key(x + 653, row, 76, 'Enter', on, entered));
  return out;
};

// 2. Migrate fills the stage: three apps are ticked, and their projects wait
// in a later step.
const migrate = t => {
  const out = [];
  // Closer on the apps and what the one shown has, without the list of steps.
  const close = glide(seg(t, .9, 1.7)) * (1 - glide(seg(t, 7.2, 7.9))), zoom = mix(1, 800 / 648, close), left = 150 * close;
  const at = (x, y) => [(x - left) * zoom, y * zoom];
  const shot = (name, on) => picture(name, -left * zoom, 0, 800 * zoom, 450 * zoom, on, {radius: 11 * (1 - close), frame: false});
  const circle = (x, y, w, h, on, color) => { const [a, b] = at(x, y); return ring(a, b, w * zoom, h * zoom, on, color); };
  const click = (x, y, start) => pulse(...at(x, y), t, start);
  out.push(...shot('2-m0', ease(seg(t, 0, .4))));
  out.push(...shot('2-m1', seg(t, 2.3, 2.5)), ...shot('2-m2', seg(t, 4.5, 4.7)), ...shot('2-m3', seg(t, 5.7, 5.9)));
  out.push(...shot('2-projects', seg(t, 7.5, 7.9)));
  out.push(...click(176, 101.6, 2.15), ...circle(445, 65, 338, 186, during(t, 2.8, 4.1), 'positive'));
  out.push(...click(176, 127.5, 4.35), ...click(176, 253.4, 5.55), ...circle(445, 65, 338, 28, during(t, 6.1, 7.1), 'positive'));
  out.push(...circle(161, 125, 406, 130, seg(t, 8.4, 8.7), 'positive'));
  return out;
};

// 3. A session starts three others; folded, a count stands for them.
const SESSIONS = [
  ['Plan the new checkout', 0, 0, 'accent'], ['Write the payment tests', 1, 1.5, 'positive'],
  ['Update the API', 1, 2.1, 'accent'], ['Check the old clients', 2, 2.9, 'warning'],
];
const sessions = t => {
  const out = [...glow(260, 260, 250, 'accent', t), ...glow(560, 250, 250, 'positive', t)];
  const on = ease(seg(t, 0, .5)), x = 190, y = 96 + 18 * (1 - on), w = 420, h = 324;
  out.push(...pane(x, y, w, h, on), ...quiet(x + 20, y + 16, 'Projects', on, {size: 12, weight: 'medium'}));
  out.push(...box(x + 12, y + 42, w - 24, h - 56, 'ink', .05 * on, 10), ...text(x + 30, y + 55, 'storefront', on, {size: 14, weight: 'semibold'}));
  const fold = glide(seg(t, 5.1, 5.5)) * (1 - glide(seg(t, 7.3, 7.7)));
  const shown = SESSIONS.map(([, depth, start]) => depth ? glide(seg(t, start, start + .4)) * (1 - fold) : 1);
  let ry = y + 86;
  SESSIONS.forEach(([name, depth, start, color], i) => {
    const row = on * shown[i], rx = x + 34 + depth * 26;
    if (i === 0) out.push(...box(x + 20, ry, w - 40, 38, 'ink', .09 * on, 8));
    if (depth) out.push(...rule(rx - 14, ry, rx - 14, ry + 38 * shown[i], row * 1.6));
    const beat = .65 + .35 * Math.sin(t * 5 + i);
    if (row > 0) out.push(visual.circle(rx + 5, ry + 19, 4.5, {color, opacity: row * (color === 'accent' ? beat : 1)}));
    out.push(...text(rx + 20, ry + 11, name, row * row, {size: 13.5, weight: i ? 'regular' : 'medium'}));
    if (depth) out.push(...quiet(x + w - 34, ry + 12, ['', 'Done', 'Working', 'Needs you'][i], row * row, {align: 'right', size: 11.5, color: i === 3 ? 'warning' : 'muted'}));
    ry += i ? 42 * shown[i] : 44;
  });
  // The chevron, or the count with the most urgent state.
  const cx = x + w - 42, cy = y + 105, has = seg(t, 1.5, 1.8) * on;
  if (has * (1 - fold) > 0) out.push(visual.polyline([[cx - 5, cy - 2], [cx, cy + 3], [cx + 5, cy - 2]], {width: 1.8, color: 'muted', opacity: has * (1 - fold)}));
  out.push(...box(cx - 24, cy - 11, 42, 22, 'warning', .18 * fold, 11), ...text(cx + 4, cy - 8, '3', fold, {size: 12.5, weight: 'semibold', align: 'center'}));
  if (fold > 0) out.push(visual.circle(cx - 12, cy, 4, {color: 'warning', opacity: fold}));
  out.push(...pulse(cx, cy, t, 4.85), ...pulse(cx, cy, t, 7.05));
  out.push(...say('One session starts others', 'Each is listed under the one that started it.', during(t, .1, 4.5)));
  out.push(...say('Fold them away', 'The count shows the most urgent state among them.', during(t, 4.55, 6.9)));
  out.push(...say('Open them again any time', 'Every level folds on its own.', seg(t, 6.95, 7.2)));
  return out;
};

// 4. A few letters find a branch; its folders stay around it.
const BRANCHES = [
  ['Local', 0, true], ['main', 1, false], ['feature', 1, false], ['alerts-by-source', 2, false], ['release', 1, true],
  ['billing-service-api', 2, true], ['web-client', 2, false],
  ['Remote', 0, true], ['origin/release', 1, true], ['billing-service-api', 2, true],
];
const branches = t => {
  const out = [...glow(250, 250, 250, 'series3', t), ...glow(570, 260, 250, 'accent', t)];
  const on = ease(seg(t, 0, .5)), x = 200, y = 92 + 18 * (1 - on), w = 400, h = 340;
  out.push(...pane(x, y, w, h, on), ...rule(x, y + 46, x + w, y + 46, on));
  const word = typed('bilapi', t, 1.6, .16), f = glide(seg(t, 2.8, 3.3));
  out.push(...(word ? text(x + 20, y + 14, word, on, {size: 15, weight: 'medium'}) : quiet(x + 20, y + 15, 'Search branches', on, {size: 14})));
  let ry = y + 58;
  BRANCHES.forEach(([name, depth, keep], i) => {
    const row = on * seg(t, .2 + i * .04, .5 + i * .04) * (keep ? 1 : 1 - seg(f, 0, .5)), rx = x + 20 + depth * 22;
    const folder = depth === 0 || name === 'feature' || name.endsWith('release'), hit = name.startsWith('billing');
    if (i === 5) out.push(...box(x + 8, ry - 5, w - 16, 27, 'accent', .2 * f, 7));
    if (folder && row > 0) out.push(visual.polyline([[rx, ry + 6], [rx + 4, ry + 10], [rx + 8, ry + 6]], {width: 1.6, color: 'muted', opacity: row}));
    // The letters that matched: "bil" and "api".
    if (hit) out.push(...box(rx + 15, ry - 1, 17, 19, 'accent', .38 * f, 4), ...box(rx + 108, ry - 1, 21, 19, 'accent', .38 * f, 4));
    out.push(...text(rx + 16, ry, name, row, {size: 13, color: depth === 0 ? 'muted' : 'ink', weight: hit ? 'medium' : 'regular'}));
    ry += keep ? 28 : 28 * (1 - f);
  });
  out.push(...key(x + w - 84, y + h - 48, 66, 'Enter', seg(t, 4.3, 4.6), during(t, 5, 5.8, .15)));
  out.push(...quiet(x + 20, y + h - 38, 'Checks out the best match', seg(t, 4.3, 4.6), {size: 12.5}));
  out.push(...say('Too many branches?', 'Click the branch in the footer and type.', during(t, .1, 1.9)));
  out.push(...say('Type the starts of its words', '“bil” and “api” are enough for this one.', seg(t, 1.95, 2.2)));
  return out;
};

// 5. One button takes the files Git ignores out of a search.
const HITS = [
  ['const retry = 3;', 'src/api.ts', false], ['e.retry=function(t){return', 'dist/app.min.js', true],
  ['export function retry(job) {', 'src/queue.ts', false], ['"retry": { "covered": 12 }', 'coverage/report.json', true],
  ['How to retry a delivery', 'README.md', false], ['var retry=r(41),n=r(7);', 'dist/vendor.js', true],
];
const ignored = t => {
  const out = [...glow(260, 250, 260, 'positive', t), ...glow(570, 260, 250, 'accent', t)];
  const on = ease(seg(t, 0, .5)), x = 90, y = 92 + 18 * (1 - on), w = 620, h = 340;
  const word = typed('retry', t, .5, .1);
  out.push(...pane(x, y, w, h, on), ...(word ? text(x + 22, y + 15, word, on, {size: 16, weight: 'medium'}) : quiet(x + 22, y + 16, 'Search', on, {size: 15})));
  out.push(...rule(x, y + 50, x + w, y + 50, on));
  ['All', 'Files', 'Content'].forEach((name, i) => out.push(...chip(x + 16 + i * 64, y + 59, i === 2 ? 72 : 58, name, on, i === 2)));
  // The button: an eye with a stroke through it.
  const off = seg(t, 3.1, 3.3), bx = x + w - 48, by = y + 58, tone = off > .5 ? 'accent' : 'muted';
  out.push(...box(bx, by, 30, 26, 'ink', .08 * on, 7), ...box(bx, by, 30, 26, 'accent', .25 * off, 7), ...edge(bx, by, 30, 26, off, 7, 'accent', 1.5));
  if (on > 0) out.push(
    visual.polyline([[bx + 7, by + 13], [bx + 11, by + 9], [bx + 15, by + 8], [bx + 19, by + 9], [bx + 23, by + 13], [bx + 19, by + 17], [bx + 15, by + 18], [bx + 11, by + 17], [bx + 7, by + 13]], {width: 1.5, color: tone, opacity: on}),
    visual.circle(bx + 15, by + 13, 2.2, {color: tone, opacity: on}), visual.line(bx + 8, by + 20, bx + 22, by + 6, {width: 1.5, color: tone, opacity: on}));
  const tip = during(t, 2.1, 5.2);
  out.push(...quiet(bx - 12, by + 5, 'Skip ignored files  ⌥I', tip, {size: 12.5, align: 'right', color: 'ink'}), ...pulse(bx + 15, by + 13, t, 2.9));
  out.push(...rule(x, y + 94, x + w, y + 94, on));
  const f = glide(seg(t, 3.4, 3.9));
  HITS.forEach(([line, name, skipped], i) => {
    const row = seg(t, 1 + i * .06, 1.25 + i * .06) * (skipped ? 1 - seg(f, 0, .5) : 1);
    const above = HITS.slice(0, i).filter(hit => !hit[2]).length, ry = y + 106 + mix(i, above, skipped ? 0 : f) * 37;
    out.push(...text(x + 24, ry + 2, line, row, {size: 13, color: skipped ? 'muted' : 'ink'}), ...quiet(x + w - 24, ry + 3, name, row, {align: 'right', size: 12, color: skipped ? 'warning' : 'muted'}));
  });
  out.push(...quiet(x + w / 2, y + h - 28, '3 matches in 3 files', seg(t, 4, 4.3), {align: 'center', size: 12.5}));
  out.push(...say('Build output in the way?', 'A content search reads the files Git ignores too.', during(t, .1, 2.6)));
  out.push(...say('Search only your own files', 'Click the button again to see every file.', seg(t, 2.65, 2.9)));
  return out;
};

// 6. The So Many Sessions plugin: the open sessions as cards, which get a
// summary and a tag, and one that is done is archived with its worktree.
const CARDS = [
  ['Gift cards', 'Can close', 'positive', 'gift-cards', ['Customers can pay', 'with a gift card.'], ['Merged, and all', 'tests pass.']],
  ['Email provider', 'Needs you', 'warning', 'order-emails', ['Compares providers', 'for order emails.'], ['Two are left.', 'Pick one.']],
  ['Faster search', 'Waiting', 'muted', 'faster-search', ['Makes product search', 'six times faster.'], ['The pull request', 'waits for a review.']],
  ['Stock badges', 'Unfinished', 'accent', 'main', ['Shows a badge when', 'stock runs low.'], ['The badge itself', 'is still missing.']],
  ['Discount codes', 'Can close', 'positive', 'main', ['Explains how codes', 'are checked.'], ['Answered. Nothing', 'is left to do.']],
];
const ASK = 5, DELETE = 7.1;
const manySessions = t => {
  const out = [...glow(230, 260, 250, 'positive', t), ...glow(580, 260, 250, 'accent', t)];
  const w = 172, h = 306, step = w + 12, top = 112;
  const gone = glide(seg(t, DELETE + .2, DELETE + .6)), moved = glide(seg(t, DELETE + .45, DELETE + 1));
  CARDS.forEach(([title, tag, color, branch, about, stands], i) => {
    const first = i === 0, last = i === CARDS.length - 1, come = ease(seg(t, i * .1, .5 + i * .1));
    const on = come * (first ? 1 - gone : last ? moved : 1);
    if (on <= 0) return;
    const x = 38 + (i - moved) * step + (first ? moved * step : 0), y = top + 18 * (1 - come) + (first ? 14 * gone : 0), ix = x + 16;
    // The summary replaces grey lines, one card after the other.
    const ready = last ? 1 : seg(t, 2 + i * .4, 2.4 + i * .4), read = seg(ready, .5, 1), grey = on * (1 - seg(ready, 0, .5));
    const asks = first ? seg(t, ASK + .1, ASK + .35) : 0, body = on * read * (1 - asks);
    out.push(...pane(x, y, w, h, on));
    const tw = tag.length * 6.4 + 18;
    out.push(...box(ix, y + 16, tw, 22, color, .18 * on * read, 7), ...text(ix + tw / 2, y + 20, tag, on * read, {size: 11.5, weight: 'semibold', align: 'center', color}));
    out.push(...box(ix, y + 16, 62, 22, 'ink', .07 * grey, 7));
    out.push(...text(ix, y + 50, title, on, {size: 15, weight: 'semibold'}), ...quiet(ix, y + 72, branch, on, {size: 11.5}));
    [0, 1, 3, 4].forEach((line, k) => out.push(...box(ix, y + 102 + line * 21, k % 2 ? 92 : 136, 9, 'ink', (.07 + .03 * Math.sin(t * 5 + i)) * grey, 4)));
    about.forEach((line, k) => out.push(...text(ix, y + 98 + k * 18, line, body, {size: 12.5})));
    out.push(...quiet(ix, y + 146, 'Where it stands', body, {size: 11}));
    stands.forEach((line, k) => out.push(...text(ix, y + 164 + k * 18, line, body, {size: 12.5})));
    const foot = on * (1 - asks);
    out.push(...rule(ix, y + h - 54, x + w - 16, y + h - 54, foot), ...box(x + w - 86, y + h - 42, 70, 28, 'ink', .05 * foot, 7), ...edge(x + w - 86, y + h - 42, 70, 28, .2 * foot, 7));
    out.push(...text(x + w - 51, y + h - 36, 'Archive', foot, {size: 12, weight: 'medium', align: 'center'}));
    if (!first) return;
    // The question about its worktree, in the card itself.
    out.push(...text(ix, y + 98, 'Delete its worktree', on * asks, {size: 12.5}), ...text(ix, y + 116, 'too?', on * asks, {size: 12.5}));
    ['Archive and delete', 'Keep worktree'].forEach((label, k) => out.push(
      ...box(ix, y + 146 + k * 38, w - 32, 30, 'ink', .05 * on * asks, 7), ...edge(ix, y + 146 + k * 38, w - 32, 30, .2 * on * asks, 7),
      ...text(x + w / 2, y + 153 + k * 38, label, on * asks, {size: 12, weight: 'medium', align: 'center', color: k ? 'ink' : 'negative'})));
    out.push(...quiet(x + w / 2, y + 228, 'Cancel', on * asks, {size: 12, align: 'center'}));
    out.push(...pulse(x + w - 51, y + h - 28, t, ASK - .15), ...pulse(x + w / 2, y + 161, t, DELETE - .15));
  });
  out.push(...say('So many sessions open?', 'The plugin shows a project’s sessions as cards.', during(t, .1, 2)));
  out.push(...say('See what each one is about', 'A summary, where it stands, and a tag.', during(t, 2.05, 4.7)));
  out.push(...say('Archive what is done', 'Its worktree can go with it.', seg(t, 4.75, 5)));
  return out;
};

const STEPS = [setup, migrate, sessions, branches, ignored, manySessions];

return (t, step) => visual.canvas(STEPS[step](t), {width: 800, height: 450});
