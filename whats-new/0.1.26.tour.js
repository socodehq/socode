// SOCode 0.1.26's feature tour: one draw function per step of `tour.steps`
// in 0.1.26.md. Each returns the shapes of an 800×450 stage `t` seconds after
// the step opened. Images are served from updates.socode.dev/tour/0.1.26/
// (whats-new/README.md, "Feature tour").

const clamp = x => Math.max(0, Math.min(1, x));
// How far `t` is between `a` and `b`, 0–1.
const seg = (t, a, b) => clamp((t - a) / (b - a));
const ease = x => 1 - Math.pow(1 - x, 3);
const glide = x => x * x * (3 - 2 * x);
// Past its end and back, for things that pop into place.
const spring = x => x <= 0 ? 0 : x >= 1 ? 1 : 1 + 2.4 * Math.pow(x - 1, 3) + 1.4 * Math.pow(x - 1, 2);
const mix = (a, b, x) => a + (b - a) * x;
// 1 between `a` and `b`, fading in and out over `f` seconds.
const during = (t, a, b, f = .3) => seg(t, a, a + f) * (1 - seg(t, b - f, b));

const picture = (name, x, y, w, h, opacity = 1, o = {}) => opacity <= 0 ? [] : [
  visual.image(name, x, y, w, h, {opacity, radius: o.radius ?? 14, frame: o.frame ?? true}),
];
// The same, scaled around its middle.
const scaled = (name, x, y, w, h, scale, opacity, o = {}) =>
  picture(name, x + w * (1 - scale) / 2, y + h * (1 - scale) / 2, w * scale, h * scale, opacity, o);
const ring = ([x, y, w, h], on, color = 'accent', pad = 3, radius = 9) => on <= 0 ? [] : [
  visual.rect(x - pad, y - pad, w + 2 * pad, h + 2 * pad, {color, opacity: .1 * on, radius}),
  visual.rect(x - pad, y - pad, w + 2 * pad, h + 2 * pad, {color, stroke: 1.5, opacity: on, radius}),
];
// A tap at x, y: a ring that grows and fades.
const pulse = (x, y, t, start, color = 'accent') => {
  const p = seg(t, start, start + .6);
  return p <= 0 || p >= 1 ? [] : [
    visual.circle(x, y, 6 + 24 * ease(p), {color, stroke: 2.5, opacity: 1 - p}),
    visual.circle(x, y, 7, {color, opacity: .8 * (1 - p)}),
  ];
};
const text = (x, y, value, on, o = {}) => on <= 0 ? [] : [
  visual.label(x, y + (o.rise ?? 8) * (1 - ease(on)), value,
    {size: o.size ?? 13, color: o.color ?? 'ink', weight: o.weight ?? 'regular', align: o.align ?? 'left',
      opacity: on, ...(o.background ? {background: o.background} : {})}),
];
// A heading with a short line under it.
const say = (x, y, title, line, on, align = 'left') => [
  ...text(x, y, title, on, {size: 21, weight: 'bold', align}),
  ...text(x, y + 33, line, on, {size: 14, color: 'muted', align}),
];
// Soft light behind a scene: stacked translucent circles that drift.
const glow = (cx, cy, r, color, t, o = 1) => [1, .82, .64, .46, .28].map(k =>
  visual.circle(cx + 10 * Math.sin(t * .6), cy + 8 * Math.cos(t * .5), r * k, {color, opacity: .026 * o}));
const shade = (on, amount = .6) => on <= 0 ? [] : [
  visual.rect(0, 0, 800, 450, {color: 'surface', opacity: amount * on}),
];

// The store fills the stage: a pixel of its shot is this many units.
const S = 800 / 2358;
const inStore = ([x, y, w, h]) => [x * S, y * S, w * S, h * S];

