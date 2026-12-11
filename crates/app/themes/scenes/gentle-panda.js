// Gentle Panda: the team's panda in a Gentle hoodie with the rose on its
// chest, peeking up from the corner of the window on a spring night in
// Japan, in Gentle's colors. He breathes, blinks, looks around, twitches an
// ear and, every so often, lifts a paw and waves with a happy squint.
// Cherry trees in bloom frame him, a torii gate and stone lanterns glow
// before Mount Fuji and a pagoda under a lavender moon, and sakura petals
// drift down.
// A pixel scene: it draws with g.* in draw(g, t).

const LINE = '#2b2422', WHITE = '#fdfbf5', SHADE = '#e2d9c6', DEEP = '#bfb29c', BLACK = '#1c191a', SOFT = '#3d3739';
// Hoodie: highlight, collar, body light, body dark, deep shadow, outline.
const HOOD = ['#8fb8dd', '#5f86b8', '#3d5a8a', '#2a4068', '#1c2c4a', '#121d33'];
// The rose: petal light, petal, petal deep, its line, the stem.
const ROSE = ['#ff9ad3', '#ff76c3', '#c44f8f', '#5a1f40', '#7fa86a'];
const CREAM = '#f3f6f9', MOON = '#c9c3ee', GOLD = '#e0c15a';
// Sakura: light, petal, deep, the flower's heart; bark; the torii's red.
const SAKURA = ['#ffe3f0', '#ffb8d9', '#f28dbf', '#c4588f'];
const BARK = ['#3b2c4a', '#251d33'], TORII = ['#d9566e', '#8e2a44', '#3a1220'];

// Shapes are built in pixels for the window (the panda's head radius is R),
// so their outlines keep an even width.
const oval = (R, cx, cy, rx, ry, rot = 0, n = 24) => {
  const p = path(), c = Math.cos(rot), s = Math.sin(rot);
  for (let i = 0; i < n; i++) {
    const a = i / n * TAU, x = rx * Math.cos(a), y = ry * Math.sin(a);
    const X = (cx + x * c - y * s) * R, Y = (cy + x * s + y * c) * R;
    if (i) p.lineTo(X, Y); else p.moveTo(X, Y);
  }
  return p.close();
};
const shapeOf = (R, pts) => {
  const p = path().moveTo(pts[0] * R, pts[1] * R);
  for (let i = 2; i < pts.length; i += 2) p.lineTo(pts[i] * R, pts[i + 1] * R);
  return p.close();
};
const curve = (out, c, n) => { // n points along a quadratic, after its start
  for (let k = 1; k <= n; k++) {
    const t = k / n, s = 1 - t;
    out.push(s * s * c[0] + 2 * s * t * c[2] + t * t * c[4], s * s * c[1] + 2 * s * t * c[3] + t * t * c[5]);
  }
  return out;
};
const scaled = (R, pts) => pts.map(v => v * R);

// The head's outline: round, a little wider at the cheeks than at the crown.
const headAt = (a, k) => [1.1 * Math.cos(a) * (1 + .07 * Math.sin(a)) * k, .96 * Math.sin(a) * k];
// A crescent inside the head between two angles, thickest in the middle:
// the shadow on the side away from the moon.
const crescent = (R, from, to, deep) => {
  const pts = [], n = 18;
  for (let i = 0; i <= n; i++) { const p = headAt(lerp(from, to, i / n), .985); pts.push(p[0], p[1]); }
  for (let i = n; i >= 0; i--) { const p = headAt(lerp(from, to, i / n), .985 - deep * Math.sin(Math.PI * i / n)); pts.push(p[0], p[1]); }
  return shapeOf(R, pts);
};
// The tuft of hair on his crown and the fluff on his cheeks, in head radii.
const TUFT = [-.11, -.91, -.07, -1.05, -.02, -.95, .015, -1.1, .055, -.95, .1, -1.04, .13, -.9];
const FLUFF = [1.1, .1, 1.2, .17, 1.12, .23, 1.21, .32, 1.1, .37, 1.15, .47, 1.02, .5];

