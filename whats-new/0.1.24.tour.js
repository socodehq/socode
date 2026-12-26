// SOCode 0.1.24's feature tour: one draw function per step of `tour.steps`
// in 0.1.24.md. Each returns the shapes of an 800×450 stage `t` seconds after
// the step opened. Images are served from updates.socode.dev/tour/0.1.24/
// (whats-new/README.md, "Feature tour").

// Each image's size in points (the pictures are 3x).
const IMAGES = {
  '1-main': [450, 300], '1-after': [450, 300], '1-ghost': [240, 180], '1-window': [330, 200],
  '2-events': [668, 208], '2-menu': [220, 133], '2-tables': [300, 134], '2-row': [668, 208],
  '3-grid': [668, 208], '3-menu': [190, 96], '3-formats': [150, 180], '3-json': [500, 202], '3-markdown': [500, 130],
  '4-diff': [480, 372], '4-one': [480, 372], '4-two': [480, 372], '4-three': [480, 372],
  '5-list': [360, 372], '5-actions': [360, 372], '5-copied': [340, 44],
};

const clamp = x => Math.max(0, Math.min(1, x));
// How far `t` is between `a` and `b`, 0–1.
const seg = (t, a, b) => clamp((t - a) / (b - a));
const ease = x => 1 - Math.pow(1 - x, 3);
const glide = x => x * x * (3 - 2 * x);
const mix = (a, b, x) => a + (b - a) * x;
// 1 between `a` and `b`, fading in and out over `f` seconds.
const during = (t, a, b, f = .3) => seg(t, a, a + f) * (1 - seg(t, b - f, b));

// An image placed at x, y, w wide; `box` maps a rectangle of the image's
// points onto the stage as [x, y, w, h].
const place = (name, x, y, w) => {
  const [pw, ph] = IMAGES[name];
  const s = w / pw;
  return {name, x, y, w, h: ph * s, s,
    box: (bx, by, bw, bh) => [x + bx * s, y + by * s, bw * s, bh * s]};
};
const draw = (layer, opacity, o = {}) => opacity <= 0 ? [] : [
  visual.image(layer.name, layer.x, layer.y + (o.dy ?? 0), layer.w, layer.h,
    {opacity, radius: o.radius ?? 14, frame: o.frame ?? true}),
];
// The image, rising into place as `x` goes 0 → 1.
const show = (layer, x, o = {}) => draw(layer, ease(x), {...o, dy: (o.rise ?? 16) * (1 - ease(x))});
const ring = ([x, y, w, h], on, color = 'accent', pad = 3) => on <= 0 ? [] : [
  visual.rect(x - pad, y - pad, w + 2 * pad, h + 2 * pad, {color, opacity: .1 * on, radius: 9}),
  visual.rect(x - pad, y - pad, w + 2 * pad, h + 2 * pad, {color, stroke: 1.5, opacity: on, radius: 9}),
];
// A tap at the middle of a box: a ring that grows and fades.
const pulse = ([x, y, w, h], t, start, color = 'accent') => {
  const p = seg(t, start, start + .6);
  if (p <= 0 || p >= 1) return [];
  const cx = x + w / 2, cy = y + h / 2;
  return [
    visual.circle(cx, cy, 5 + 20 * ease(p), {color, stroke: 2, opacity: 1 - p}),
    visual.circle(cx, cy, 6, {color, opacity: .7 * (1 - p)}),
  ];
};
const text = (x, y, value, on, o = {}) => on <= 0 ? [] : [
  visual.label(x, y + (o.rise ?? 8) * (1 - ease(on)), value,
    {size: o.size ?? 13, color: o.color ?? 'ink', weight: o.weight ?? 'regular', align: o.align ?? 'left',
      opacity: on, ...(o.background ? {background: o.background} : {})}),
];
// A heading with short lines under it.
const say = (x, y, title, lines, on) => [
  ...text(x, y, title, on, {size: 21, weight: 'bold'}),
  ...lines.flatMap((line, i) => text(x, y + 35 + i * 21, line, on, {size: 14, color: 'muted'})),
];
// Soft light behind a scene: stacked translucent circles that drift.
const glow = (cx, cy, r, color, t, o = 1) => [1, .82, .64, .46, .28].map(k =>
  visual.circle(cx + 10 * Math.sin(t * .6), cy + 8 * Math.cos(t * .5), r * k, {color, opacity: .026 * o}));
