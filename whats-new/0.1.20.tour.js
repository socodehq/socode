// SOCode 0.1.20's feature tour: one draw function per step of `tour.steps`
// in 0.1.20.md. Each returns the shapes of an 800×450 stage `t` seconds after
// the step opened. Images are served from updates.socode.dev/tour/0.1.20/
// (whats-new/README.md, "Feature tour").

// Each image's size in points (the pictures are 3x).
const IMAGES = {
  '1-footer': [470, 20], '1-home': [412, 755], '1-review': [412, 884], '1-after': [412, 535], '1-stop': [404, 45],
  '2-disk': [412, 580], '2-after': [412, 571], '2-hover': [404, 45], '2-ask': [404, 45],
  '4-active': [600, 350], '4-claude': [600, 350],
  '4-branches': [360, 318], '4-actions': [360, 318], '4-setting': [360, 48],
  '5-web-empty': [420, 270], '5-web-filled': [420, 270], '5-web-done': [420, 270],
  '5-phone-empty': [196, 400], '5-phone-typed': [196, 400], '5-phone-done': [196, 400],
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
  ...text(x, y, title, on, {size: 25, weight: 'bold'}),
  ...lines.flatMap((line, i) => text(x, y + 40 + i * 21, line, on, {size: 14, color: 'muted'})),
];
// Soft light behind a scene: stacked translucent circles that drift.
const glow = (cx, cy, r, color, t, o = 1) => [1, .82, .64, .46, .28].map(k =>
  visual.circle(cx + 10 * Math.sin(t * .6), cy + 8 * Math.cos(t * .5), r * k, {color, opacity: .026 * o}));
const card = (x, y, w, h, on) => on <= 0 ? [] : [
  visual.rect(x, y + 10 * (1 - ease(on)), w, h, {color: 'surface', opacity: .75 * on, radius: 14}),
  visual.rect(x, y + 10 * (1 - ease(on)), w, h, {color: 'faint', stroke: 1, opacity: on, radius: 14}),
];

// The app's footer at the bottom of the stage, its Memory item ending at
// `right`, where the panel's edge is. Returns the item's box too.
const footer = (right, dy, on, open) => {
  const y = 408 + dy, bar = place('1-footer', right - 190 * 1.25, y + 8, 470 * 1.25);
  const item = bar.box(90, 0, 100, 20);
  return {item, shapes: on <= 0 || dy > 60 ? [] : [
    visual.rect(0, y, 800, 60, {color: 'surface', opacity: on}),
    visual.line(0, y, 800, y, {color: 'faint', width: 1, opacity: on}),
    ...(open > 0 ? [visual.rect(...item, {color: 'faint', opacity: .5 * open * on, radius: 12})] : []),
    ...draw(bar, on, {frame: false, radius: 0}),
  ]};
};
// Where the Memory panel sits when it opens above the footer.
const OPENED = 400 - 755;