const pandaOf = (W, H) => {
  const R = Math.min(H * .17, W * .12), head = path();
  for (let i = 0; i < 48; i++) {
    const p = headAt(i / 48 * TAU, 1);
    if (i) head.lineTo(p[0] * R, p[1] * R); else head.moveTo(p[0] * R, p[1] * R);
  }
  head.close();
  const body = curve(curve(curve(curve([-1.8, 3.2, -1.62, 1.85],
    [-1.62, 1.85, -1.5, 1.2, -.92, 1.02], 6), [-.92, 1.02, 0, 1.3, .92, 1.02], 6),
    [.92, 1.02, 1.5, 1.2, 1.62, 1.85], 6), [1.62, 1.85, 1.7, 2.6, 1.8, 3.2], 3);
  const collar = curve(curve(curve(curve([-1.02, .86], [-1.02, .86, -.6, 1.24, 0, 1.2], 6), [0, 1.2, .6, 1.24, 1.02, .86], 6),
    [1.02, .86, .75, 1.52, 0, 1.46], 6), [0, 1.46, -.75, 1.52, -1.02, .86], 6);
  const fluffL = FLUFF.map((v, i) => (i % 2 ? v : -v));
  return {
    R, x: W * .835, y: H - R * 1.72,
    hood: oval(R, 0, .72, 1.12, .56), hoodIn: oval(R, 0, .84, .86, .34),
    head, shadow: crescent(R, -.3 * Math.PI, .82 * Math.PI, .2), shadow2: crescent(R, -.2 * Math.PI, .74 * Math.PI, .34),
    glow: oval(R, -.36, -.5, .44, .2, -.5), muzzle: oval(R, 0, .37, .42, .27),
    fluff: [shapeOf(R, fluffL), shapeOf(R, FLUFF)], fluffLine: [scaled(R, fluffL), scaled(R, FLUFF)],
    ear: oval(R, 0, 0, .37, .37), earIn: oval(R, 0, .03, .2, .2, 0, 16), earLit: oval(R, -.14, -.17, .15, .06, -.75, 12),
    tuft: shapeOf(R, TUFT), tuftLine: scaled(R, TUFT),
    patch: [oval(R, -.44, .01, .3, .385, .42), oval(R, .44, .01, .3, .385, -.42)],
    sheen: [oval(R, -.55, -.2, .11, .05, -.9, 12), oval(R, .33, -.24, .11, .05, -.2, 12)],
    rim: oval(R, 0, 0, .19, .19, 0, 20), eye: oval(R, 0, 0, .17, .17, 0, 20), iris: oval(R, 0, 0, .14, .14, 0, 18),
    pupil: oval(R, 0, 0, .095, .095, 0, 14), reflex: oval(R, 0, .1, .075, .028, 0, 10),
    spark: oval(R, .058, -.068, .06, .06, 0, 12), spark2: oval(R, -.06, .045, .026, .026, 0, 8),
    nose: oval(R, 0, .25, .115, .078, 0, 16), noseLit: oval(R, -.03, .222, .045, .02, 0, 8),
    mouth: scaled(R, [-.24, .41, -.19, .47, -.11, .49, -.04, .46, 0, .41, .04, .46, .11, .49, .19, .47, .24, .41]),
    tongue: oval(R, 0, .5, .075, .055, 0, 12), blush: [oval(R, -.7, .32, .15, .09, 0, 14), oval(R, .7, .32, .15, .09, 0, 14)],
    body: shapeOf(R, body), collar: shapeOf(R, collar),
    shoulder: oval(R, -1, 1.5, .46, .13, -.62, 16), shoulder2: oval(R, .98, 1.5, .4, .1, .62, 14), side: oval(R, 1.12, 2.3, .46, .8, 0, 16),
    collarLit: shapeOf(R, curve(curve([-.94, .96], [-.94, .96, -.55, 1.27, 0, 1.24], 6), [0, 1.24, -.5, 1.4, -.94, .96], 6)),
    folds: [scaled(R, curve([-.72, 1.5], [-.72, 1.5, -1.02, 1.9, -.98, 2.7], 6)), scaled(R, curve([.72, 1.5], [.72, 1.5, 1.0, 1.9, .96, 2.7], 6)),
      scaled(R, curve([-1.3, 1.7], [-1.3, 1.7, -1.18, 2.1, -1.3, 2.7], 5))],
    sleeve: shapeOf(R, [0, -.32, 1.05, -.32, 1.22, -.3, 1.3, -.18, 1.3, .18, 1.22, .3, 1.05, .32, 0, .32, -.2, .2, -.26, 0, -.2, -.2]),
    sleeveLit: shapeOf(R, [.05, -.27, 1, -.27, 1, -.12, .05, -.14]),
    cuff: shapeOf(R, [1.06, -.33, 1.24, -.31, 1.32, -.18, 1.32, .18, 1.24, .31, 1.06, .33]),
    paw: oval(R, 1.52, 0, .34, .33, 0, 22), pawLit: oval(R, 1.46, -.2, .16, .06, .25, 12), pad: oval(R, 1.5, .03, .15, .13, 0, 12),
    toes: [oval(R, 1.72, -.15, .055, .05, 0, 8), oval(R, 1.78, .02, .055, .05, 0, 8), oval(R, 1.72, .18, .055, .05, 0, 8)],
  };
};

// A sakura petal 1 unit long, falling.
const PETAL = path().moveTo(0, -.5).lineTo(.24, -.32).lineTo(.3, 0).lineTo(.16, .34).lineTo(0, .5).lineTo(-.16, .34).lineTo(-.3, 0).lineTo(-.24, -.32).close();
// The rose on the chest, in head radii: five petals round a spiral heart,
// on a stem with a leaf.
const chestRose = R => {
  const petals = [], spiral = [];
  for (let k = 0; k < 5; k++) {
    const a = k / 5 * TAU - Math.PI / 2;
    petals.push(oval(R, .62 + .14 * Math.cos(a), 1.84 + .14 * Math.sin(a), .17, .13, a, 14));
  }
  for (let k = 0; k <= 18; k++) {
    const a = k / 18 * TAU * 1.6, r = .02 + .1 * k / 18;
    spiral.push((.62 + r * Math.cos(a)) * R, (1.84 + r * Math.sin(a)) * R);
  }
  return { petals, spiral, heart: oval(R, .62, 1.84, .1, .085, 0, 12),
    stem: scaled(R, [.62, 1.98, .6, 2.14, .55, 2.3]), leaf: oval(R, .7, 2.16, .11, .045, -.5, 10) };
};

