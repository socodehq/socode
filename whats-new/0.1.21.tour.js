// SOCode 0.1.21's feature tour: one draw function per step of `tour.steps`
// in 0.1.21.md. Each returns the shapes of an 800×450 stage `t` seconds after
// the step opened. Images are served from updates.socode.dev/tour/0.1.21/
// (whats-new/README.md, "Feature tour").

// Each image's size in points (the pictures are 3x).
const IMAGES = {
  '1-base': [668, 252], '1-added': [668, 252], '1-edited': [668, 252], '1-staged': [668, 252], '1-saved': [668, 252],
  '1-preview': [600, 260], '1-undo': [600, 242],
  '2-chat': [366, 372], '2-hover': [366, 372], '2-fork': [366, 372], '2-asked': [366, 372],
  '3-run': [500, 372], '3-wait': [500, 372], '3-read': [500, 372], '3-done': [500, 372],
  '4-empty': [640, 484], '4-found': [640, 484], '4-done': [640, 484],
  '5-workspace': [752, 402], '5-settings': [580, 326],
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
  // 1. The database grid: a row added, a cell changed, a row deleted, the
  // SQL before it runs, and the submit taken back.
  t => {
    const out = [...glow(210, 230, 240, 'positive', t), ...glow(620, 230, 230, 'accent', t)];
    const x = 66, y = 122, at = place('1-base', x, y, 668);
    out.push(...sequence([['1-base', 0], ['1-added', 1.5], ['1-edited', 3.1], ['1-staged', 4.3], ['1-saved', 8.6], ['1-base', 12.3]], t, x, y, 668));
    out.push(...pulse(at.box(8, 4, 22, 22), t, 1.1));
    out.push(...ring(at.box(0, 225, 668, 24), during(t, 1.6, 3.0), 'positive', 0));
    out.push(...ring(at.box(434, 105, 82, 24), during(t, 3.2, 4.2), 'warning', 0));
    out.push(...ring(at.box(0, 129, 668, 24), during(t, 4.4, 5.4), 'negative', 0));
    out.push(...ring(at.box(296, 4, 22, 22), during(t, 5.3, 6.0, .2), 'accent', 0));
    out.push(...pulse(at.box(296, 4, 22, 22), t, 5.6));
    const sheet = (name, from, to, button) => {
      const on = seg(t, from, from + .35) * (1 - seg(t, to, to + .25));
      const card = place(name, 100, 128, 600);
      out.push(...dim(x, y, 668, 252, on), ...show(card, on));
      out.push(...pulse(card.box(...button), t, to - .4));
    };
    sheet('1-preview', 6.0, 8.6, [518, 216, 64, 26]);
    out.push(...ring(at.box(638, 4, 22, 22), during(t, 9.4, 10.2, .2), 'accent', 0));
    out.push(...pulse(at.box(638, 4, 22, 22), t, 9.8));
    sheet('1-undo', 10.2, 12.3, [528, 198, 54, 26]);
    out.push(...say(66, 32, 'Add, change and delete rows', ['Nothing is written yet: changes wait on the grid.'], during(t, .3, 5.9)));
    out.push(...say(66, 32, 'Read the SQL first', ['One transaction: it saves everything or nothing.'], during(t, 6.0, 8.8)));
    out.push(...say(66, 32, 'Changed your mind?', ['Undo last submit puts the rows back.'], seg(t, 9.0, 9.3)));
    return out;
  },

  // 2. Forking: a click under a response opens a second chat.
  t => {
    const out = [...glow(200, 230, 220, 'accent', t), ...glow(600, 230, 220, 'series3', t)];
    const split = glide(seg(t, 2.6, 3.3));
    const x = mix(217, 24, split), y = 60;
    const chat = place('2-chat', x, y, 366), fork = chat.box(116, 173, 22, 22);
    out.push(...sequence([['2-chat', 0], ['2-hover', 1.3]], t, x, y, 366));
    out.push(...ring(fork, during(t, 1.3, 2.7, .2), 'accent', 1));
    out.push(...text(fork[0] + 32, fork[1] + 2, 'Fork from here', during(t, 1.5, 2.6, .2), {size: 13, weight: 'semibold', rise: 0}));
    out.push(...pulse(fork, t, 2.2));
    // What the fork takes along.
    out.push(...ring(chat.box(8, 44, 350, 122), during(t, 2.8, 4.6), 'series3', 0));
    const made = seg(t, 2.8, 3.4), asked = seg(t, 5.0, 5.4), right = place('2-fork', 410, y, 366);
    if (asked < 1) out.push(...show(right, made, {rise: 0}));
    out.push(...draw(place('2-asked', 410, y, 366), asked));
    out.push(...ring(right.box(8, 44, 350, 122), during(t, 3.4, 4.6), 'series3', 0));
    out.push(...text(28, 24, 'The original stays as it is', seg(t, 3.4, 3.8), {size: 17, weight: 'bold'}));
    out.push(...text(414, 24, 'The fork goes its own way', seg(t, 3.7, 4.1), {size: 17, weight: 'bold'}));
    return out;
  },

  // 3. A message in the middle of a turn, while a command runs.
  t => {
    const out = [...glow(250, 230, 240, 'series4', t), ...glow(660, 220, 190, 'accent', t)];
    const x = 24, y = 39, chat = place('3-run', x, y, 500);
    out.push(...sequence([['3-run', 0], ['3-wait', 2.4], ['3-read', 5.2], ['3-done', 7.2]], t, x, y, 500));
    out.push(...ring(chat.box(10, 151, 220, 24), during(t, .9, 2.3), 'series4', 0));
    out.push(...ring(chat.box(102, 181, 390, 88), during(t, 2.8, 5.0), 'accent', 0));
    out.push(...ring(chat.box(10, 151, 270, 24), during(t, 5.4, 6.9), 'series4', 0));
    out.push(...ring(chat.box(10, 288, 270, 24), during(t, 7.5, 9.3), 'positive', 0));
    out.push(...say(548, 150, 'A long command', ['The whole test suite runs.'], during(t, .5, 2.5)));
    out.push(...say(548, 150, 'Say it right away', ['Your message waits in the', 'chat. Take it back with', 'the pencil.'], during(t, 2.6, 5.2)));
    out.push(...say(548, 150, 'Claude reads it', ['The command goes on in the', 'background meanwhile.'], during(t, 5.3, 7.3)));
    out.push(...say(548, 150, 'And changes course', ['No waiting for the turn', 'to end.'], seg(t, 7.4, 7.7)));
    return out;
  },

  // 4. Replace in Files: search, preview, replace all.
  t => {
    const out = [...glow(240, 230, 250, 'accent', t), ...glow(660, 220, 190, 'series4', t)];
    const x = 24, y = 36, modal = place('4-empty', x, y, 500);
    out.push(...sequence([['4-empty', 0], ['4-found', 1.6], ['4-done', 7.3]], t, x, y, 500));
    out.push(...ring(modal.box(14, 50, 612, 76), during(t, .8, 2.4), 'accent', 1));
    out.push(...ring(modal.box(2, 176, 636, 132), during(t, 2.6, 4.0), 'accent', 0));
    out.push(...ring(modal.box(2, 312, 636, 124), during(t, 4.1, 5.4), 'series4', 0));
    out.push(...pulse(modal.box(460, 447, 88, 28), t, 5.5));
    const ask = seg(t, 5.8, 6.1) * (1 - seg(t, 7.1, 7.3));
    if (ask > 0) {
      out.push(...dim(x, y, 500, modal.h, ask));
      out.push(visual.rect(134, 172, 280, 104, {color: 'surface', opacity: ask, radius: 14}),
        visual.rect(134, 172, 280, 104, {color: 'faint', stroke: 1, opacity: ask, radius: 14}),
        visual.rect(304, 232, 92, 28, {color: 'accent', opacity: ask, radius: 7}));
      out.push(...text(152, 190, 'Replace 5 matches in 4 files?', ask, {size: 14, weight: 'semibold', rise: 0}));
      out.push(...text(350, 238, 'Replace', ask, {size: 13, weight: 'semibold', align: 'center', rise: 0}));
      out.push(...text(262, 238, 'Cancel', ask, {size: 13, color: 'muted', align: 'center', rise: 0}));
    }
    out.push(...pulse([304, 232, 92, 28], t, 6.7));
    out.push(...ring(modal.box(163, 448, 176, 26), during(t, 7.7, 9.4), 'positive', 0));
    out.push(...say(548, 150, 'Press ⌘⇧R', ['Type what to find and', 'what to put there.'], during(t, .4, 2.6)));
    out.push(...say(548, 150, 'See every match', ['In the project, or only in', 'the file you are editing.'], during(t, 2.6, 4.1)));
    out.push(...say(548, 150, 'Preview each one', ['Replace one line, or all', 'of them at once.'], during(t, 4.1, 5.8)));
    out.push(...say(548, 150, 'It asks first', ['Files with unsaved edits', 'are skipped.'], during(t, 5.9, 7.4)));
    out.push(...say(548, 150, 'Done', ['Five matches, four files.'], seg(t, 7.6, 7.9)));
    return out;
  },

  // 5. Settings over the workspace.
  t => {
    const out = [...glow(220, 210, 240, 'accent', t), ...glow(600, 220, 230, 'series3', t)];
    const back = place('5-workspace', 50, 16, 700);
    out.push(...show(back, seg(t, 0, .5)));
    const on = seg(t, 1.2, 1.55) * (1 - seg(t, 5.0, 5.3)), dialog = place('5-settings', 130, 48, 540);
    out.push(...dim(back.x, back.y, back.w, back.h, on, .55), ...show(dialog, on));
    out.push(...ring(dialog.box(164, 234, 400, 68), during(t, 2.6, 4.3), 'accent', 0));
    out.push(...pulse(dialog.box(549, 9, 20, 20), t, 4.6));
    const line = (value, a, b) => out.push(...text(400, 408, value, during(t, a, b), {size: 16, weight: 'semibold', align: 'center'}));
    line('Press ⌘, wherever you are', .3, 2.4);
    line('Prefer the old way? Choose Full window', 2.5, 4.5);
    out.push(...text(400, 408, 'Close it, and you are back where you were', seg(t, 5.2, 5.5), {size: 16, weight: 'semibold', align: 'center'}));
    return out;
  },
];

return (t, step) => visual.canvas(STEPS[step](t), {width: 800, height: 450});
