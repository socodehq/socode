// SOCode 0.1.16's feature tour: the Mobile Emulator, one draw function per
// step of `tour.steps` in 0.1.16.md. Each returns the shapes of an 800×450
// stage `t` seconds after the step opened. Images are served from
// updates.socode.dev/tour/0.1.16/ (whats-new/README.md, "Feature tour").

// Each image's size in pixels (2x captures of the app).
const IMAGES = {
  '1-hero': [2880, 1692],
  '2-picker': [674, 503], '2-ios': [690, 1430], '2-android': [690, 1430],
  '3-phone-before': [690, 1400], '3-phone-after': [690, 1400],
  '3-chat-tools': [1360, 640], '3-chat-done': [1360, 190],
  '4-input': [470, 975], '4-rec': [642, 60], '4-camera': [282, 104],
  '4-menu': [392, 594], '4-a11y': [306, 470], '4-logs': [2791, 388],
};

const clamp = x => Math.max(0, Math.min(1, x));
// How far `t` is between `a` and `b`, 0–1.
const seg = (t, a, b) => clamp((t - a) / (b - a));
const ease = x => 1 - Math.pow(1 - x, 3);
const mix = (a, b, x) => a + (b - a) * x;

// An image placed at x, y, w wide (or h high with `byHeight`); `box` maps a
// rectangle of the image's pixels onto the stage as [x, y, w, h].
const place = (name, x, y, w) => {
  const [pw, ph] = IMAGES[name];
  const s = w / pw;
  return {name, x, y, w, h: ph * s,
    box: (x1, y1, x2, y2) => [x + x1 * s, y + y1 * s, (x2 - x1) * s, (y2 - y1) * s],
    at: (px, py) => [x + px * s, y + py * s]};
};
const placeH = (name, x, y, h) => place(name, x, y, h * IMAGES[name][0] / IMAGES[name][1]);
// The image `layer`, rising into place as `x` goes 0 → 1.
const show = (layer, x, o = {}) => x <= 0 ? [] : [
  visual.image(layer.name, layer.x, layer.y + (o.rise ?? 12) * (1 - ease(x)), layer.w, layer.h,
    {opacity: ease(x) * (o.opacity ?? 1), radius: o.radius ?? 10, frame: o.frame ?? true}),
];
// A highlight ring around a box.
const ring = ([x, y, w, h], x01, color = 'accent', pad = 4) => x01 <= 0 ? [] : [
  visual.rect(x - pad, y - pad, w + 2 * pad, h + 2 * pad, {color, opacity: .14 * x01, radius: 8 + pad / 2}),
  visual.rect(x - pad, y - pad, w + 2 * pad, h + 2 * pad, {color, stroke: 2, opacity: x01, radius: 8 + pad / 2}),
];
// A ring that grows and fades from (cx, cy), starting at `start`: a tap.
const pulse = (cx, cy, t, start, color = 'accent') => {
  const p = seg(t, start, start + .7);
  if (p <= 0 || p >= 1) return [];
  return [
    visual.circle(cx, cy, 5 + 22 * ease(p), {color, stroke: 2, opacity: 1 - p}),
    visual.circle(cx, cy, 7, {color, opacity: .7 * (1 - p)}),
  ];
};
// A short note on a pill.
const callout = (x, y, text, x01, o = {}) => x01 <= 0 ? [] : [
  visual.label(x, y + 6 * (1 - x01), text, {background: 'accent', color: 'surface', size: 12,
    weight: 'semibold', opacity: x01, ...o}),
];
// Soft light behind a scene: stacked translucent circles that drift.
const glow = (cx, cy, r, color, t, o = 1) => [1, .86, .72, .58, .44, .3].map((k, i) =>
  visual.circle(cx + 10 * Math.sin(t * .6), cy + 8 * Math.cos(t * .5), r * k,
    {color, opacity: .026 * o}));