// A branch and its smaller branches, as tapered quads, with the places
// blossoms gather.
const branches = (segs, tips, x, y, a, len, w, depth, seed, lo, hi) => {
  const x2 = x + Math.cos(a) * len, y2 = y + Math.sin(a) * len, nx = -Math.sin(a), ny = Math.cos(a), w2 = w * .66;
  segs.push([x + nx * w / 2, y + ny * w / 2, x - nx * w / 2, y - ny * w / 2, x2 - nx * w2 / 2, y2 - ny * w2 / 2, x2 + nx * w2 / 2, y2 + ny * w2 / 2]);
  if (depth === 1) tips.push({ x: (x + x2) / 2, y: (y + y2) / 2, s: .7, id: seed * 13 + 5 });
  if (depth === 0) { tips.push({ x: x2, y: y2, s: 1, id: seed }); return; }
  const n = depth > 3 && hash(seed, 1) < .5 ? 3 : 2;
  for (let k = 0; k < n; k++) {
    const spread = (k / (n - 1) - .5) * (1.1 + .4 * hash(seed, k, 2));
    const b = clamp(a + spread + (hash(seed, k, 3) - .5) * .35, lo, hi);
    branches(segs, tips, x2, y2, b, len * (.66 + .16 * hash(seed, k, 4)), w2, depth - 1, seed * 7 + k + 1, lo, hi);
  }
};
// A tree: [x, base y, angle, length, width (shares of the height), levels,
// depth 1 mid or 2 near, the angles its branches keep between].
const TREES = [[1.03, .04, 3.1, .22, .03, 3, 2, 2.6, 3.55], [-.02, 1.02, -1.05, .24, .045, 4, 2, -2.6, -.25],
  [.53, .73, -1.62, .08, .012, 3, 1, -2.4, -.7], [.9, .72, -1.5, .07, .011, 3, 1, -2.4, -.7],
  [.17, .74, -1.5, .085, .012, 3, 1, -2.4, -.7], [.41, .72, -1.66, .07, .01, 3, 1, -2.4, -.7],
  [.69, .72, -1.55, .075, .011, 3, 1, -2.4, -.7], [.78, .745, -1.6, .065, .01, 3, 1, -2.4, -.7]];
// Per depth: bark, blossom tones (light, petal, deep), cloud size, opacity.
const TREE_TONE = [null, [BARK[1], ['#f6c6de', '#d98cbc', '#a86494'], .02, .85], [BARK[0], SAKURA, .032, 1]];