const STEPS = [
  // 1. The Memory panel: its name, the footer item that opens it, the total,
  // each project's rows, then freeing some.
  t0 => {
    const t = t0 - 3.4;
    const out = [...glow(230, 200, 250, 'series4', t0), ...glow(620, 260, 220, 'accent', t0)];
    // The panel is taller than the stage, so the view moves down and back.
    const pan = glide(seg(t, 2.7, 3.5)) * (1 - glide(seg(t, 6.3, 7.0)));
    // It opens above the footer, then the view moves up to its top.
    const up = glide(seg(t0, 3.4, 4.2));
    const y = mix(OPENED, 24, up) - 240 * pan;
    // The name lands big, then shrinks back into the corner.
    const back = glide(seg(t0, 1.4, 2.1)), named = seg(t0, .1, .6);
    out.push(visual.label(mix(124, 478, back), mix(176, 40, back) + 14 * (1 - ease(named)), 'New Memory Panel',
      {size: mix(64, 15, back), weight: 'bold', opacity: named * mix(1, .45, back)}));
    const at = name => place(name, 28, y, 412);
    const home = at('1-home');
    const review = seg(t, 8.0, 8.25), after = seg(t, 9.6, 9.95);
    const bar = footer(440, 392 * up, seg(t0, 1.8, 2.2), seg(t0, 2.7, 2.9));
    out.push(...show(home, seg(t0, 2.7, 3.1), {rise: 26}));
    out.push(...bar.shapes);
    out.push(...ring(bar.item, during(t0, 2.1, 3.3, .2), 'accent', 2));
    out.push(...pulse(bar.item, t0, 2.5));
    out.push(...say(478, 148, 'Open it here', ['Memory, in the footer.'], during(t0, 2.1, 3.9)));
    // A row under the pointer trades its figure for its one action.
    const idle = home.box(4, 327, 404, 45);
    const hover = during(t, 4.9, 6.3, .2);
    if (hover > 0) out.push(...draw(place('1-stop', idle[0], idle[1], idle[2]), hover, {frame: false, radius: 8}));
    if (review > 0 && after < 1) out.push(...draw(at('1-review'), review));
    if (after > 0) {
      out.push(...draw(at('1-after'), after));
    }
    out.push(...ring(home.box(8, 46, 396, 98), during(t, .9, 2.7)));
    out.push(...ring(home.box(6, 206, 400, 256), during(t, 3.5, 4.9)));
    out.push(...pulse(home.box(350, 335, 46, 28), t, 5.3));
    out.push(...ring(home.box(14, 156, 384, 38), during(t, 6.9, 8.0)));
    out.push(...pulse(home.box(330, 162, 62, 26), t, 7.6));
    out.push(...pulse(home.box(302, 289, 88, 26), t, 9.1));
    const x = 478;
    out.push(...say(x, 148, 'Where memory goes', ['What SOCode uses, by kind,', 'beside the rest of your Mac.'], during(t, .8, 2.8)));
    out.push(...say(x, 148, 'Project by project', ['Every chat, terminal, page,', 'simulator and language server.'], during(t, 3.3, 5.0)));
    out.push(...say(x, 148, 'One click to stop', ['Stop, End, Sleep or Shut down,', 'right on the row.'], during(t, 5.0, 6.5)));
    out.push(...say(x, 148, 'Free what sits idle', ['SOCode finds what can go safely.', 'You review it first.'], during(t, 6.8, 9.6)));
    const done = seg(t, 9.9, 10.3);
    out.push(...text(x, 128, '2.3 GB back', done, {size: 36, weight: 'bold', color: 'positive'}));
    out.push(...text(x, 182, 'Chats, tabs and drafts stay.', seg(t, 10.1, 10.5), {size: 14, color: 'muted'}));
    return out;
  },

  // 2. Disk usage: its link in the Memory panel, what can be freed, and
  // freeing one folder.
  t0 => {
    const t = t0 - 2.1;
    const out = [...glow(580, 210, 250, 'positive', t0), ...glow(170, 240, 210, 'series3', t0)];
    const leave = seg(t0, 2.1, 2.5);
    if (leave < 1) {
      const memory = place('1-home', 360, OPENED, 412), link = memory.box(122, 721, 94, 28);
      const bar = footer(772, 0, seg(t0, 0, .4) * (1 - leave), 1);
      out.push(...draw(memory, ease(seg(t0, 0, .4)) * (1 - leave)), ...bar.shapes);
      out.push(...ring(link, during(t0, .8, 2.1, .2), 'accent', 1));
      out.push(...pulse(link, t0, 1.5));
      out.push(...say(38, 148, 'Disk usage', ['At the bottom of', 'the Memory panel.'], during(t0, .2, 2.3)));
    }
    const pan = glide(seg(t, 2.4, 3.2)) * (1 - glide(seg(t, 5.2, 5.9)));
    const y = 24 - 160 * pan;
    const panel = place('2-disk', 360, y, 412);
    const after = seg(t, 8.0, 8.4);
    if (after < 1) out.push(...show(panel, seg(t, 0, .6), {rise: 26}));
    const target = panel.box(4, 138, 404, 45);
    const hover = seg(t, 6.0, 6.2) * (1 - after), ask = seg(t, 6.7, 6.9) * (1 - after);
    if (hover > 0 && ask < 1) out.push(...draw(place('2-hover', target[0], target[1], target[2]), hover, {frame: false, radius: 8}));
    if (ask > 0) out.push(...draw(place('2-ask', target[0], target[1], target[2]), ask, {frame: false, radius: 8}));
    if (after > 0) out.push(...draw(place('2-after', 360, y, 412), after));
    out.push(...pulse(panel.box(342, 147, 54, 26), t, 6.4));
    out.push(...pulse(panel.box(344, 147, 54, 26), t, 7.5));
    // The groups, each beside its rows.
    const groups = [
      ['Build output', 'Rust target and node_modules', 'positive', [4, 108, 404, 165], 2.3],
      ['Merged worktrees', 'Only with nothing uncommitted', 'series3', [4, 279, 404, 120], 3.3],
      ["SOCode's own files", 'Sign-ins and passwords stay', 'accent', [4, 405, 404, 165], 4.3],
    ];
    const count = ease(seg(t, .4, 1.5));
    const big = during(t, .3, 2.4);
    out.push(...text(36, 130, (18 * count).toFixed(1) + ' GB', big, {size: 54, weight: 'bold'}));
    out.push(...text(38, 204, 'can be freed on this Mac', big, {size: 15, color: 'muted'}));
    const list = seg(t, 2.4, 2.7) * (1 - seg(t, 5.4, 5.7));
    groups.forEach(([title, detail, color, box, start], i) => {
      const on = list * seg(t, start, start + .3);
      const gy = 118 + i * 74;
      if (on > 0) out.push(visual.rect(38, gy + 4, 4, 40, {color, opacity: on, radius: 2}));
      out.push(...text(56, gy, title, on, {size: 19, weight: 'bold'}));
      out.push(...text(56, gy + 28, detail, on, {size: 13, color: 'muted'}));
      out.push(...ring(panel.box(...box), during(t, start, start + 1.0, .2), color, 1));
    });
    out.push(...say(38, 148, 'Clean it right there', ['It asks first, and says', 'how much you get back.'], during(t, 5.8, 8.1)));
    out.push(...text(36, 130, '9.6 GB freed', seg(t, 8.3, 8.7), {size: 42, weight: 'bold', color: 'positive'}));
    return out;
  },

  // 3. Speed: the same prompt, before and now, then the three measurements.
  t => {
    // The race runs in the middle, then moves up for the measurements.
    const low = 92 * (1 - glide(seg(t, 4.5, 5.0)));
    const out = [...glow(250, 130, 230, 'accent', t), ...glow(620, 300, 230, 'positive', t)];
    // Ten seconds of the old way pass in four.
    const clock = Math.min(10.3, Math.max(0, t - .7) * 2.575);
    const x = 132, w = 560, px = s => s / 10.3 * w;
    out.push(...text(36, 26 + low, 'Same prompt, new Claude chat', seg(t, 0, .4), {size: 20, weight: 'bold'}));
    const lane = (y, name, wait, total, color) => {
      const on = seg(t, .1, .5), now = Math.min(clock, total), done = clock >= total;
      const waited = Math.min(now, wait), right = now + 1.2 >= 10.3;
      out.push(...text(36, y + 9, name, on, {size: 15, weight: 'semibold', color: done ? 'ink' : 'muted'}));
      if (on > 0) out.push(visual.rect(x, y, w, 38, {color: 'faint', opacity: .35 * on, radius: 9}));
      if (waited > .03) out.push(visual.rect(x, y, px(waited), 38, {color, opacity: .38, radius: Math.min(9, px(waited) / 2)}));
      if (now > wait) out.push(visual.rect(x + px(wait) + 2, y, Math.max(1, px(now - wait) - 2), 38,
        {color, radius: Math.min(9, px(now - wait) / 2)}));
      out.push(...text(right ? 764 : x + px(now) + 12, y + 7, now.toFixed(1) + 's', on,
        {size: 17, weight: 'bold', align: right ? 'right' : 'left', color: done ? color : 'ink', rise: 0}));
    };
    lane(74 + low, 'Before', 7.2, 10.3, 'warning');
    lane(128 + low, 'Now', .25, 2.5, 'positive');
    out.push(...text(x + 12, 84 + low, 'waiting for Claude to get the prompt', seg(t, 2.0, 2.4), {size: 12.5, rise: 0}));
    out.push(...text(x + px(2.5) + 62, 138 + low, 'already done', seg(t, 1.8, 2.1), {size: 13, weight: 'semibold', color: 'positive', rise: 0}));
    // The three measurements.
    const tiles = [
      ['Whole reply', '10.3s', '2.5s', '4x faster', 'New Claude chat'],
      ['Claude gets your prompt', '7.2s', '0.25s', 'Almost at once', 'No wait for slow MCP servers'],
      ['Snapshot before a turn', '4.7–7.5s', '0.3s', 'Over 15x faster', 'Larger project, changed files only'],
    ];
    tiles.forEach(([title, before, now, note, why], i) => {
      const start = 4.9 + i * .55, on = seg(t, start, start + .4);
      const tx = 28 + i * 252, ty = 200;
      out.push(...card(tx, ty, 240, 206, on));
      out.push(...text(tx + 18, ty + 16, title, on, {size: 14, weight: 'semibold'}));
      out.push(...text(tx + 18, ty + 46, before, on, {size: 17, color: 'muted'}));
      const cut = seg(t, start + .4, start + .7);
      const bw = before.length * 8.4;
      if (cut > 0) out.push(visual.line(tx + 18, ty + 58, tx + 18 + bw * cut, ty + 58, {color: 'negative', width: 2}));
      out.push(...text(tx + 18, ty + 72, now, seg(t, start + .5, start + .9), {size: 44, weight: 'bold', color: 'positive'}));
      out.push(...text(tx + 18, ty + 134, note, seg(t, start + .8, start + 1.1), {size: 14, weight: 'semibold'}));
      out.push(...text(tx + 18, ty + 164, why, seg(t, start + .8, start + 1.1), {size: 12, color: 'muted'}));
    });
    out.push(...text(400, 418, 'Our first measurements. Your times depend on your project and MCP servers.', seg(t, 7.2, 7.6),
      {size: 12, color: 'muted', align: 'center'}));
    return out;
  },

  // 4. Two halves: Claude Code's own sessions, and the Branches popup.
  t => {
    const out = [...glow(200, 220, 220, 'series4', t), ...glow(610, 220, 220, 'accent', t)];
    const split = ease(seg(t, 0, .6));
    out.push(visual.line(420, 225 - 195 * split, 420, 225 + 195 * split, {color: 'faint', width: 1}));
    out.push(...text(24, 22, 'Claude Code sessions', seg(t, .1, .5), {size: 20, weight: 'bold'}));
    out.push(...text(24, 52, 'Started in a terminal or an editor', seg(t, .2, .6), {size: 13, color: 'muted'}));
    out.push(...text(440, 22, 'Branches popup', seg(t, .3, .7), {size: 20, weight: 'bold'}));
    out.push(...text(440, 52, 'A click can open the actions first', seg(t, .4, .8), {size: 13, color: 'muted'}));
    // Left: the third shelf, then resuming a session.
    const list = place('4-active', 20, 92, 386);
    const claude = place('4-claude', 20, 92, 386);
    const shelf = seg(t, 1.7, 2.0);
    if (shelf < 1) out.push(...show(list, seg(t, .3, .9)));
    out.push(...draw(claude, shelf));
    // The shelf's name moves with the count beside it.
    const tab = list.box(400, 60, 86, 24), first = list.box(8, 94, 584, 36);
    out.push(...ring(tab, during(t, 1.0, 1.9, .2), 'accent', 2));
    out.push(...pulse(tab, t, 1.4));
    out.push(...ring(first, seg(t, 2.8, 3.1), 'series4', 0));
    out.push(...pulse(first, t, 3.3, 'series4'));
    out.push(...text(24, 334, 'Pick one and carry on', seg(t, 3.7, 4.0), {size: 16, weight: 'semibold'}));
    out.push(...text(24, 360, 'It opens in a chat with its earlier turns.', seg(t, 3.8, 4.1), {size: 13, color: 'muted'}));
    out.push(...text(24, 384, 'Have an ID? Paste it above your recent prompts:', seg(t, 4.2, 4.5), {size: 13, color: 'muted'}));
    out.push(...text(24, 406, 'Claude Code, Codex and Antigravity.', seg(t, 4.2, 4.5), {size: 13, color: 'muted'}));
    // Right: the setting, a click on a branch, and its actions.
    const popup = place('4-branches', 440, 142, 336);
    const actions = place('4-actions', 440, 142, 336);
    const set = place('4-setting', 440, 84, 336);
    const open = seg(t, 6.3, 6.6);
    if (open < 1) out.push(...show(popup, seg(t, .5, 1.1)));
    out.push(...draw(actions, open));
    out.push(...show(set, seg(t, 4.6, 5.0), {rise: 8, radius: 12}));
    out.push(...ring(set.box(255, 10, 94, 28), during(t, 5.0, 5.8), 'accent', 1));
    const branch = popup.box(6, 225, 348, 28);
    out.push(...ring(branch, during(t, 5.6, 6.5, .2), 'accent', 0));
    out.push(...pulse(branch, t, 5.9));
    out.push(...ring(actions.box(6, 83, 348, 198), during(t, 6.9, 8.4), 'accent', 0));
    return out;
  },

  // 5. Batches: a whole flow in one call, in the browser and on a device.
  t => {
    const out = [...glow(220, 220, 240, 'accent', t), ...glow(620, 200, 220, 'series3', t)];
    // One scene: the flow's steps checked off inside a single call.
    const flow = (s, tool, color, steps, on, before) => {
      const x = 470, y = 84;
      out.push(...text(x, 28, tool, on * seg(s, .2, .5), {size: 24, weight: 'bold', color}));
      out.push(...card(x, y, 302, 226, on * seg(s, .3, .7)));
      out.push(...text(x + 18, y + 14, '1 call', on * seg(s, .5, .8), {size: 13, weight: 'semibold', color: 'surface', background: color}));
      steps.forEach(([name, detail], i) => {
        const start = 1.2 + i * .38, row = y + 52 + i * 33;
        const ran = seg(s, start, start + .2);
        const shown = on * seg(s, .5 + i * .06, .8 + i * .06);
        if (shown > 0) out.push(visual.circle(x + 26, row + 10, 8, {color: ran > 0 ? 'positive' : 'faint', opacity: shown}));
        if (ran > 0 && shown > 0) out.push(visual.polyline([[x + 22.5, row + 10], [x + 25, row + 12.8], [x + 29.8, row + 7]],
          {color: 'surface', width: 1.8, opacity: ran * shown}));
        out.push(...text(x + 46, row, name, shown, {size: 14, weight: 'semibold', color: ran > 0 ? 'ink' : 'muted', rise: 0}));
        out.push(...text(x + 124, row + 1, detail, shown, {size: 13, color: 'muted', rise: 0}));
      });
      // The same flow as it was: a call, and a turn of the agent, per step.
      const old = on * seg(s, 3.3, 3.6);
      out.push(...text(x, 330, 'Before', old, {size: 13, color: 'muted'}));
      steps.forEach((_, i) => {
        const o = on * seg(s, 3.4 + i * .08, 3.6 + i * .08);
        if (o > 0) out.push(visual.rect(x + 62 + i * 48, 332, 40, 14, {color: 'warning', opacity: .75 * o, radius: 4}));
      });
      out.push(...text(x, 356, 'Now', on * seg(s, 3.9, 4.2), {size: 13, weight: 'semibold'}));
      const one = on * seg(s, 3.9, 4.2);
      if (one > 0) out.push(visual.rect(x + 62, 358, 40, 14, {color: 'positive', opacity: one, radius: 4}));
      out.push(...text(x, 390, before, on * seg(s, 4.2, 4.5), {size: 14, weight: 'semibold'}));
    };
    const first = 1 - seg(t, 5.6, 5.9);
    if (first > 0) {
      const at = name => place(name, 24, 84, 420);
      const filled = seg(t, 1.25, 1.65), done = seg(t, 2.5, 2.85);
      if (done < 1) {
        out.push(...show(at('5-web-empty'), seg(t, 0, .5) * first, {radius: 12}));
        out.push(...draw(at('5-web-filled'), filled * first, {radius: 12}));
      }
      out.push(...draw(at('5-web-done'), done * first, {radius: 12}));
      out.push(...ring(at('5-web-empty').box(85, 94, 250, 40), during(t, 1.2, 1.6, .1)));
      out.push(...ring(at('5-web-empty').box(85, 144, 250, 40), during(t, 1.58, 1.98, .1)));
      out.push(...pulse(at('5-web-empty').box(85, 194, 250, 40), t, 1.96));
      out.push(...text(24, 28, 'In the browser', seg(t, 0, .4) * first, {size: 24, weight: 'bold'}));
      out.push(...text(24, 372, 'A form, a sign-in or a walk through pages', seg(t, .5, .9) * first, {size: 14, color: 'muted'}));
      flow(t, 'browser_batch', 'accent', [['fill', 'Email'], ['fill', 'Password'], ['click', 'Sign in'], ['wait', '/dashboard'],
        ['snapshot', 'What the page says']], first, 'Five steps, one turn of the agent');
    }
    const s = t - 5.9;
    if (s > 0) {
      const at = name => place(name, 136, 28, 196);
      const typed = seg(s, 1.6, 1.9), done = seg(s, 2.35, 2.65);
      const o = {frame: false, radius: 36};
      if (done < 1) {
        out.push(...show(at('5-phone-empty'), seg(s, 0, .5), o));
        out.push(...draw(at('5-phone-typed'), typed, o));
      }
      out.push(...draw(at('5-phone-done'), done, o));
      out.push(...pulse(at('5-phone-empty').box(22, 100, 152, 40), s, 1.2, 'series3'));
      out.push(...pulse(at('5-phone-empty').box(22, 322, 152, 40), s, 1.96, 'series3'));
      flow(s, 'emulator_batch', 'series3', [['tap_text', 'Name'], ['type', 'Evening swim'], ['tap_text', 'Save'], ['wait_for', 'Today'],
        ['gesture', 'Scroll the list']], 1, 'The same on iOS and Android');
    }
    return out;
  },
];

return (t, step) => visual.canvas(STEPS[step](t), {width: 800, height: 450});