// The icons around the opening title: name, angle in turns, distance, size.
const ICONS = [
  ['sheet', .06, 335, 58], ['word', .135, 250, 50], ['pdf', .21, 186, 54], ['csv', .305, 196, 46],
  ['draw', .375, 250, 58], ['cat', .455, 340, 48], ['github', .555, 268, 54], ['one', .635, 236, 46],
  ['dracula', .72, 184, 54], ['nord', .8, 178, 48], ['tokyo', .885, 250, 54], ['guard', .96, 300, 46],
];
const SPARKS = Array.from({length: 40}, (_, i) => {
  const r = k => { const v = Math.sin((i + 1) * k) * 43758.5453; return v - Math.floor(v); };
  return {angle: (i + r(12.98) * .8) / 40 * 2 * Math.PI, reach: 190 + 260 * r(78.23), late: .18 * r(39.42),
    color: ['accent', 'series3', 'series4'][i % 3]};
});

const opening = t => {
  const out = [], bang = .55, gone = ease(seg(t, 2.7, 3.35));
  const cx = 400, cy = 214, life = 1 - gone;
  // Light gathers in the middle, then bursts.
  const gather = seg(t, 0, bang);
  if (t < bang) {
    out.push(...[70, 44, 22].map(r => visual.circle(cx, cy, r * (1.5 - gather), {color: 'accent', opacity: .22 * gather})));
    out.push(visual.circle(cx, cy, 5 * gather, {color: 'ink', opacity: gather}));
  }
  const flash = seg(t, bang, bang + .7);
  if (flash > 0) {
    out.push(...glow(cx - 90, cy, 300 * ease(flash), 'series3', t, 1.9 * life), ...glow(cx + 100, cy + 10, 290 * ease(flash), 'accent', t, 1.9 * life));
    if (flash < 1) out.push(...[1, .85, .7, .55, .4, .25].map(k => visual.circle(cx, cy, (40 + 560 * ease(flash)) * k, {color: 'ink', opacity: .07 * Math.pow(1 - flash, 2)})));
  }
  for (const [late, color, width] of [[0, 'accent', 4], [.12, 'series3', 3], [.26, 'series4', 2]]) {
    const p = seg(t, bang + late, bang + late + 1);
    if (p > 0 && p < 1) out.push(visual.circle(cx, cy, 20 + 470 * ease(p), {color, stroke: width * (1 - p) + .5, opacity: .8 * (1 - p)}));
  }
  for (const s of SPARKS) {
    const p = seg(t, bang + s.late, bang + s.late + .95);
    if (p <= 0 || p >= 1) continue;
    const far = 30 + s.reach * ease(p), near = Math.max(30, far - 60 * (1 - p));
    out.push(visual.line(cx + near * Math.cos(s.angle), cy + near * .8 * Math.sin(s.angle), cx + far * Math.cos(s.angle), cy + far * .8 * Math.sin(s.angle),
      {color: s.color, width: 2.2 * (1 - p) + .6, opacity: 1 - p}));
  }
  ICONS.forEach(([name, turn, distance, size], i) => {
    const p = seg(t, bang + .05 + i * .025, bang + .8 + i * .025);
    if (p <= 0 || life <= 0) return;
    const angle = turn * 2 * Math.PI + .05 * Math.sin(t * .7 + i), far = distance * spring(p) + 330 * gone;
    const s = size * (.3 + .7 * ease(p));
    out.push(...picture(`1-icon-${name}`, cx + far * Math.cos(angle) - s / 2, cy + 8 + far * .82 * Math.sin(angle) - s / 2 + 4 * Math.sin(t * 1.6 + i * 1.3), s, s,
      Math.min(1, p * 3) * life, {radius: s * .27, frame: false}));
  });
  return out;
};