let LAY;
const layoutOf = (W, H) => {
  if (LAY && LAY.W === W && LAY.H === H) return LAY;
  const trees = TREES.map((tr, i) => {
    const segs = [], tips = [];
    branches(segs, tips, W * tr[0], H * tr[1], tr[2], H * tr[3], H * tr[4], tr[5], i + 3, tr[7], tr[8]);
    const d = tr[6], size = H * TREE_TONE[d][2], specks = [], flowers = [];
    for (const p of tips) {
      // Each spray's flowers one by one, open ones and buds, with a few
      // loose petals.
      const n = d === 2 ? 5 : 3;
      for (let k = 0; k < n; k++) {
        const a = hash(p.id, k, 1) * TAU, q = Math.sqrt(hash(p.id, k, 2));
        flowers.push({ x: p.x + Math.cos(a) * q * size * 1.3, y: p.y + Math.sin(a) * q * size * .9,
          r: H * (d === 2 ? .008 + .006 * hash(p.id, k, 3) : .0045 + .0025 * hash(p.id, k, 3)),
          a: hash(p.id, k, 4) * TAU, bud: hash(p.id, k, 5) < .2, id: p.id * 7 + k });
      }
      if (d === 2) for (let k = 0; k < 3; k++) specks.push({ x: p.x + (hash(p.id, k, 11) - .5) * size * 2.4, y: p.y + (hash(p.id, k, 12) - .5) * size * 1.7,
        r: H * (d === 2 ? .0022 : .0014), id: p.id * 3 + k });
    }
    return { segs, specks, flowers, d, i };
  });
  // Mount Fuji, its snow, the far hills in bloom.
  // Its shape is in heights, so a wide window doesn't stretch it flat.
  const fx = W * .47, F = (u, v) => [fx + u * H, v * H];
  const outline = (pts) => { const p = path().moveTo(...F(pts[0], pts[1])); for (let k = 2; k < pts.length; k += 2) p.lineTo(...F(pts[k], pts[k + 1])); return p.close(); };
  const fuji = outline([-.5, .7, -.07, .42, -.03, .395, .03, .395, .07, .42, .5, .7]);
  const snow = outline([-.07, .42, -.03, .395, .03, .395, .07, .42, .12, .46, .07, .45, .045, .475, .01, .452, -.025, .478, -.055, .45, -.11, .462]);
  const hills = [];
  for (let i = 0; i < 9; i++) hills.push({ x: W * (i / 8) + (hash(i, 91) - .5) * W * .06, y: H * (.68 + .03 * hash(i, 92)), rx: W * (.07 + .05 * hash(i, 93)), ry: H * (.035 + .02 * hash(i, 94)) });
  const stars = [];
  for (let i = 0; i < 40; i++) stars.push({ x: hash(i, 81) * W, y: hash(i, 82) * H * .45, r: .6 + 1.2 * hash(i, 83), p: hash(i, 84) * TAU });
  const P = pandaOf(W, H);
  P.y = H - P.R * 2.2;
  // Paper lanterns strung across the top, from the left tree to the right
  // branch, the string sagging between them.
  const string = [], lamps = [];
  for (let k = 0; k <= 24; k++) {
    const u = k / 24, x = W * lerp(.02, .8, u), y = H * (.06 + .16 * Math.sin(Math.PI * u));
    string.push(x, y);
    if (k % 4 === 2) lamps.push({ x, y, s: H * (.05 + .012 * hash(k, 71)), id: k });
  }
  // A red arched bridge over the pond: its deck as one band, its posts and
  // its rail.
  // The bridge crosses the pond's far side, its feet on the shore stones,
  // so the koi swim in the open water before it.
  const pond = { x: W * .47, y: H * .89, rx: Math.min(W * .21, H * .45), ry: H * .07 };
  const bx0 = pond.x - pond.rx * .8, bx1 = pond.x + pond.rx * .8, by = pond.y - pond.ry * .6, bh = H * .06, deck = path(), rail = [], posts = [];
  for (let k = 0; k <= 16; k++) {
    const u = k / 16, x = lerp(bx0, bx1, u), y = by - bh * Math.sin(Math.PI * u);
    if (k) deck.lineTo(x, y); else deck.moveTo(x, y);
    rail.push(x, y - H * .03);
    if (k % 4 === 0) posts.push({ x, y });
  }
  for (let k = 16; k >= 0; k--) {
    const u = k / 16;
    deck.lineTo(lerp(bx0, bx1, u), by - bh * Math.sin(Math.PI * u) + H * .018);
  }
  deck.close();
  const bridge = { deck, rail, posts, foot: by + H * .006 };
  // Stones round the pond's shore, and lily pads on the water.
  const rim = [], pads = [];
  for (let k = 0; k < 22; k++) {
    const a = k / 22 * TAU + .1 * hash(k, 101);
    rim.push({ x: pond.x + Math.cos(a) * pond.rx * 1.02, y: pond.y + Math.sin(a) * pond.ry * 1.08, rx: H * (.012 + .008 * hash(k, 102)), ry: H * (.006 + .003 * hash(k, 103)), c: hash(k, 104) < .5 ? '#3a3f58' : '#2c3047' });
  }
  for (let k = 0; k < 5; k++) pads.push({ x: pond.x + (hash(k, 105) - .5) * pond.rx * 1.5, y: pond.y + (hash(k, 106) - .5) * pond.ry * 1.1, r: H * (.012 + .006 * hash(k, 107)), bloom: k === 1 || k === 3 });
  // Fallen petals on the ground.
  const carpet = [];
  for (let k = 0; k < 40; k++) carpet.push({ x: hash(k, 75) * W * .8, y: H * (.8 + .19 * hash(k, 76)), r: H * (.003 + .003 * hash(k, 77)), c: k % 3 });
  return LAY = { W, H, trees, fuji, snow, hills, stars, string, lamps, carpet, bridge, pond, rim, pads, panda: P, rose: chestRose(P.R) };
};

// A five-petal cherry blossom, r across its petals; a bud when closed.
const blossom = (g, x, y, r, a, bud, tone, al) => {
  if (bud) {
    g.circle(x, y, r * .45, tone[2], al);
    g.circle(x - r * .1, y - r * .12, r * .22, tone[1], al);
    return;
  }
  for (let k = 0; k < 5; k++) {
    const b = a + k / 5 * TAU;
    g.circle(x + Math.cos(b) * r * .58, y + Math.sin(b) * r * .58, r * .44, k % 2 ? tone[1] : tone[0], al);
  }
  g.circle(x, y, r * .26, tone[2], al);
};

const tree = (g, tr, t, gust) => {
  const T = TREE_TONE[tr.d], sway = (1.5 + 2 * tr.d) * gust, near = tr.d === 2;
  for (const s of tr.segs) g.poly(s, T[0], 1);
  for (const fl of tr.flowers) {
    const x = fl.x + sway * noise(fl.id * .33, t * .3), y = fl.y;
    if (near) blossom(g, x, y, fl.r, fl.a + .25 * noise(fl.id, t * .2), fl.bud, T[1], 1);
    else { // far off, a flower is a dot of pink with its heart
      g.circle(x, y, fl.r, fl.bud ? T[1][2] : T[1][0], T[3]);
      g.circle(x, y, fl.r * .4, T[1][2], T[3]);
    }
  }
  for (const d of tr.specks) g.circle(d.x + sway * noise(d.id * .27, t * .3), d.y, d.r, T[1][0], T[3] * .8);
};