// Pictures of one place that follow each other: [name, second it appears].
const sequence = (frames, t, x, y, w) => frames.flatMap(([name, start], i) => {
  const on = seg(t, start, start + (i ? .3 : .5));
  const next = frames[i + 1];
  // Covered by the one after it.
  if (on <= 0 || (next && t >= next[1] + .3)) return [];
  return i ? draw(place(name, x, y, w), on) : show(place(name, x, y, w), on);
});
const dim = (x, y, w, h, on, amount = .62) => on <= 0 ? [] : [
  visual.rect(x, y, w, h, {color: 'surface', opacity: amount * on, radius: 14}),
];

const STEPS = [
  // 1. A terminal tab dragged out of the window into one of its own.
  t => {
    const out = [...glow(220, 230, 240, 'accent', t), ...glow(630, 240, 210, 'series3', t)];
    const main = place('1-main', 20, 104, 450), own = place('1-window', 484, 168, 296);
    out.push(...sequence([['1-main', 0], ['1-after', 4.0]], t, 20, 104, 450));
    out.push(...pulse(main.box(209, 6, 116, 26), t, 1.1));
    // The page under the pointer, from the tab to where the window opens.
    const drag = glide(seg(t, 1.6, 3.2));
    out.push(...draw(place('1-ghost', mix(230, 500, drag), mix(122, 172, drag), 240), .96 * during(t, 1.5, 4.1, .25), {frame: false, radius: 0}));
    out.push(...show(own, seg(t, 4.0, 4.4)));
    out.push(...ring(own.box(0, 0, 330, 200), during(t, 4.4, 5.8), 'series3', 0));
    out.push(...say(24, 28, 'Drag a tab out', ['Or pick Move to New Window from its menu.'], during(t, .3, 3.9)));
    out.push(...say(24, 28, 'It keeps running', ['The same shell, chat or page, on any display.'], during(t, 4.0, 6.6)));
    out.push(...say(24, 28, 'Close the window to bring it back', ['SOCode opens your windows again at the next start.'], seg(t, 6.7, 7.0)));
    return out;
  },

  // 2. From a cell to the row it means, in a table picked from a list.
  t => {
    const out = [...glow(210, 240, 240, 'accent', t), ...glow(620, 230, 230, 'positive', t)];
    const x = 66, y = 122, at = place('2-events', x, y, 668);
    out.push(...sequence([['2-events', 0], ['2-row', 6.0]], t, x, y, 668));
    out.push(...ring(at.box(294, 85, 110, 24), during(t, .6, 5.8), 'accent', 0));
    const menu = place('2-menu', 400, 236, 220), list = place('2-tables', 400, 236, 300);
    out.push(...show(menu, seg(t, 1.5, 1.75) * (1 - seg(t, 3.0, 3.2)), {rise: 6, radius: 10}));
    out.push(...pulse(menu.box(5, 5, 210, 28), t, 2.5));
    out.push(...show(list, seg(t, 3.2, 3.45) * (1 - seg(t, 5.7, 5.9)), {rise: 6, radius: 10}));
    out.push(...pulse(list.box(5, 44, 290, 28), t, 5.0));
    out.push(...ring(at.box(0, 61, 668, 24), during(t, 6.4, 8.2), 'positive', 0));
    out.push(...say(66, 32, 'Who is customer 2214?', ['Right-click any value.'], during(t, .3, 3.0)));
    out.push(...say(66, 32, 'Pick a table', ['Type to narrow the list. No foreign key needed.'], during(t, 3.1, 5.9)));
    out.push(...say(66, 32, 'There is the row', ['In a result tab of its own, next to your query.'], seg(t, 6.1, 6.4)));
    return out;
  },

  // 3. The selected rows on the clipboard, in the format picked.
  t => {
    const out = [...glow(210, 230, 240, 'series4', t), ...glow(620, 230, 230, 'accent', t)];
    const x = 66, y = 122, at = place('3-grid', x, y, 668);
    out.push(...show(at, seg(t, 0, .5)));
    out.push(...ring(at.box(0, 85, 668, 48), during(t, .6, 2.0), 'accent', 0));
    const open = seg(t, 1.5, 1.75) * (1 - seg(t, 4.2, 4.4)), menu = place('3-menu', 250, 232, 190);
    const formats = place('3-formats', 444, 232, 150);
    out.push(...show(menu, open, {rise: 6, radius: 10}));
    out.push(...show(formats, open * seg(t, 2.2, 2.4), {rise: 6, radius: 10}));
    out.push(...pulse(formats.box(5, 61, 140, 28), t, 3.7));
    out.push(...dim(x, y, 668, 208, seg(t, 4.3, 4.6), .7));
    out.push(...show(place('3-json', 150, 134, 500), during(t, 4.4, 7.2)));
    out.push(...show(place('3-markdown', 150, 164, 500), seg(t, 7.2, 7.6)));
    out.push(...say(66, 32, 'Copy row as', ['Select the rows, then pick a format.'], during(t, .3, 4.3)));
    out.push(...say(66, 32, 'JSON with real types', ['Numbers and booleans, not everything in quotes.'], during(t, 4.4, 7.1)));
    out.push(...say(66, 32, 'Or a Markdown table', ['CSV, TSV, SQL INSERT and UPDATE are there too.'], seg(t, 7.2, 7.5)));
    return out;
  },

  // 4. The find bar of a diff steps through every file.
  t => {
    const out = [...glow(250, 230, 240, 'series4', t), ...glow(660, 220, 190, 'accent', t)];
    const x = 24, y = 39, view = place('4-diff', x, y, 480);
    out.push(...sequence([['4-diff', 0], ['4-one', 1.6], ['4-two', 3.8], ['4-three', 5.8]], t, x, y, 480));
    out.push(...pulse(view.box(448, 6, 24, 24), t, 1.0));
    out.push(...ring(view.box(0, 143, 480, 20), during(t, 2.0, 3.7), 'series4', 0));
    out.push(...ring(view.box(0, 239, 480, 20), during(t, 4.1, 5.7), 'series4', 0));
    out.push(...ring(view.box(0, 302, 480, 53), during(t, 6.1, 8.0), 'series4', 0));
    out.push(...say(532, 150, 'Press ⌘F in a diff', ['Commits, stashes, pull', 'requests: every diff has', 'the find bar.'], during(t, .3, 3.7)));
    out.push(...say(532, 150, 'Return: the next one', ['Shift-Return goes back.'], during(t, 3.8, 5.7)));
    out.push(...say(532, 150, 'Folded files, too', ['A match inside one', 'opens it.'], seg(t, 5.9, 6.2)));
    return out;
  },

  // 5. The branch popup: the current branch on top, and its name to copy.
  t => {
    const out = [...glow(220, 230, 230, 'positive', t), ...glow(630, 220, 200, 'series3', t)];
    const x = 40, y = 39, list = place('5-list', x, y, 360);
    out.push(...sequence([['5-list', 0], ['5-actions', 3.4]], t, x, y, 360));
    out.push(...ring(list.box(6, 49, 348, 56), during(t, .8, 2.6), 'positive', 0));
    out.push(...pulse(list.box(332, 81, 20, 20), t, 2.8));
    out.push(...ring(list.box(6, 195, 348, 28), during(t, 3.9, 5.4), 'accent', 0));
    out.push(...pulse(list.box(20, 195, 110, 28), t, 4.8));
    out.push(...show(place('5-copied', 436, 270, 340), seg(t, 5.3, 5.6), {radius: 10}));
    out.push(...say(436, 150, 'You are here', ['The current branch leads the list,', 'with its full name.'], during(t, .4, 3.3)));
    out.push(...say(436, 150, 'Copy Branch Name', ['For a terminal, a ticket or a', 'pull request.'], seg(t, 3.5, 3.8)));
    return out;
  },
];

return (t, step) => visual.canvas(STEPS[step](t), {width: 800, height: 450});