const store = t => {
  const out = [], show = seg(t, 3.1, 3.7);
  if (show <= 0) return out;
  const zoom = 1 + .1 * (1 - ease(show));
  out.push(...scaled('1-store', 0, 0, 800, 1326 * S, zoom, ease(show), {radius: 0, frame: false}));
  out.push(...picture('1-title', ...inStore([268, 296, 332, 114]), t < 3.72 ? 0 : 1, {radius: 0, frame: false}));
  const card = (name, box, start, on = 1) => {
    const p = seg(t, start, start + .55), [x, y, w, h] = inStore(box);
    out.push(...scaled(name, x, y + 60 * (1 - ease(p)), w, h, .92 + .08 * ease(p), Math.min(1, p * 1.8) * on, {radius: 9, frame: false}));
  };
  card('1-card-a', [279, 731, 1114, 595], 3.75);
  card('1-card-b', [1422, 731, 743, 411], 3.95);
  card('1-card-b-on', [1422, 731, 743, 411], 3.95, seg(t, 8.2, 8.45));
  card('1-card-c', [1422, 1172, 743, 154], 4.15);
  const install = inStore([2014, 1047, 119, 54]), tap = [install[0] + install[2] / 2, install[1] + install[3] / 2];
  out.push(...ring(install, during(t, 5, 5.9), 'accent', 3, 8), ...pulse(...tap, t, 5.5));
  // The sheet that says what the plugin can reach.
  const open = seg(t, 5.9, 6.25) * (1 - seg(t, 7.85, 8.1));
  out.push(...shade(open, .62));
  const w = 440, h = 440 * 540 / 898, x = 180, y = 92, k = w / 898;
  out.push(...scaled('1-sheet', x, y, w, h, .93 + .07 * ease(open), open, {radius: 16}));
  out.push(...ring([x + 44 * k, y + 151 * k, 810 * k, 154 * k], during(t, 6.45, 7.3), 'positive', 2, 9));
  out.push(...pulse(x + 793 * k, y + 490 * k, t, 7.35));
  const done = seg(t, 8.35, 8.7), [bx, by, bw, bh] = inStore([1422, 731, 743, 411]);
  out.push(...ring([bx, by, bw, bh], done * (1 - .45 * seg(t, 9.6, 10.4)), 'positive', 2, 11));
  if (t > 8.35) out.push(...[0, .16].flatMap(late => {
    const p = seg(t, 8.35 + late, 9.15 + late);
    return p <= 0 || p >= 1 ? [] : [visual.rect(bx - 34 * p, by - 34 * p, bw + 68 * p, bh + 68 * p, {color: 'positive', stroke: 2 * (1 - p) + .4, opacity: .7 * (1 - p), radius: 11 + 24 * p})];
  }));
  return out;
};

// 1. The title bursts in, shrinks into the store's own, and a plugin is
// installed there.
const introduce = t => {
  const out = [...opening(t), ...store(t)];
  const bang = .55, land = glide(seg(t, 2.75, 3.3));
  const small = during(t, bang + .25, 2.95, .25);
  out.push(...text(400, 148, 'Introducing', small, {size: 22, color: 'muted', weight: 'medium', align: 'center', rise: 14}));
  if (t > bang && t < 3.72) {
    const size = mix(76 * (1.26 - .26 * ease(seg(t, bang, bang + .5))), 30.5, land);
    const on = seg(t, bang, bang + .12);
    // "Plugins" travels to the title's place; "SOCode" stays behind.
    // The store's own title takes over once it is there.
    const y = mix(214 - size * .56, 96.3, land);
    const part = seg(t, 2.7, 3);
    if (part <= 0) out.push(visual.label(400, y, 'SOCode Plugins', {size, weight: 'semibold', align: 'center', color: 'ink', opacity: on}));
    else {
      out.push(visual.label(409.3, y, 'SOCode', {size, weight: 'semibold', align: 'right', color: 'ink', opacity: on * (1 - part)}));
      out.push(visual.label(mix(423.8, 94.5, land), y, 'Plugins', {size, weight: 'semibold', align: 'left', color: 'ink', opacity: on}));
    }
  }
  return out;
};