// A card behind a feature.
const card = (x, y, w, h, x01) => x01 <= 0 ? [] : [
  visual.rect(x, y + 8 * (1 - ease(x01)), w, h, {color: 'faint', opacity: .55 * x01, radius: 12}),
  visual.rect(x, y + 8 * (1 - ease(x01)), w, h, {color: 'faint', stroke: 1, opacity: x01, radius: 12}),
];

const STEPS = [
  // 1. Mobile Emulator is here.
  t => {
    const out = [
      ...glow(250, 210, 230, 'series1', t, seg(t, 0, .8)),
      ...glow(580, 250, 250, 'accent', t, seg(t, 0, .8)),
      ...glow(420, 110, 170, 'series3', t, seg(t, .2, 1)),
    ];
    // The headline lands big, then moves up to make room for the app.
    const up = ease(seg(t, 2.4, 3.2));
    const intro = ease(seg(t, .35, 1.0));
    out.push(...callout(400, mix(108, -40, up) + 10 * (1 - intro), 'NEW IN SOCODE 0.1.16',
      seg(t, .15, .6) * (1 - seg(t, 2.3, 2.7)), {align: 'center', size: 11, weight: 'bold'}));
    if (intro > 0) out.push(visual.label(400, mix(140, 12, up) + 14 * (1 - intro), 'Mobile Emulator',
      {align: 'center', size: mix(76, 30, up), weight: 'bold', opacity: intro}));
    const sub = seg(t, 1.0, 1.5) * (1 - seg(t, 2.2, 2.6));
    if (sub > 0) out.push(visual.label(400, 246 + 6 * (1 - sub), 'iOS and Android, live beside your code',
      {align: 'center', size: 20, color: 'muted', opacity: sub}));
    const chips = ['iPhone', 'iPad', 'Android', 'Agents'];
    chips.forEach((name, i) => {
      const on = seg(t, 1.4 + i * .15, 1.7 + i * .15) * (1 - seg(t, 2.2, 2.6));
      out.push(...callout(232 + i * 98, 296, name, on,
        {background: i === 3 ? 'accent' : 'faint', color: i === 3 ? 'surface' : 'ink', size: 13}));
    });
    // The app, with a live iPhone beside the code.
    const hero = place('1-hero', 110, 58, 580);
    out.push(...show(hero, seg(t, 2.8, 3.5), {rise: 30, radius: 12}));
    const phone = hero.box(443, 177, 1125, 1600);
    const code = hero.box(1490, 75, 2860, 1600);
    out.push(...ring(phone, seg(t, 4.0, 4.3) * (1 - seg(t, 6.6, 6.9))));
    out.push(...callout(phone[0] - 6, phone[1] + phone[3] + 14, 'A live device, not a picture',
      seg(t, 4.1, 4.4) * (1 - seg(t, 6.6, 6.9))));
    const [bx, by] = hero.at(786, 1473);
    out.push(...pulse(bx, by, t, 4.7));
    out.push(...pulse(bx, by, t, 5.5));
    out.push(...ring(code, seg(t, 5.4, 5.7) * (1 - seg(t, 6.6, 6.9)), 'series3'));
    out.push(...callout(code[0] + code[2] + 6, code[1] + 14, 'Your code, right next to it',
      seg(t, 5.5, 5.8) * (1 - seg(t, 6.6, 6.9)), {align: 'right', background: 'series3'}));
    out.push(...callout(400, 412, 'Open it with  ⌘⌥⇧E', seg(t, 6.8, 7.2),
      {align: 'center', background: 'faint', color: 'ink', size: 14}));
    return out;
  },

  // 2. Any device: iOS Simulators, Android emulators and a cabled iPhone.
  t => {
    const out = [
      ...glow(400, 220, 260, 'accent', t),
      ...glow(180, 260, 160, 'positive', t, seg(t, 2.8, 3.4)),
      ...glow(620, 260, 160, 'series3', t, seg(t, 3.6, 4.2)),
    ];
    // The picker: every device on this Mac, grouped.
    const pick = place('2-picker', 250, 96, 300);
    const away = seg(t, 2.6, 3.0);
    const pickerOn = seg(t, 0, .6) * (1 - away);
    out.push(...show(pick, pickerOn, {radius: 12}));
    out.push(...callout(400, 50, 'Every simulator and emulator on your Mac', pickerOn,
      {align: 'center', background: 'faint', color: 'ink', size: 13}));
    const row = pick.box(20, 105, 660, 165);
    out.push(...ring(row, seg(t, 1.0, 1.3) * (1 - away), 'positive'));
    out.push(...pulse(row[0] + row[2] * .3, row[1] + row[3] / 2, t, 1.3, 'positive'));
    out.push(...callout(400, pick.y + pick.h + 18, 'Pick one: it boots and streams into a tab',
      seg(t, 1.5, 1.8) * (1 - away), {align: 'center'}));
    // Three devices, one tab.
    const android = placeH('2-android', 118, 62, 290);
    const ios = placeH('2-ios', 324, 40, 324);
    const yours = placeH('2-ios', 540, 62, 290);
    const a = seg(t, 3.0, 3.6), i = seg(t, 3.4, 4.0), y = seg(t, 3.8, 4.4);
    out.push(...show(android, a, {rise: 30, frame: false, radius: 24}));
    out.push(...show(ios, i, {rise: 30, frame: false, radius: 26}));
    out.push(...show(yours, y, {rise: 30, frame: false, radius: 24, opacity: .92}));
    const label = (layer, text, x01, color) => callout(layer.x + layer.w / 2, 376, text, x01,
      {align: 'center', background: color, color: 'surface', size: 13});
    out.push(...label(android, 'Android Emulator', seg(t, 3.6, 3.9), 'positive'));
    out.push(...label(ios, 'iOS Simulator', seg(t, 4.0, 4.3), 'accent'));
    out.push(...label(yours, 'Your iPhone', seg(t, 4.4, 4.7), 'series3'));
    // Over a cable, to watch it.
    out.push(...callout(yours.x + yours.w / 2, yours.y + yours.h - 64, 'USB · view only', seg(t, 4.9, 5.2),
      {align: 'center', background: 'series3', color: 'surface', size: 11}));
    out.push(...callout(400, 414, 'Phones and tablets, side by side with your code', seg(t, 5.8, 6.2),
      {align: 'center', background: 'faint', color: 'ink', size: 13}));
    return out;
  },

  // 3. An agent drives the device through socode_emulator: MCP, big, then
  // the agent at work while MCP stays in the corner.
  t0 => {
    const out = [...glow(150, 230, 200, 'accent', t0), ...glow(560, 200, 230, 'series2', t0, .6)];
    // MCP lands in the middle, then shrinks into a badge in the corner.
    const fly = ease(seg(t0, 1.5, 2.1));
    const big = ease(seg(t0, .1, .6));
    out.push(...glow(400, 170, 220, 'accent', t0, 1.6 * (1 - fly)));
    if (big > 0 && fly < 1) out.push(visual.label(mix(400, 728, fly), mix(96, 10, fly) + 16 * (1 - big), 'MCP',
      {align: 'center', size: mix(96, 28, fly), weight: 'bold', color: 'accent', opacity: big * (1 - fly)}));
    const sub = seg(t0, .5, .9) * (1 - seg(t0, 1.3, 1.6));
    if (sub > 0) out.push(visual.label(400, 222 + 6 * (1 - sub), 'socode_emulator  ·  22 tools  ·  full control',
      {align: 'center', size: 18, color: 'muted', weight: 'medium', opacity: sub}));
    out.push(...callout(400, 270, 'Your agent drives the device', seg(t0, .8, 1.1) * (1 - seg(t0, 1.3, 1.6)),
      {align: 'center', size: 14}));
    out.push(...callout(768, 6, 'MCP', seg(t0, 1.95, 2.2), {align: 'right', size: 28, weight: 'bold'}));
    // The scene, after the intro.
    const t = t0 - 1.8;
    if (t <= 0) return out;
    const before = placeH('3-phone-before', 46, 34, 388);
    const after = placeH('3-phone-after', 46, 34, 388);
    const swap = seg(t, 5.3, 5.8);
    out.push(...show(before, seg(t, 0, .6) * (1 - swap), {frame: false, radius: 26}));
    if (swap > 0) out.push(visual.image(after.name, after.x, after.y, after.w, after.h,
      {opacity: swap, radius: 26}));
    // You ask.
    out.push(...callout(282, 26, 'Log "Evening Swim" and check it is at the top of Today', seg(t, .3, .7),
      {background: 'faint', color: 'ink', size: 13, weight: 'medium'}));
    out.push(...callout(before.x + before.w / 2, 8, 'Agent · driving this device', seg(t, 1.0, 1.4),
      {align: 'center', background: 'warning', size: 11}));
    // The agent's tool calls, one after another, and what they do.
    const tools = place('3-chat-tools', 282, 64, 486);
    out.push(...show(tools, seg(t, 1.0, 1.6), {rise: 16, frame: false}));
    const rows = [196, 245, 295, 346, 395, 445];
    const [bx, by] = before.at(345, 1265);
    const field = before.at(345, 620), save = before.at(345, 760);
    rows.forEach((y, k) => {
      const start = 1.8 + k * .55;
      out.push(...ring(tools.box(66, y - 18, 660, y + 18), seg(t, start, start + .15) * (1 - seg(t, start + .5, start + .6)), 'accent', 2));
    });
    out.push(...pulse(bx, by, t, 1.8));
    if (t > 2.35 && t < 2.6 || t > 4.0 && t < 4.25) out.push(visual.rect(before.x + 6, before.y + 6,
      before.w - 12, before.h - 12, {color: 'ink', opacity: .12, radius: 24}));
    out.push(...pulse(field[0], field[1], t, 2.9));
    const typed = seg(t, 3.45, 3.95) * (1 - swap);
    if (typed > 0) out.push(visual.label(field[0], field[1] - 10,
      'Evening Swim'.slice(0, Math.ceil(12 * typed)) + '|',
      {align: 'center', background: 'accent', color: 'surface', size: 13, weight: 'semibold', opacity: Math.min(1, typed * 3)}));
    out.push(...pulse(save[0], save[1], t, 4.55));
    // Done, and checked.
    const row = after.box(70, 844, 620, 950);
    out.push(...ring(row, seg(t, 5.8, 6.1), 'positive'));
    const done = place('3-chat-done', 282, 306, 486);
    out.push(...show(done, seg(t, 6.0, 6.5), {rise: 10, frame: false}));
    out.push(...callout(done.x + done.w, done.y - 10, 'Checks its own work', seg(t, 6.4, 6.7),
      {align: 'right', background: 'positive'}));
    let chipX = 282;
    ['tap', 'swipe', 'type', 'screenshot', 'a11y tree', 'install', 'launch', 'logs'].forEach((w, k) => {
      const on = seg(t, 7.0 + k * .12, 7.3 + k * .12);
      out.push(...callout(chipX, 418, w, on, {background: 'faint', color: 'ink', size: 11}));
      chipX += w.length * 6.4 + 22;
    });
    out.push(...callout(768, 380, '22 tools over MCP', seg(t, 7.9, 8.2),
      {align: 'right', size: 20, weight: 'bold'}));
    return out;
  },

  // 4. Recording, logs, input, accessibility and the camera.
  t => {
    const out = [...glow(300, 160, 220, 'series1', t, .7), ...glow(640, 200, 200, 'accent', t, .7)];
    // Input, straight into the device.
    const phone = placeH('4-input', 28, 22, 270);
    out.push(...show(phone, seg(t, 0, .5), {frame: false, radius: 22}));
    const fieldAt = phone.at(235, 280);
    out.push(...pulse(fieldAt[0], fieldAt[1], t, .9));
    out.push(...callout(phone.x + phone.w / 2, 238, 'Click, type, paste', seg(t, 1.0, 1.3),
      {align: 'center', size: 11}));
    // Cards.
    const cx = 172, cw = 344;
    out.push(...card(cx, 22, cw, 92, seg(t, .3, .7)));
    out.push(...card(cx, 124, cw, 80, seg(t, .5, .9)));
    out.push(...card(cx, 214, cw, 78, seg(t, .7, 1.1)));
    const title = (x, y, text, x01) => x01 <= 0 ? [] :
      [visual.label(x, y, text, {size: 15, weight: 'bold', opacity: x01})];
    const note = (x, y, text, x01) => x01 <= 0 ? [] :
      [visual.label(x, y, text, {size: 11.5, color: 'muted', opacity: x01})];
    out.push(...title(cx + 16, 34, 'Record the screen', seg(t, .4, .8)));
    const rec = place('4-rec', cx + 16, 64, 310);
    out.push(...show(rec, seg(t, .6, 1.0), {rise: 6, radius: 6}));
    out.push(...title(cx + 16, 136, 'Simulated camera', seg(t, .6, 1.0)));
    out.push(...note(cx + 16, 160, 'An image, a movie or a test pattern', seg(t, .7, 1.1)));
    const cam = place('4-camera', cx + cw - 132, 136, 118);
    out.push(...show(cam, seg(t, .8, 1.2), {rise: 6, radius: 8}));
    out.push(...title(cx + 16, 226, 'Android audio and displays', seg(t, .8, 1.2)));
    out.push(...note(cx + 16, 250, 'Hear the device on your Mac · iPhone Duo poses', seg(t, .9, 1.3)));
    // The emulator's menu.
    const menu = placeH('4-menu', 528, 22, 214);
    out.push(...show(menu, seg(t, .5, 1.0), {rise: 10, radius: 10}));
    const row = menu.box(7, 373, 383, 421);
    const a11y = placeH('4-a11y', menu.x + menu.w - 6, row[1] - 6, 140);
    out.push(...show(a11y, seg(t, 4.3, 4.7), {rise: 0, radius: 8}));
    // Logs.
    const logs = place('4-logs', 28, 330, 744);
    out.push(...show(logs, seg(t, 1.0, 1.5), {rise: 10, radius: 8}));
    out.push(...title(28, 304, 'Live logs in a terminal', seg(t, 1.0, 1.4)));
    // Feature by feature, the menu row and its card.
    const beat = (start, menuBox, other, text, color = 'accent') => {
      const on = seg(t, start, start + .3) * (1 - seg(t, start + 1.05, start + 1.25));
      out.push(...ring(menu.box(...menuBox), on, color));
      out.push(...ring(other, on, color));
      out.push(...pulse(menu.box(...menuBox)[0] + 20, menu.box(...menuBox)[1] + menu.box(...menuBox)[3] / 2, t, start, color));
      if (text) out.push(...callout(772, 304, text, on, {align: 'right', background: color}));
    };
    beat(1.8, [7, 222, 383, 271], [cx, 22, cw, 92], '.mp4 into your project', 'negative');
    beat(3.1, [7, 421, 383, 470], [cx, 124, cw, 80], 'Any app, any picture', 'series3');
    beat(4.4, [7, 373, 383, 421], [a11y.x, a11y.y, a11y.w, a11y.h], 'VoiceOver, color filters, Reduce Motion', 'positive');
    beat(5.7, [7, 273, 383, 322], [logs.x, logs.y, logs.w, logs.h], 'The whole device or the app in front');
    out.push(...callout(772, 304, 'Agents can use all of it', seg(t, 7.1, 7.5), {align: 'right', size: 13}));
    return out;
  },
];

return (t, step) => visual.canvas(STEPS[step](t), {width: 800, height: 450});