// A stone lantern, its light breathing.
const lantern = (g, x, y, s, t, i) => {
  const lit = .75 + .25 * noise(i * 7.3, t * 1.7);
  g.glow(x, y - s * .62, s * .85, GOLD, .2 * lit);
  g.rect(x - s * .22, y - s * .1, s * .44, s * .1, '#2a2f45');
  g.rect(x - s * .07, y - s * .45, s * .14, s * .35, '#252a3e');
  g.rect(x - s * .2, y - s * .52, s * .4, s * .08, '#2a2f45');
  g.rect(x - s * .15, y - s * .74, s * .3, s * .22, '#20243a');
  g.rect(x - s * .08, y - s * .7, s * .16, s * .14, '#f6e7a8', .55 + .4 * lit);
  g.poly([x - s * .3, y - s * .74, x + s * .3, y - s * .74, x + s * .12, y - s * .88, x - s * .12, y - s * .88], '#2e3450');
  g.circle(x, y - s * .91, s * .045, '#2e3450');
};

// A paper lantern hanging at x, y, s tall, its light breathing.
const paperLantern = (g, x, y, s, lit) => {
  g.glow(x, y + s * .6, s * 1.4, '#ff9a8a', .16 * lit);
  g.line(x, y, x, y + s * .12, '#120e1c', .9, Math.max(1, s * .04));
  g.rect(x - s * .22, y + s * .1, s * .44, s * .08, '#1d1626');
  g.ellipse(x, y + s * .6, s * .36, s * .44, TORII[0], .95);
  g.ellipse(x - s * .08, y + s * .55, s * .2, s * .32, '#ff8f9e', .35 + .3 * lit);
  g.rect(x - s * .34, y + s * .42, s * .68, s * .025, TORII[1], .6);
  g.rect(x - s * .34, y + s * .74, s * .68, s * .025, TORII[1], .6);
  g.rect(x - s * .22, y + s * 1.02, s * .44, s * .08, '#1d1626');
};

// Koi: body color, patch color.
const KOI = [['#f3eee6', '#ff7a3d'], ['#f3eee6', '#d9566e'], ['#e0c15a', '#f3eee6'], ['#ff8a4c', '#f3eee6']];

// A koi's body seen from above, 1 long, nose to the right.
const KOI_BODY = [.5, 0, .44, .09, .3, .14, .08, .15, -.14, .11, -.3, .06, -.4, 0, -.3, -.06, -.14, -.11, .08, -.15, .3, -.14, .44, -.09];

// A koi s long at x, y heading a, under the water, seen from above and
// flattened by the pond's angle, its tail beating.
const koi = (g, x, y, a, s, c, beat) => {
  g.save();
  g.translate(x, y);
  g.scale(1, .7);
  g.rotate(a);
  g.scale(s, s);
  g.ellipse(-.02, .06, .44, .14, '#060a1c', .35); // its shadow on the bottom
  g.poly([-.36, 0, -.62, -.2 + beat * .08, -.52, beat * .05, -.62, .2 + beat * .08], c[0], .85);
  g.poly([.14, .12, .02, .3, -.06, .14], c[0], .7);
  g.poly([.14, -.12, .02, -.3, -.06, -.14], c[0], .7);
  g.poly(KOI_BODY, c[0], .95);
  g.ellipse(.22, .02, .12, .08, c[1], .95);
  g.ellipse(-.08, -.03, .1, .07, c[1], .9);
  g.circle(.4, .06, .02, '#0a0b12', .9);
  g.circle(.4, -.06, .02, '#0a0b12', .9);
  g.restore();
};

// A torii gate standing at x on the ground at y, h tall.
const torii = (g, x, y, h) => {
  const w = h * 1.15, p = h * .085;
  for (let side = -1; side <= 1; side += 2) {
    const px = x + side * w * .34;
    g.rect(px - p / 2, y - h * .9, p, h * .9, TORII[0]);
    g.rect(px + p * .1, y - h * .9, p * .4, h * .9, TORII[1], .7);
    g.rect(px - p * .7, y - h * .06, p * 1.4, h * .06, TORII[2]);
  }
  g.rect(x - w * .44, y - h * .72, w * .88, h * .06, TORII[0]);
  g.rect(x - p * .3, y - h * .86, p * .6, h * .14, TORII[1]);
  g.rect(x - w * .48, y - h * .9, w * .96, h * .05, TORII[0]);
  g.poly([x - w * .56, y - h * 1.0, x - w * .5, y - h * .9, x + w * .5, y - h * .9, x + w * .56, y - h * 1.0, x + w * .3, y - h * .95, x - w * .3, y - h * .95], TORII[0]);
  g.rect(x - w * .5, y - h * .905, w, h * .015, TORII[1], .8);
};