// 2. Files that open in a tab of the window, one after the other.
const FILES = [
  ['sheet', 'budget.xlsx', 'Excel workbooks', 'Formulas, formats and sheets.', 'positive'],
  ['word', 'handbook.docx', 'Word documents', 'With tracked changes.', 'accent'],
  ['pdf', 'api.pdf', 'PDF files', 'Pages, contents and search.', 'negative'],
  ['csv', 'orders.csv', 'CSV tables', 'Edit a cell, find and filter.', 'series3'],
];
const files = t => {
  const each = 2.35, now = Math.min(3, Math.floor(t / each)), out = [];
  FILES.forEach((f, i) => out.push(...glow(i % 2 ? 610 : 220, 240, 270, f[4], t, i === now ? seg(t, i * each, i * each + .5) : i === now - 1 ? 1 - seg(t, now * each, now * each + .5) : 0)));
  const x = 50, y = 84, w = 700, bar = 40, rise = ease(seg(t, 0, .5)), top = y + 26 * (1 - rise);
  out.push(...FILES.flatMap(([, , title, line], i) => say(50, 20, title, line, i === 3 ? seg(t, i * each + .1, i * each + .35) : during(t, i * each + .1, (i + 1) * each + .05, .25))));
  out.push(visual.rect(x, top, w, 400, {color: 'surface', opacity: rise, radius: 14}));
  FILES.forEach(([name, file], i) => {
    const on = seg(t, i * each, i * each + .4);
    if (on <= 0) return;
    const covered = i < now && t > now * each + .45;
    // Each file slides over the one before it.
    if (!covered) out.push(...picture(`2-${name}`, x, top + bar, w, w * 9 / 16, ease(seg(on, 0, .5)) * rise, {radius: 0, frame: false}));
  });
  out.push(visual.rect(x, top, w, bar, {color: 'surface', opacity: rise, radius: 14}));
  FILES.forEach(([name, file], i) => {
    const on = seg(t, i * each - .1, i * each + .25) * rise;
    if (on <= 0) return;
    const tx = x + 10 + i * 168, active = i === now;
    if (active) out.push(visual.rect(tx, top + 6, 160, 28, {color: 'ink', opacity: .13 * on, radius: 8}));
    out.push(...picture(`1-icon-${name}`, tx + 8, top + 11, 18, 18, on, {radius: 5, frame: false}));
    out.push(visual.label(tx + 34, top + 12, file, {size: 12.5, weight: active ? 'semibold' : 'regular', color: active ? 'ink' : 'muted', opacity: on}));
  });
  out.push(visual.rect(x, top, w, 400, {color: 'ink', stroke: 1, opacity: .14 * rise, radius: 14}));
  // The cell being edited in the table: the shot's own, in stage units.
  const k = w / 896, cell = [x + 322 * k, y + bar + 317 * k, 108 * k, 24 * k];
  const edit = seg(t, 3 * each + .8, 3 * each + 1.1);
  out.push(...pulse(cell[0] + cell[2] / 2, cell[1] + cell[3] / 2, t, 3 * each + .55, 'series3'), ...ring(cell, edit, 'series3', 3, 6));
  return out;
};

// 3. The same window, dressed in one theme after the other.
const THEMES = [
  ['github', 'GitHub', 'github', 'accent'], ['catppuccin', 'Catppuccin', 'cat', 'series3'], ['rose', 'Rosé Pine', null, 'negative'],
  ['one', 'One Dark', 'one', 'series4'], ['light', 'GitHub Light', 'github', 'accent'],
];
const themes = t => {
  const each = 1.75, now = Math.min(4, Math.floor(t / each)), out = [];
  THEMES.forEach(([, , , color], i) => {
    const on = i === now ? seg(t, i * each, i * each + .6) : i === now - 1 ? 1 - seg(t, now * each, now * each + .6) : 0;
    if (on > 0) out.push(...glow(150, 120, 330, color, t, 1.8 * on), ...glow(660, 350, 330, color, t, 1.8 * on));
  });
  // Themes already shown stay behind as a deck.
  for (let i = Math.max(0, now - 3); i <= now; i++) {
    const p = seg(t, i * each, i * each + .7), depth = ease(seg(t, (i + 1) * each, (i + 1) * each + .7)) + Math.max(0, now - i - 1) * (now > i ? 1 : 0);
    const back = i === now ? 0 : now - i - 1 + ease(seg(t, now * each, now * each + .7));
    const w = 640 * (1 - .06 * back), h = w * 9 / 16;
    const x = 400 - w / 2 + (i ? 520 * (1 - ease(p)) : 0), y = 74 - 13 * back + (i ? 0 : 26 * (1 - ease(p)));
    out.push(...picture(`3-${THEMES[i][0]}`, x, y, w, h, Math.min(1, p * (i ? 7 : 2)) * clamp(3 - back), {radius: 12}));
    if (back > 0 && depth > 0) out.push(visual.rect(x, y, w, h, {color: 'surface', opacity: Math.min(.55, .26 * back) * clamp(3 - back), radius: 12}));
  }
  THEMES.forEach(([, name], i) => {
    const on = i === 4 ? seg(t, i * each + .2, i * each + .45) : during(t, i * each + .2, (i + 1) * each + .1, .2);
    out.push(...text(400, 394, name, on, {size: 15, weight: 'semibold', align: 'center', background: 'ink', color: 'surface', rise: 10}));
  });
  return out;
};

// 4. What a plugin asks for, then the switch for one project.
const control = t => {
  const out = [...glow(230, 230, 270, 'series4', t), ...glow(640, 220, 230, 'accent', t)];
  const k = 420 / 899, first = 1 - seg(t, 5.5, 5.9), p = seg(t, 0, .5);
  const x = 30, y = 19 + 24 * (1 - ease(p)) - 30 * (1 - first);
  out.push(...picture('4-sheet', x, y, 420, 879 * k, ease(p) * first, {radius: 16}));
  const line = (from, tall, start, end, color) => out.push(...ring([x + 40 * k, y + from * k, 818 * k, tall * k], during(t, start, end, .2) * first, color, 2, 8));
  line(152, 156, .8, 1.7, 'series4');
  [330, 446, 559, 674].forEach((from, i) => line(from, 86, 1.7 + i * .55, 2.35 + i * .55, i === 3 ? 'accent' : 'series4'));
  out.push(...pulse(x + 794 * k, y + 826 * k, t, 4.7));
  out.push(...say(486, 96, 'Every access, listed', 'And why the plugin wants it.', during(t, .4, 4.4)));
  out.push(...text(486, 172, 'Orange can change something.', during(t, 1.7, 4.4), {size: 14, color: 'warning', weight: 'medium'}));
  out.push(...text(486, 196, 'Blue stays its own.', during(t, 3.2, 4.4), {size: 14, color: 'accent', weight: 'medium'}));
  out.push(...say(486, 96, 'You decide', 'Nothing runs before you say so.', during(t, 4.45, 5.8)));
  const q = seg(t, 5.8, 6.3), off = seg(t, 7.6, 7.75), s = 740 / 1346, ry = 184 + 26 * (1 - ease(q)), h = 237 * s;
  out.push(...picture('4-on', 30, ry, 740, h, ease(q) * (off < 1 ? 1 : 0), {radius: 11}), ...picture('4-off', 30, ry, 740, h, off, {radius: 11}));
  out.push(...pulse(30 + 1282 * s, ry + 187 * s, t, 7.2), ...ring([30 + 124 * s, ry + 145 * s, 540 * s, 76 * s], seg(t, 7.9, 8.2), 'accent', 3, 8));
  out.push(...say(400, 82, 'Off in one project', 'It keeps working in all the others.', seg(t, 6.1, 6.4), 'center'));
  return out;
};