SCENES['gentle-panda'] = {
  draw(g, t) {
    const W = g.width, H = g.height, Y = layoutOf(W, H), f = clamp(H / 800, .65, 1.4);
    const gust = .6 + .5 * noise(t * .08, 5.5);

    // On a picture (the theme's `image`), only the panda and the petals:
    // the picture is the garden.
    if (!g.image) {
      // The night: stars twinkling, a lavender moon and its glow.
      for (let i = 0; i < Y.stars.length; i++) {
        const s = Y.stars[i], b = .35 + .65 * (.5 + .5 * Math.sin(t * (.6 + s.r * .4) + s.p));
        g.circle(s.x, s.y, s.r * f, '#dfe4ff', .25 + .55 * b);
      }
      g.glow(W * .58, H * .13, H * .55, MOON, .16);
      g.circle(W * .58, H * .13, H * .06, '#ece8ff', .92);
      g.circle(W * .58 - H * .016, H * .13 - H * .013, H * .013, '#d2cbf2', .5);
      g.circle(W * .58 + H * .021, H * .13 + H * .016, H * .009, '#d2cbf2', .45);

      // Mount Fuji, a pagoda and the far hills in bloom, in the haze.
      Y.fuji.fillGradient(180, '#2a3158', '#151a33', .95);
      Y.snow.fill('#e3e0f6', .85);
      const px = W * .63, pb = H * .7, ph = H * .2;
      g.rect(px - ph * .006, pb - ph * 1.08, ph * .012, ph * .2, '#121628');
      for (let k = 0; k < 4; k++) {
        const y = pb - ph * (.2 + .22 * k), rw = ph * (.34 - .05 * k);
        g.rect(px - rw * .55, y, rw * 1.1, ph * .2, '#141a30');
        g.poly([px - rw, y + ph * .02, px + rw, y + ph * .02, px + rw * .7, y - ph * .05, px - rw * .7, y - ph * .05], '#1a2140');
        g.rect(px - rw * .3, y + ph * .06, rw * .6, ph * .05, GOLD, .25);
      }
      for (const h of Y.hills) g.ellipse(h.x, h.y, h.rx, h.ry, '#2a2546', .7);
      g.gradient(0, H * .5, W, H * .3, 180, '#3a3266' + '00', '#3a3266', .3);
      g.rect(0, H * .7, W, H * .3, '#0b0f1e');
      g.gradient(0, H * .7, W, H * .06, 180, '#2a2350', '#2a235000', .3);

      // The torii, the cherry trees behind the panda and the lanterns.
      torii(g, W * .3, H * .84, H * .26);
      for (const tr of Y.trees) if (tr.d === 1) tree(g, tr, t, gust);
      lantern(g, W * .7, H * .8, H * .09, t, 2);

      // The pond: the moon and the sky in it, ripples, petals afloat, and
      // petals fallen on the ground.
      const pcx = Y.pond.x, pcy = Y.pond.y, prx = Y.pond.rx, pry = Y.pond.ry;
      for (const r of Y.rim) g.ellipse(r.x, r.y + r.ry * .6, r.rx, r.ry, '#05070d', .6);
      g.ellipse(pcx, pcy, prx, pry, '#0e1634', .95);
      g.ellipse(pcx, pcy - pry * .2, prx * .8, pry * .55, '#1a2350', .6);
      for (let k = 0; k < 6; k++) {
        const w = prx * (.08 + .05 * Math.sin(t * .9 + k * 1.7)), y = pcy - pry * .5 + k * pry * .16;
        g.rect(pcx + prx * .4 - w / 2 + 3 * Math.sin(t * .7 + k), y, w, Math.max(1, pry * .05), MOON, .35 - .04 * k);
      }
      for (let k = 0; k < 7; k++) {
        const x = pcx + (hash(k, 77) - .5) * prx * 1.5 + 6 * Math.sin(t * .2 + k), y = pcy + (hash(k, 78) - .5) * pry * 1.1;
        g.ellipse(x, y, H * .005, H * .0025, SAKURA[1], .8);
      }
      const B = Y.bridge;
      for (const q of B.posts) g.rect(q.x - H * .003, q.y - H * .03, H * .006, B.foot - q.y + H * .03, TORII[1]); // down into the water
      B.deck.fill(TORII[0]);
      g.polyline(B.rail, TORII[0], 1, Math.max(1.5, H * .005));
      for (const q of B.posts) g.rect(q.x - H * .004, q.y - H * .034, H * .008, H * .007, TORII[2]);
      for (let k = 0; k < 4; k++) {
        const sp = .16 + .05 * k, th = t * sp * (k % 2 ? -1 : 1) + k * 1.7, rk = .4 + .12 * k;
        const x = pcx + Math.cos(th) * prx * rk, y = pcy + pry * .15 + Math.sin(th) * pry * rk * .6;
        const head = Math.atan2(Math.cos(th) * pry * (k % 2 ? -1 : 1), -Math.sin(th) * prx * (k % 2 ? -1 : 1));
        koi(g, x, y, head, H * .085, KOI[k], Math.sin(t * 6 + k * 2));
      }
      for (const pd of Y.pads) {
        g.ellipse(pd.x, pd.y, pd.r, pd.r * .45, '#2d5a48', .9);
        g.ellipse(pd.x - pd.r * .2, pd.y - pd.r * .08, pd.r * .5, pd.r * .18, '#3f7a5e', .7);
        if (pd.bloom) blossom(g, pd.x + pd.r * .2, pd.y - pd.r * .2, pd.r * .7, .3, false, SAKURA, 1);
      }
      for (const r of Y.rim) g.ellipse(r.x, r.y, r.rx, r.ry, r.c, .95);
      for (const c of Y.carpet) g.ellipse(c.x, c.y, c.r, c.r * .55, SAKURA[c.c], .7);

      lantern(g, W * .16, H * .9, H * .16, t, 1);
      for (let i = 0; i < 8; i++) {
        const x = hash(i, 31) * W + 40 * Math.sin(t * .17 * (1 + hash(i, 32)) + i), y = H * (.45 + .4 * hash(i, 33)) + 26 * Math.cos(t * .13 * (1 + hash(i, 34)) + i * 2);
        const b = clamp(Math.sin(t * (.5 + .5 * hash(i, 35)) + i * 3) * 1.3 - .1, 0, 1);
        g.glow(x, y, 14 * f, GOLD, .08 + .3 * b);
        g.circle(x, y, 1.5 * f, '#f6e7a8', .2 + .7 * b);
      }
      tree(g, Y.trees[0], t, gust);

      // The string of paper lanterns, swaying a little.
      g.polyline(Y.string, '#120e1c', .8, Math.max(1, H * .002));
      for (const l of Y.lamps) {
        g.save();
        g.translate(l.x, l.y);
        g.rotate(.06 * gust * noise(l.id * .5, t * .4));
        paperLantern(g, 0, 0, l.s, .75 + .25 * noise(l.id * 3.1, t * 1.3));
        g.restore();
      }
    }

    // ── The panda ──
    const P = Y.panda, R = P.R, pen = R * .024, breath = Math.sin(t * 1.5);
    // Waving: the paw comes up with a spring, swings, and goes back down.
    const wt = (t + 11) % 29, up = wt < .5 ? 1 + 2.70158 * (wt / .5 - 1) ** 3 + 1.70158 * (wt / .5 - 1) ** 2 : 1 - smoothstep(3.4, 4.1, wt);
    const happy = smoothstep(.5, .9, up), tilt = .05 * noise(t * .25, 9.1) + .07 * happy * Math.sin(wt * 5);
    // Eyes: a new place to look every few seconds, and a blink now and then.
    const lk = Math.floor(t / 3.1), lu = smoothstep(0, .12, t / 3.1 - lk);
    const lx = lerp(lerp(hash(lk - 1, 41), hash(lk, 41), lu) * 2 - 1, -.7, happy), ly = lerp(lerp(hash(lk - 1, 42), hash(lk, 42), lu) * 2 - 1, -.2, happy);
    const bk = Math.floor(t / 4.3), bp = (t / 4.3 - bk - .2 - .6 * hash(bk, 43)) * 4.3, open = bp < 0 || bp > .2 ? 1 : Math.abs(bp - .1) / .1;
    const ek = Math.floor(t / 7.7), ep = (t / 7.7 - ek - .5 * hash(ek, 44)) * 7.7, twitch = ep > 0 && ep < .5 ? Math.sin(ep * 38) * (1 - ep / .5) : 0;

    // The moon's rim of light around him, and the hood behind his head.
    g.glow(P.x - R * .3, P.y - R * .3, R * 2.6, MOON, .13);
    g.translate(P.x, P.y + breath * R * .012);
    g.rotate(tilt * .35);
    P.hood.fillGradient(180, HOOD[3], HOOD[4]);
    P.hood.stroke(HOOD[5], 1, pen);
    P.hoodIn.fill(HOOD[5], .7); // the dark inside of the hood, under the chin
    g.resetTransform();

    // Head: ears, face, features.
    g.translate(P.x, P.y + breath * R * .022);
    g.rotate(tilt);
    for (let side = -1; side <= 1; side += 2) {
      g.save();
      g.translate(side * R * .8, -R * .7);
      g.rotate(side * (.1 * twitch * (side < 0 ? 1 : .4) + .05 * happy));
      P.ear.fillGradient(180, '#2a2628', '#121011');
      P.ear.stroke(LINE, 1, pen);
      P.earIn.fill(SOFT, .9);
      P.earLit.fill('#6a6266', .55);
      g.restore();
    }
    for (let k = 0; k < 2; k++) {
      P.fluff[k].fill(k ? SHADE : WHITE);
      g.polyline(P.fluffLine[k], LINE, 1, pen * .8);
    }
    P.head.fillGradient(180, WHITE, SHADE);
    P.shadow2.fill(DEEP, .3);
    P.shadow.fill(DEEP, .5);
    P.glow.fill('#ffffff', .7);
    P.head.stroke(LINE, 1, pen);
    P.tuft.fill(WHITE);
    g.polyline(P.tuftLine, LINE, 1, pen * .8);
    P.muzzle.fill('#ffffff', .8);
    P.blush[0].fill('#f0a39a', .34 + .25 * happy);
    P.blush[1].fill('#f0a39a', .34 + .25 * happy);
    for (let k = 0; k < 2; k++) {
      const side = k ? 1 : -1, ex = side * R * .4, ey = -R * .03;
      P.patch[k].fillGradient(180, '#2b2729', '#0f0d0e');
      P.sheen[k].fill('#6a6266', .5);
      // Eyebrows lift a little when he is happy.
      g.line(side * R * .6, -R * (.46 + .05 * happy), side * R * .38, -R * (.54 + .06 * happy), LINE, .85, pen * 1.2);
      if (happy > .5) { // squinting with joy
        g.polyline(curve([ex - R * .14, ey + R * .05], [ex - R * .14, ey + R * .05, ex, ey - R * .16, ex + R * .14, ey + R * .05], 6), WHITE, .95, pen * 1.5);
        continue;
      }
      g.save();
      g.translate(ex, ey);
      g.scale(1, Math.max(.1, open));
      P.rim.fill('#75655a', .3);
      P.eye.fill('#120c0a');
      g.translate(lx * R * .03, ly * R * .022);
      P.iris.fillGradient(180, '#22130b', '#8a5a2e');
      P.pupil.fill('#050303');
      P.reflex.fill('#d9a066', .5);
      g.translate(-lx * R * .018, -ly * R * .012);
      P.spark.fill('#ffffff', .97);
      P.spark2.fill('#ffffff', .85);
      g.restore();
    }
    P.nose.fillGradient(180, '#3f393b', '#0d0b0c');
    P.noseLit.fill('#ffffff', .45);
    g.line(0, R * .32, 0, R * .41, LINE, 1, pen);
    if (happy > .5) P.tongue.fill('#e8857c');
    g.polyline(P.mouth, LINE, 1, pen);
    g.resetTransform();

    // Hoodie in front: shoulders with their light and folds, the collar
    // under the chin, the drawstrings.
    g.translate(P.x, P.y + breath * R * .012);
    g.rotate(tilt * .35);
    P.body.fillGradient(180, HOOD[2], HOOD[3]);
    P.side.fill(HOOD[4], .4);
    P.shoulder.fill(HOOD[0], .5);
    P.shoulder2.fill(HOOD[0], .22);
    for (let k = 0; k < 3; k++) g.polyline(P.folds[k], HOOD[5], .45, pen * 1.1);
    P.body.stroke(HOOD[5], 1, pen);
    P.collar.fillGradient(180, HOOD[1], HOOD[3]);
    P.collarLit.fill(HOOD[0], .55);
    P.collar.stroke(HOOD[5], 1, pen);
    for (let side = -1; side <= 1; side += 2) {
      const sx = side * R * (.2 + .02 * breath) + R * .05 * Math.sin(t * 1.1 + side);
      g.circle(side * R * .13, R * 1.44, pen * 1.6, HOOD[5]);
      g.line(side * R * .13, R * 1.44, sx, R * 2.02, CREAM, 1, pen * 1.5);
      g.line(side * R * .13 + pen * .5, R * 1.5, sx + pen * .5, R * 2.02, '#b9ad8c', .6, pen * .5);
      g.circle(sx, R * 2.05, pen * 1.6, CREAM);
    }
    // The rose on the chest.
    const C = Y.rose;
    g.polyline(C.stem, ROSE[4], 1, pen * 1.3);
    C.leaf.fill(ROSE[4]);
    for (let k = 0; k < 5; k++) {
      C.petals[k].fill(k % 2 ? ROSE[1] : ROSE[2]);
      C.petals[k].stroke(ROSE[3], .8, pen * .6);
    }
    C.heart.fill(ROSE[0]);
    g.polyline(C.spiral, ROSE[3], .9, pen * .7);
    // The waving arm, from the shoulder nearest the conversation.
    g.translate(-R * 1.42, R * 2.05);
    g.rotate(lerp(1.75, 4.3, up) + .3 * happy * Math.sin(wt * 9));
    P.sleeve.fillGradient(180, HOOD[2], HOOD[3]);
    P.sleeveLit.fill(HOOD[0], .4);
    P.sleeve.stroke(HOOD[5], 1, pen);
    P.paw.fillGradient(180, '#2e2a2c', '#0f0d0e');
    P.pawLit.fill('#6a6266', .5);
    P.paw.stroke(LINE, 1, pen);
    P.cuff.fillGradient(180, HOOD[1], HOOD[3]);
    P.cuff.stroke(HOOD[5], 1, pen);
    for (let k = -1; k <= 1; k++) g.line(R * 1.1, R * .17 * k, R * 1.29, R * .15 * k, HOOD[5], .5, pen * .7);
    P.pad.fill('#5d5356');
    for (let k = 0; k < 3; k++) P.toes[k].fill('#5d5356');
    g.resetTransform();


    // The near cherry tree framing the left edge, and petals drifting
    // through it all.
    if (!g.image) tree(g, Y.trees[1], t, gust);
    for (let i = 0; i < 26; i++) {
      const near = hash(i, 51) > .7, size = (near ? 16 : 7 + 6 * hash(i, 52)) * f, fall = near ? 34 : 14 + 10 * hash(i, 53), span = H + 80;
      const y = (hash(i, 54) * span + t * fall) % span - 40;
      const x = (hash(i, 55) * (W + 80) + t * fall * .45 + 50 * noise(i * 1.3, t * .09)) % (W + 80) - 40;
      g.translate(x, y);
      g.rotate(t * (.3 + .7 * hash(i, 56)) + i);
      g.scale(size, size * (.3 + .7 * Math.abs(Math.sin(t * .8 + i))));
      PETAL.fill(near ? SAKURA[1] : SAKURA[0], near ? .9 : .6);
      g.resetTransform();
    }
  },
};