// 5. A plugin asked for in a chat, allowed, and open beside it.
const make = t => {
  const out = [...glow(220, 230, 270, 'series3', t), ...glow(640, 230, 250, 'accent', t)];
  const aside = glide(seg(t, 6.5, 7.1)), dim = seg(t, 3.7, 4) * (1 - seg(t, 6.2, 6.5));
  // The chat, in the middle until the panel needs the room.
  const w = mix(610, 440, aside), k = w / 1454, x = mix(95, 48, aside), top = mix(134, 128, aside);
  const card = ease(seg(t, 0, .4));
  out.push(...picture('5-card', x - 24, top - 22 + 20 * (1 - card), w + 48, (w + 48) * 296 / 488, card, {radius: 14}));
  const asked = seg(t, .3, .7), aw = 912 * k * 1.04, ah = 66 * k * 1.04;
  out.push(...scaled('5-ask', x + w - aw, top + 14 * (1 - ease(asked)), aw, ah, .94 + .06 * ease(asked), ease(asked), {radius: ah / 2, frame: false}));
  // Three dots while the agent works.
  const busy = during(t, .9, 1.9, .2);
  if (busy > 0) [0, 1, 2].forEach(i => out.push(visual.circle(x + 14 + i * 14, top + 70, 3.6, {color: 'series3', opacity: busy * (.35 + .65 * Math.max(0, Math.sin(t * 7 - i * .9)))})));
  const answer = seg(t, 1.8, 2.3);
  out.push(...picture('5-chat', x, top + 48 + 16 * (1 - ease(answer)), w, 345 * k, ease(answer), {radius: 0, frame: false}));
  out.push(...say(400, 34, 'Ask for the plugin you miss', 'In any chat, in your own words.', during(t, .1, 3.7), 'center'));
  out.push(...shade(dim, .72));
  const open = seg(t, 3.85, 4.2) * (1 - seg(t, 6.1, 6.35)), r = 440 / 898;
  out.push(...scaled('5-review', 180, 42, 440, 748 * r, .93 + .07 * ease(open), open, {radius: 16}));
  out.push(...ring([180 + 34 * r, 42 + 305 * r, 830 * r, 192 * r], during(t, 4.5, 5.5), 'warning', 2, 9), ...pulse(180 + 730 * r, 42 + 694 * r, t, 5.6));
  const panel = seg(t, 6.7, 7.3), pw = 240, ph = 240 * 598 / 514;
  out.push(...picture('5-panel', 534 + 90 * (1 - ease(panel)), 106, pw, ph, ease(panel), {radius: 12}));
  out.push(...[0, .18].flatMap(late => {
    const p = seg(t, 7.2 + late, 8 + late);
    return p <= 0 || p >= 1 ? [] : [visual.rect(534 - 30 * p, 106 - 30 * p, pw + 60 * p, ph + 60 * p, {color: 'accent', stroke: 2 * (1 - p) + .4, opacity: .7 * (1 - p), radius: 12 + 24 * p})];
  }));
  out.push(...say(400, 34, 'It opens beside your chat', 'Keep it, or share it with everyone.', seg(t, 6.9, 7.2), 'center'));
  return out;
};

// 6. The store and the docs on the web, side by side.
const web = t => {
  const out = [...glow(210, 230, 280, 'series3', t), ...glow(600, 230, 280, 'accent', t)];
  const w = 360, h = w * 2302 / 1300, scroll = glide(seg(t, 1.8, 7));
  const page = (name, x, late, reach) => {
    const p = seg(t, late, late + .7);
    out.push(...picture(name, x, 92 + 120 * (1 - ease(p)) - reach * scroll, w, h, Math.min(1, p * 1.6), {radius: 12}));
  };
  page('6-plugins', 30, .2, 262);
  page('6-docs', 410, .4, 236);
  // The heading leaves as the pages move up under it.
  out.push(...say(400, 24, 'Also on the web', 'Share a plugin, or read how it is made.', during(t, .1, 2.3), 'center'));
  const tag = (x, value, start) => out.push(...text(x, 402, value, seg(t, start, start + .3), {size: 15, weight: 'semibold', align: 'center', background: 'ink', color: 'surface', rise: 14}));
  tag(210, 'socode.dev/plugins', .9);
  tag(590, 'socode.dev/docs', 1.1);
  return out;
};

const STEPS = [introduce, files, themes, control, make, web];

return (t, step) => visual.canvas(STEPS[step](t), {width: 800, height: 450});
