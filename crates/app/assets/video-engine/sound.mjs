// Shared soundtrack engine for every video (from the broker video, which took it from Blokay's "Three attempts").
// A video's music.mjs sets globalThis.__TL = its timeline (DURATION, BEAT, BAR, bar, LINES, DIR = the video's folder;
// optional DROP_BAR, FADE, AUDIO = folder of the voice takes, default DIR/audio), then imports this, arranges with the
// exported instruments and calls finish(): voices, reverb, delay, sidechain pump, mix → DIR/out/soundtrack.wav.
// Recorded hits live in the repo's shared/sfx (found by walking up from the video's folder).
import { existsSync, mkdirSync, writeFileSync } from 'node:fs'
import { execFileSync } from 'node:child_process'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const { BAR, BEAT, DURATION, LINES, bar } = globalThis.__TL
const DIR = globalThis.__TL.DIR
const SFX = () => {
  for (let d = DIR; ; d = dirname(d)) {
    if (existsSync(join(d, 'shared/sfx'))) return join(d, 'shared/sfx')
    if (dirname(d) === d) throw new Error('shared/sfx not found above ' + DIR)
  }
}
const AUDIO = globalThis.__TL.AUDIO ?? join(DIR, 'audio')
const SR = 48000
const N = Math.round(DURATION * SR)

// Buses: `mus` gets the sidechain pump, `drm`/`fx`/`ui` don't; `send` feeds the reverb, `dly` the ping-pong delay.
const bus = () => [new Float32Array(N), new Float32Array(N)]
const mus = bus()
const drm = bus()
const fx = bus()
const ui = bus()
const send = bus()
const dly = bus()

// ---------- utils ----------
let seed = 11
const rnd = () => {
  seed |= 0
  seed = (seed + 0x6d2b79f5) | 0
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed)
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296
}
const noise = () => rnd() * 2 - 1
const mtof = (m) => 440 * 2 ** ((m - 69) / 12)
const idx = (t) => Math.round(t * SR)
const clamp = (x, a, b) => Math.min(b, Math.max(a, x))
const smooth = (a, b, x) => {
  const u = clamp((x - a) / (b - a), 0, 1)
  return u * u * (3 - 2 * u)
}
function add(b, i, l, r = l) {
  if (i < 0 || i >= N) return
  b[0][i] += l
  b[1][i] += r
}

class Biquad {
  constructor(type, f, q = 0.707) {
    this.type = type
    this.x1 = this.x2 = this.y1 = this.y2 = 0
    this.set(f, q)
  }
  set(f, q = this.q) {
    this.q = q
    const w = (2 * Math.PI * clamp(f, 10, SR * 0.45)) / SR
    const cos = Math.cos(w)
    const a = Math.sin(w) / (2 * q)
    let b0, b1, b2
    if (this.type === 'lp') [b0, b1, b2] = [(1 - cos) / 2, 1 - cos, (1 - cos) / 2]
    else if (this.type === 'hp') [b0, b1, b2] = [(1 + cos) / 2, -(1 + cos), (1 + cos) / 2]
    else [b0, b1, b2] = [a, 0, -a]
    const a0 = 1 + a
    this.b0 = b0 / a0
    this.b1 = b1 / a0
    this.b2 = b2 / a0
    this.a1 = (-2 * cos) / a0
    this.a2 = (1 - a) / a0
  }
  run(x) {
    const y =
      this.b0 * x + this.b1 * this.x1 + this.b2 * this.x2 - this.a1 * this.y1 - this.a2 * this.y2
    this.x2 = this.x1
    this.x1 = x
    this.y2 = this.y1
    this.y1 = y
    return y
  }
}
function blep(t, dt) {
  if (t < dt) {
    t /= dt
    return t + t - t * t - 1
  }
  if (t > 1 - dt) {
    t = (t - 1) / dt
    return t * t + t + t + 1
  }
  return 0
}
const saw = (p, dt) => 2 * p - 1 - blep(p, dt)

// ---------- instruments ----------
function supersaw(out, t0, dur, midi, o = {}) {
  const {
    gain = 0.1,
    voices = 7,
    detune = 0.14,
    attack = 0.02,
    release = 0.4,
    cutoff = 2500,
    q = 0.7,
    sendAmt = 0.3,
  } = o
  const f0 = mtof(midi)
  const vs = Array.from({ length: voices }, (_, v) => {
    const spread = voices === 1 ? 0 : (v / (voices - 1)) * 2 - 1
    return { f: f0 * 2 ** ((spread * detune) / 12), p: rnd(), pan: spread * 0.8 }
  })
  const fl = new Biquad('lp', 1000, q)
  const fr = new Biquad('lp', 1000, q)
  const cut = typeof cutoff === 'function' ? cutoff : () => cutoff
  const len = Math.round((dur + release * 4) * SR)
  const i0 = idx(t0)
  const norm = gain / Math.sqrt(voices)
  for (let k = 0; k < len; k++) {
    const t = k / SR
    if ((k & 31) === 0) {
      const c = cut(t0 + t)
      fl.set(c)
      fr.set(c)
    }
    let env = t < attack ? t / attack : 1
    if (t > dur) env *= Math.exp(-(t - dur) / release)
    let l = 0
    let r = 0
    for (const v of vs) {
      const dt = v.f / SR
      v.p += dt
      if (v.p >= 1) v.p -= 1
      const s = saw(v.p, dt)
      l += s * (1 - v.pan) * 0.5
      r += s * (1 + v.pan) * 0.5
    }
    const yl = fl.run(l) * env * norm
    const yr = fr.run(r) * env * norm
    add(out, i0 + k, yl, yr)
    add(send, i0 + k, yl * sendAmt, yr * sendAmt)
  }
}

/** Soft plucked synth (saw + square through a closing filter) */
function pluck(out, t0, midi, o = {}) {
  const { gain = 0.1, decay = 0.25, bright = 4000, pan = 0, sendAmt = 0.25, delayAmt = 0.3 } = o
  const f = mtof(midi)
  const flt = new Biquad('lp', bright, 1.1)
  const len = Math.round(decay * 6 * SR)
  const i0 = idx(t0)
  let p = rnd()
  let p2 = rnd()
  for (let k = 0; k < len; k++) {
    const t = k / SR
    if ((k & 15) === 0) flt.set(250 + bright * Math.exp(-t / (decay * 0.6)))
    const dt = f / SR
    p += dt
    if (p >= 1) p -= 1
    p2 += dt * 1.004
    if (p2 >= 1) p2 -= 1
    const s = saw(p, dt) * 0.6 + (p2 < 0.5 ? 0.4 : -0.4)
    const y = flt.run(s) * Math.exp(-t / decay) * gain * Math.min(1, t / 0.003)
    add(out, i0 + k, y * (1 - pan), y * (1 + pan))
    add(send, i0 + k, y * sendAmt, y * sendAmt)
    add(dly, i0 + k, y * delayAmt, y * delayAmt)
  }
}

/** Bell / glass tone: sine + inharmonic partials, long ring (chimes, music box) */
function bell(
  out,
  t0,
  midi,
  { gain = 0.1, decay = 1.2, pan = 0, sendAmt = 0.5, delayAmt = 0.2 } = {},
) {
  const f = mtof(midi)
  const parts = [
    [1, 1, 1],
    [2.0, 0.35, 0.6],
    [3.01, 0.12, 0.35],
    [4.2, 0.06, 0.2],
  ]
  const len = Math.round(decay * 5 * SR)
  const i0 = idx(t0)
  for (let k = 0; k < len; k++) {
    const t = k / SR
    let y = 0
    for (const [m, a, d] of parts)
      y += Math.sin(2 * Math.PI * f * m * t) * a * Math.exp(-t / (decay * d))
    y *= gain * Math.min(1, t / 0.002)
    add(out, i0 + k, y * (1 - pan), y * (1 + pan))
    add(send, i0 + k, y * sendAmt, y * sendAmt)
    add(dly, i0 + k, y * delayAmt, y * delayAmt)
  }
}

function lead(t0, dur, midi, gain = 0.12) {
  const f = mtof(midi)
  const flt = new Biquad('lp', 3200, 0.9)
  const len = Math.round((dur + 0.6) * SR)
  const i0 = idx(t0)
  let p1 = rnd()
  let p2 = rnd()
  for (let k = 0; k < len; k++) {
    const t = k / SR
    const vib = 1 + 0.004 * Math.sin(2 * Math.PI * 5.2 * t) * smooth(0.15, 0.4, t)
    const d1 = (f * vib * 1.003) / SR
    const d2 = (f * vib * 0.997) / SR
    p1 += d1
    if (p1 >= 1) p1 -= 1
    p2 += d2
    if (p2 >= 1) p2 -= 1
    let env = Math.min(1, t / 0.02)
    if (t > dur) env *= Math.exp(-(t - dur) / 0.15)
    const y = flt.run(saw(p1, d1) + saw(p2, d2)) * env * gain * 0.5
    add(mus, i0 + k, y * 0.9, y * 1.1)
    add(send, i0 + k, y * 0.4, y * 0.4)
    add(dly, i0 + k, y * 0.4, y * 0.4)
  }
}

function bass(t0, dur, midi, gain = 0.18, cutoff = 600) {
  const f = mtof(midi)
  const flt = new Biquad('lp', cutoff, 1.0)
  const len = Math.round((dur + 0.05) * SR)
  const i0 = idx(t0)
  let p = 0
  let ps = 0
  for (let k = 0; k < len; k++) {
    const t = k / SR
    const dt = f / SR
    p += dt
    if (p >= 1) p -= 1
    ps += dt
    const env =
      Math.min(1, t / 0.005) *
      (t > dur ? Math.exp(-(t - dur) / 0.02) : Math.exp(-t / 0.5) * 0.5 + 0.5)
    const y = (flt.run(saw(p, dt)) * 0.5 + Math.sin(2 * Math.PI * ps) * 0.55) * env * gain
    add(mus, i0 + k, y)
  }
}

function kick(t0, gain = 0.8) {
  gain *= 0.72
  const len = Math.round(0.5 * SR)
  const i0 = idx(t0)
  let ph = 0
  for (let k = 0; k < len; k++) {
    const t = k / SR
    const f = 45 + 120 * Math.exp(-t * 28)
    ph += (2 * Math.PI * f) / SR
    const body = Math.sin(ph) * Math.exp(-t * 6)
    const click = noise() * Math.exp(-t * 400) * 0.25
    add(drm, i0 + k, Math.tanh((body + click) * 1.5) * gain)
  }
}

function clap(t0, gain = 0.25, sendAmt = 0.55) {
  const flt = new Biquad('bp', 1500, 0.9)
  const hp = new Biquad('hp', 700)
  const len = Math.round(0.4 * SR)
  const i0 = idx(t0)
  for (let k = 0; k < len; k++) {
    const t = k / SR
    let env = Math.exp(-t * 16) * 0.6
    for (const o of [0, 0.011, 0.022]) if (t >= o) env += Math.exp(-(t - o) * 220)
    const y = hp.run(flt.run(noise())) * env * gain * 2.2
    add(drm, i0 + k, y * 0.95, y * 1.05)
    add(send, i0 + k, y * sendAmt, y * sendAmt)
  }
}

function snare(t0, gain = 0.2) {
  const hp = new Biquad('hp', 1000)
  const len = Math.round(0.16 * SR)
  const i0 = idx(t0)
  let ph = 0
  for (let k = 0; k < len; k++) {
    const t = k / SR
    ph += (2 * Math.PI * (190 + 60 * Math.exp(-t * 40))) / SR
    const y = (hp.run(noise()) * Math.exp(-t * 30) + Math.sin(ph) * Math.exp(-t * 35) * 0.4) * gain
    add(drm, i0 + k, y)
    add(send, i0 + k, y * 0.35, y * 0.35)
  }
}

function hat(t0, gain = 0.08, open = false, pan = 0.2) {
  const hp = new Biquad('hp', 8000, 0.9)
  const len = Math.round((open ? 0.28 : 0.05) * SR)
  const i0 = idx(t0)
  for (let k = 0; k < len; k++) {
    const t = k / SR
    const y = hp.run(noise()) * Math.exp(-t * (open ? 15 : 80)) * gain
    add(drm, i0 + k, y * (1 - pan), y * (1 + pan))
  }
}

/** Big hit: sub boom + low thump + air, drenched in reverb */
function impact(t0, gain = 1) {
  const lp = new Biquad('lp', 180)
  const hp = new Biquad('hp', 3000)
  const len = Math.round(4 * SR)
  const i0 = idx(t0)
  let ph = 0
  for (let k = 0; k < len; k++) {
    const t = k / SR
    ph += (2 * Math.PI * (30 + 55 * Math.exp(-t * 3))) / SR
    const sub = Math.sin(ph) * Math.exp(-t * 1.2) * 0.9
    const thump = lp.run(noise()) * Math.exp(-t * 9) * 2.2
    const air = hp.run(noise()) * Math.exp(-t * 1.8) * 0.18
    const y = Math.tanh((sub + thump) * 1.2) * 0.8 * gain
    add(fx, i0 + k, y + air * gain, y + air * gain * 1.1)
    add(send, i0 + k, (thump * 0.15 + air) * 0.8 * gain, (thump * 0.15 + air) * 0.8 * gain)
  }
}

/** Noise swell rising into `t1`, cut dead there */
function riser(t0, t1, gain = 0.2, from = 400, to = 9000) {
  const bp = new Biquad('bp', from, 1.6)
  const i0 = idx(t0)
  const len = idx(t1) - i0
  for (let k = 0; k < len; k++) {
    const u = k / len
    if ((k & 31) === 0) bp.set(from * (to / from) ** u)
    const y = bp.run(noise()) * 1.6 * u ** 2.4 * gain
    add(fx, i0 + k, y * (1 - 0.3 * Math.sin(u * 9)), y * (1 + 0.3 * Math.sin(u * 9)))
    add(send, i0 + k, y * 0.4, y * 0.4)
  }
}

/** Air sweeping into a soft transition */
function whoosh(tc, gain = 0.06, dir = 1) {
  const pre = 0.4
  const bp = new Biquad('bp', 500, 0.7)
  const i0 = idx(tc - pre)
  const len = Math.round((pre + 0.3) * SR)
  for (let k = 0; k < len; k++) {
    const t = k / SR
    const u = clamp(t / pre, 0, 1)
    if ((k & 15) === 0) bp.set(400 + 3200 * u ** 2)
    const env = t < pre ? u ** 2 : Math.exp(-(t - pre) * 12)
    const pan = dir * (u * 2 - 1) * 0.6
    const y = bp.run(noise()) * env * gain * 2
    add(fx, i0 + k, y * (1 - pan), y * (1 + pan))
    add(send, i0 + k, y * 0.3, y * 0.3)
  }
}

// ---------- UI sounds ----------
/** Soft bubble pop: a short sine that drops in pitch */
function pop(t0, gain = 0.06, f0 = 900, pan = 0) {
  const len = Math.round(0.09 * SR)
  const i0 = idx(t0)
  let ph = 0
  for (let k = 0; k < len; k++) {
    const t = k / SR
    ph += (2 * Math.PI * (f0 * (0.55 + 0.45 * Math.exp(-t * 45)))) / SR
    const y = Math.sin(ph) * Math.exp(-t * 55) * gain * Math.min(1, t / 0.001)
    add(ui, i0 + k, y * (1 - pan), y * (1 + pan))
    add(send, i0 + k, y * 0.15, y * 0.15)
  }
}
/** Key / mouse click: a tiny filtered tick */
function click(t0, gain = 0.05, f = 3500) {
  const bp = new Biquad('bp', f, 1.4)
  const len = Math.round(0.03 * SR)
  const i0 = idx(t0)
  for (let k = 0; k < len; k++) {
    const t = k / SR
    const y = bp.run(noise()) * Math.exp(-t * 260) * gain * 3
    add(ui, i0 + k, y)
  }
}
function typing(t0, t1, gain = 0.035) {
  for (let t = t0; t < t1; t += 0.045 + rnd() * 0.04)
    click(t, gain * (0.7 + rnd() * 0.6), 2600 + rnd() * 2400)
}
const chime = (t0, notes, gain = 0.06, step = 0.09) =>
  notes.forEach((n, i) => bell(ui, t0 + i * step, n, { gain, decay: 0.9, pan: i % 2 ? 0.2 : -0.2 }))


// ---------- harmony ----------
const CHORDS = {
  Am: { notes: [52, 57, 60, 64], root: 45 },
  F: { notes: [53, 57, 60, 65], root: 41 },
  C: { notes: [52, 55, 60, 64], root: 48 },
  G: { notes: [50, 55, 59, 62], root: 43 },
  E: { notes: [52, 56, 59, 64], root: 40 },
  Dm: { notes: [50, 53, 57, 62], root: 38 },
}
// dark until the part's DROP_BAR (Am Am F E), wide open after it (F C G Am)
const DARK = ['Am', 'Am', 'F', 'E']
const BRIGHT = ['F', 'C', 'G', 'Am']
const DROP_BAR = globalThis.__TL.DROP_BAR ?? 0
const progOf = (b) => (b < DROP_BAR ? DARK[((b % 4) + 4) % 4] : BRIGHT[(((b - DROP_BAR) % 4) + 4) % 4])
/** Calls fn for bars [from, to) with that bar's chord (the progression is global: bar n → PROG[n % 4]) */
function bars(from, to, fn) {
  for (let b = Math.floor(from); b < to; b++) fn(bar(b), CHORDS[progOf(b)], b)
}
const ARP = [0, 1, 2, 3, 2, 1, 2, 3]
function arp(from, to, { gain = 0.07, oct = 12, bright = 3500, every = 4 } = {}) {
  bars(from, to, (tb, ch) => {
    const steps = 4 * every
    for (let s = 0; s < steps; s++)
      pluck(mus, tb + (s * BAR) / steps, ch.notes[ARP[s % 8]] + oct, {
        gain: gain * (s % 4 === 0 ? 1 : 0.72),
        bright,
        pan: s % 2 ? 0.35 : -0.35,
      })
  })
}
function pad(from, to, o = {}) {
  bars(from, to, (tb, ch) => {
    for (const n of ch.notes)
      supersaw(mus, tb, BAR - 0.02, n, {
        gain: 0.07,
        attack: 0.08,
        release: 0.25,
        cutoff: 1300,
        sendAmt: 0.6,
        ...o,
      })
  })
}
function chords(from, to, o = {}) {
  bars(from, to, (tb, ch) => {
    for (const n of [...ch.notes, ch.notes[0] + 12])
      supersaw(mus, tb, BAR - 0.02, n, { release: 0.1, gain: 0.1, cutoff: 2400, ...o })
  })
}
function bassline(from, to, gain = 0.17, cutoff = 600) {
  bars(from, to, (tb, ch) => {
    for (let e = 0; e < 8; e++)
      bass(tb + (e * BEAT) / 2, BEAT / 2 - 0.03, ch.root + (e % 4 === 3 ? 12 : 0), gain, cutoff)
  })
}
const KICKS = []
function groove(from, to, { k = 0.7, claps = 0.22, hats = true } = {}) {
  for (let b = Math.round(from * 4); b < Math.round(to * 4); b++) {
    const t = bar(0) + b * BEAT
    kick(t, k)
    KICKS.push(t)
    if (claps && b % 2 === 1) clap(t, claps)
    if (hats) {
      hat(t + BEAT / 2, 0.1, b % 4 === 3)
      hat(t + BEAT / 4, 0.04, false, -0.3)
      hat(t + (3 * BEAT) / 4, 0.04, false, -0.3)
    }
  }
}
function melody(t0, notes, max, gain = 0.08) {
  for (const rep of [0, 16])
    for (const [b, n, d] of notes)
      if (rep + b < max) lead(t0 + (rep + b) * BEAT, d * BEAT - 0.03, n, gain)
}
const MEL = [
  [0, 72, 1],
  [1, 76, 0.5],
  [1.5, 79, 1.5],
  [3, 77, 1],
  [4, 79, 1.5],
  [5.5, 76, 0.5],
  [6, 74, 1],
  [7, 72, 1],
  [8, 76, 1.5],
  [9.5, 79, 0.5],
  [10, 84, 1.5],
  [11.5, 83, 0.5],
  [12, 81, 2],
  [14, 79, 1],
  [15, 76, 1],
]
/** The logo: impact, a lush Fmaj9 ringing out, a rising arpeggio */
function logoHit(t) {
  impact(t, 1.05)
  kick(t, 0.9)
  for (const n of [41, 53, 57, 60, 64, 67])
    supersaw(mus, t, 2.6, n, {
      gain: 0.06,
      attack: 0.01,
      release: 0.9,
      cutoff: (x) => 4200 - 3000 * smooth(t, DURATION, x),
      sendAmt: 0.7,
    })
  ;[65, 69, 72, 76, 79, 84].forEach((n, i) =>
    bell(mus, t + 0.5 + i * BEAT * 0.5, n, { gain: 0.04, decay: 1, pan: i % 2 ? 0.3 : -0.3 }),
  )
}
/** Approval: notification chime, the tap, the success chime */
const approveSfx = (t) => {
  click(t, 0.12, 2000)
  chime(t + 0.35, [76, 81, 88], 0.06, 0.08)
}
/** Light shimmer + app pops when an employee appears */
function reveal(t) {
  ;[72, 76, 79, 84, 88].forEach((n, i) =>
    bell(ui, t + 0.05 + i * 0.06, n, { gain: 0.022, decay: 0.6 }),
  )
  for (let i = 0; i < 6; i++) pop(t + 0.45 + i * 0.08, 0.025, 600 + i * 70, i < 3 ? -0.5 : 0.5)
}
/** AI image generation: a rising shimmer while it resolves */
function genSfx(t, dur = 1.4) {
  const len = Math.round(dur * SR)
  const i0 = idx(t)
  const bp = new Biquad('bp', 2000, 3)
  for (let k = 0; k < len; k++) {
    const u = k / len
    if ((k & 31) === 0) bp.set(1500 + 6000 * u)
    const y = bp.run(noise()) * Math.sin(Math.PI * u) * 0.05
    add(ui, i0 + k, y * (1 - 0.4 * Math.sin(u * 20)), y * (1 + 0.4 * Math.sin(u * 20)))
    add(send, i0 + k, y * 0.4, y * 0.4)
  }
}


// ---------- extra sounds for this cut ----------
/** Phone vibrating on a wooden counter: 2 buzzes */
function vibrate(t0, gain = 0.22) {
  for (const [s, d] of [
    [0, 0.42],
    [0.62, 0.42],
  ]) {
    const i0 = idx(t0 + s)
    const len = Math.round(d * SR)
    const lp = new Biquad('lp', 420, 2)
    for (let k = 0; k < len; k++) {
      const tt = k / SR
      const env = smooth(0, 0.02, tt) * (1 - smooth(d - 0.04, d, tt))
      const rattle = Math.sin(2 * Math.PI * 152 * tt) > 0.2 ? 1 : -0.6
      const y = lp.run(rattle * 0.6 + noise() * 0.4) * env * gain
      add(fx, i0 + k, y, y * 0.9)
    }
  }
}
/** Tape scrub: the transcript jumps forward */
function scrub(t0, dur = 0.42, gain = 0.07) {
  const i0 = idx(t0)
  const len = Math.round(dur * SR)
  const bp = new Biquad('bp', 800, 2.5)
  let ph = 0
  for (let k = 0; k < len; k++) {
    const u = k / len
    if ((k & 15) === 0) bp.set(600 + 3800 * u * u)
    ph += (220 + 1400 * u * u) / SR
    const y = (bp.run(noise()) * 0.7 + Math.sin(2 * Math.PI * ph) * 0.25) * Math.sin(Math.PI * u) * gain
    add(ui, i0 + k, y, y)
  }
}
/** Call ended: two short tones */
function hangup(t0, gain = 0.05) {
  for (const s of [0, 0.22]) {
    const i0 = idx(t0 + s)
    for (let k = 0; k < 0.14 * SR; k++) {
      const tt = k / SR
      const y = Math.sin(2 * Math.PI * 425 * tt) * smooth(0, 0.005, tt) * (1 - smooth(0.12, 0.14, tt)) * gain
      add(ui, i0 + k, y, y)
    }
  }
}
/** Room tone of the hardware store: low hum + air + a distant street */
function room(t0, t1, gain = 0.016) {
  const lp = new Biquad('lp', 900)
  const hp = new Biquad('hp', 80)
  for (let i = idx(t0); i < idx(t1); i++) {
    const tt = i / SR
    const env = smooth(t0, t0 + 0.3, tt) * (1 - smooth(t1 - 0.05, t1, tt))
    const y = (hp.run(lp.run(noise())) * 1.4 + Math.sin(2 * Math.PI * 60 * tt) * 0.12) * env * gain
    add(fx, i, y * (1 + 0.2 * Math.sin(tt * 0.7)), y * (1 - 0.2 * Math.sin(tt * 0.7)))
  }
}
/** Sub drop: a sine sweeping down, felt more than heard */
function sub(t0, gain = 0.5, dur = 1.6) {
  const i0 = idx(t0)
  let ph = 0
  for (let k = 0; k < dur * SR; k++) {
    const tt = k / SR
    ph += (34 + 70 * Math.exp(-tt * 5)) / SR
    const y = Math.sin(2 * Math.PI * ph) * Math.exp(-tt * 1.8) * gain
    add(drm, i0 + k, y, y)
  }
}
/** Hit for a hard cut: short impact + noise slap */
function slam(t, gain = 0.6) {
  impact(t, gain)
  kick(t, gain * 0.9)
  const i0 = idx(t)
  const hp = new Biquad('hp', 2500)
  for (let k = 0; k < 0.09 * SR; k++) {
    const y = hp.run(noise()) * Math.exp(-k / (0.02 * SR)) * gain * 0.25
    add(fx, i0 + k, y, y)
  }
}

/** A big floor tom: pitch drops from a punch to its note, a stick transient, room in the reverb */
function tom(t0, f = 110, gain = 0.5, pan = 0) {
  const i0 = idx(t0)
  let ph = 0
  const hp = new Biquad('hp', 1800)
  for (let k = 0; k < 0.55 * SR; k++) {
    const tt = k / SR
    ph += (f * (1 + 1.4 * Math.exp(-tt * 28))) / SR
    const body = Math.sin(2 * Math.PI * ph) * Math.exp(-tt * 6.5)
    const stick = hp.run(noise()) * Math.exp(-tt * 90) * 0.5
    const y = Math.tanh((body + stick) * 1.6) * gain
    add(drm, i0 + k, y * (1 - pan), y * (1 + pan))
    add(send, i0 + k, y * 0.35, y * 0.35)
  }
}
/** Crash: a long bright noise wash */
function crash(t0, gain = 0.12) {
  const i0 = idx(t0)
  const hp = new Biquad('hp', 5000)
  for (let k = 0; k < 1.8 * SR; k++) {
    const y = hp.run(noise()) * Math.exp(-(k / SR) * 2.4) * gain
    add(fx, i0 + k, y * 0.9, y * 1.1)
    add(send, i0 + k, y * 0.3, y * 0.3)
  }
}

/** Phone line under the call: hiss, a little hum, crackles */
function line(t0, t1, gain = 0.012) {
  const bp = new Biquad('bp', 1800, 0.6)
  for (let i = idx(t0); i < idx(t1); i++) {
    const tt = i / SR
    const env = smooth(t0, t0 + 0.15, tt) * (1 - smooth(t1 - 0.03, t1, tt))
    let y = bp.run(noise()) * gain + Math.sin(2 * Math.PI * 50 * tt) * gain * 0.15
    if (rnd() < 0.00012) y += noise() * gain * 14
    add(fx, i, y * env, y * env)
  }
}


// ---------- this cut: samples, gates, heavy instruments ----------
/** A recorded effect (sfx/<name>.mp3, ElevenLabs) dropped on the fx bus */
const SMP = {}
function sample(name, t, gain = 0.5, sendAmt = 0.15) {
  if (!SMP[name]) {
    const pcm = execFileSync(
      'ffmpeg',
      ['-v', 'error', '-i', join(SFX(), `${name}.mp3`), '-ac', '2', '-ar', String(SR), '-f', 'f32le', '-'],
      { maxBuffer: 64 << 20 },
    )
    SMP[name] = new Float32Array(pcm.buffer.slice(pcm.byteOffset, pcm.byteOffset + pcm.length))
  }
  const x = SMP[name]
  const i0 = idx(t)
  for (let k = 0; k < x.length / 2; k++) {
    add(fx, i0 + k, x[2 * k] * gain, x[2 * k + 1] * gain)
    add(send, i0 + k, x[2 * k] * gain * sendAmt, x[2 * k + 1] * gain * sendAmt)
  }
}
/** Silence the music (not the voice, not the hits) in [t0, t1): the breath before a slam */
const GATE = new Float32Array(N).fill(1)
function gate(t0, t1) {
  for (let i = idx(t0 - 0.02); i < idx(t1); i++) if (i >= 0 && i < N) GATE[i] = Math.min(GATE[i], 1 - smooth(t0 - 0.02, t0, i / SR))
}
/** Distorted bass: saw + sub through a hard drive, filter opening on each note */
function dbass(t0, dur, midi, gain = 0.16, cut = 700) {
  const f = mtof(midi)
  const flt = new Biquad('lp', cut, 1.4)
  const len = Math.round((dur + 0.04) * SR)
  const i0 = idx(t0)
  let p = 0
  let ps = 0
  for (let k = 0; k < len; k++) {
    const t = k / SR
    if ((k & 15) === 0) flt.set(180 + cut * Math.exp(-t * 9))
    const dt = f / SR
    p += dt
    if (p >= 1) p -= 1
    ps += dt
    const env = Math.min(1, t / 0.004) * (t > dur ? Math.exp(-(t - dur) / 0.015) : 1)
    const y = Math.tanh((flt.run(saw(p, dt)) * 1.4 + Math.sin(2 * Math.PI * ps) * 0.9) * 2.4) * env * gain
    add(mus, i0 + k, y)
  }
}
/** Half-time heavy groove for the attempts: kick on 1 and the "and" of 2, snare + clap on 3, 16th hats */
function darkGroove(from, to, { k = 0.85, sn = 0.3 } = {}) {
  bars(from, to, (tb, ch, b) => {
    for (const s of [0, 1.5, 2.75]) {
      kick(tb + s * BEAT, k)
      KICKS.push(tb + s * BEAT)
    }
    snare(tb + 2 * BEAT, sn)
    clap(tb + 2 * BEAT, sn * 0.8, 0.4)
    for (let h = 0; h < 16; h++) hat(tb + (h * BEAT) / 4, h % 4 === 2 ? 0.07 : 0.035, h === 14 && b % 2 === 1, h % 2 ? 0.25 : -0.25)
    // the bass rides 8ths, octave on the off-beats
    for (let e = 0; e < 8; e++) dbass(tb + (e * BEAT) / 2, BEAT / 2 - 0.04, ch.root + (e % 2 ? 12 : 0), 0.15, e % 2 ? 1100 : 700)
    // a dark stab on 1 and on the "and" of 3
    for (const s of [0, 2.5])
      for (const n of ch.notes) supersaw(mus, tb + s * BEAT, 0.18, n, { gain: 0.05, attack: 0.004, release: 0.12, cutoff: 2200, sendAmt: 0.3 })
  })
}
const rollInto = (t, len = 1, top = 0.15, n = 8) => {
  for (let s = 0; s < n; s++) snare(t - len + (s * len) / n, 0.02 + top * (s / (n - 1)) ** 2)
}
/** The slam on a refusal: the music breathes in, then everything hits */
function refusal(t, big = 1) {
  gate(t - 0.25, t)
  slam(t, 0.9 * big)
  sub(t, 0.55 * big, 1.8)
  crash(t, 0.1 * big)
  sample('slam', t, 0.55 * big)
  sample('braam', t, 0.5 * big, 0.25)
  sample('error', t + 0.05, 0.3 * big)
}
/** A new attempt: whip in, a hit, a tom */
function attempt(t, i) {
  sample('whip', t - 0.18, 0.5)
  sample('hit', t, 0.55)
  slam(t, 0.45)
  tom(t, [110, 98, 82.4][i], 0.45)
}

/** Clock tick (the 11 seconds) */
function tick(t0, gain = 0.06, f = 2400) {
  const bp = new Biquad('bp', f, 6)
  const i0 = idx(t0)
  for (let k = 0; k < 0.04 * SR; k++) {
    const y = bp.run(noise()) * Math.exp(-(k / SR) * 160) * gain * 4
    add(ui, i0 + k, y * 0.8, y)
  }
}
/** Cash register-ish: two bright bells and a pop */
const coin = (t) => {
  bell(ui, t, 88, { gain: 0.05, decay: 0.5 })
  bell(ui, t + 0.07, 95, { gain: 0.04, decay: 0.6 })
  pop(t, 0.05, 1200)
}


export function finish(name = "soundtrack.wav") {
// ---------- delay (ping-pong, dotted 8th) ----------
{
  const d = Math.round(BEAT * 0.75 * SR)
  const lp = [new Biquad('lp', 3200), new Biquad('lp', 3200)]
  for (let i = d; i < N; i++) {
    dly[0][i] += lp[0].run(dly[1][i - d]) * 0.4
    dly[1][i] += lp[1].run(dly[0][i - d]) * 0.4
  }
}
// ---------- reverb (Freeverb) ----------
function freeverb(inL, inR, { room = 0.86, damp = 0.3 } = {}) {
  const sc = SR / 44100
  const combs = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617]
  const alls = [556, 441, 341, 225]
  const chan = (input, spread) => {
    const out = new Float32Array(N)
    const cs = combs.map((n) => ({
      buf: new Float32Array(Math.round((n + spread) * sc)),
      i: 0,
      f: 0,
    }))
    const as = alls.map((n) => ({ buf: new Float32Array(Math.round((n + spread) * sc)), i: 0 }))
    for (let k = 0; k < N; k++) {
      const x = input[k] * 0.015
      let y = 0
      for (const c of cs) {
        const o = c.buf[c.i]
        c.f = o * (1 - damp) + c.f * damp
        c.buf[c.i] = x + c.f * room
        c.i = (c.i + 1) % c.buf.length
        y += o
      }
      for (const a of as) {
        const o = a.buf[a.i]
        a.buf[a.i] = y + o * 0.5
        a.i = (a.i + 1) % a.buf.length
        y = o - y
      }
      out[k] = y
    }
    return out
  }
  return [chan(inL, 0), chan(inR, 23)]
}
const [revL, revR] = freeverb(send[0], send[1])

// ---------- voices ----------
/** A take as mono PCM at SR, time-stretched with atempo */
function load(id, tempo) {
  const pcm = execFileSync(
    'ffmpeg',
    ['-v', 'error', '-i', join(AUDIO, `${id}.mp3`), '-af', `atempo=${tempo}`, '-ac', '1', '-ar', String(SR), '-f', 'f32le', '-'],
    { maxBuffer: 256 << 20 },
  )
  return Float32Array.from(new Float32Array(pcm.buffer, pcm.byteOffset, pcm.length / 4))
}
/** RMS of the voiced parts to a fixed target */
function level(x, target) {
  let sum = 0
  let n = 0
  for (const v of x)
    if (Math.abs(v) > 0.01) {
      sum += v * v
      n++
    }
  const g = target / Math.sqrt(sum / n)
  for (let i = 0; i < x.length; i++) x[i] *= g
  return x
}
/** The other end of a phone line: 300–3400 Hz, a little crunch */
function phone(x) {
  const hp1 = new Biquad('hp', 320)
  const hp2 = new Biquad('hp', 320)
  const lp1 = new Biquad('lp', 3300)
  const lp2 = new Biquad('lp', 3300)
  const pk = new Biquad('bp', 1700, 1.2)
  for (let i = 0; i < x.length; i++) {
    const y = lp2.run(lp1.run(hp2.run(hp1.run(x[i]))))
    x[i] = Math.tanh((y + pk.run(y) * 0.6) * 2.2) * 0.6
  }
  return x
}
/** Talkia's side of the recording: clean, a touch of low cut */
function clean(x) {
  const hp = new Biquad('hp', 110)
  for (let i = 0; i < x.length; i++) x[i] = hp.run(x[i])
  return x
}
const voice = new Float32Array(N)
for (const l of LINES) {
  let x = load(l.id, l.tempo ?? 1)
  if (l.who === 'carlos') x = level(phone(x), 0.1)
  else if (l.who === 'sofia') x = level(phone(x), 0.1)
  else x = level(clean(x), 0.125)
  const i0 = idx(l.at)
  for (let k = 0; k < x.length && i0 + k < N; k++) voice[i0 + k] += x[k]
}
// voice envelope (fast attack, slow release) drives the ducking
const vEnv = new Float32Array(N)
{
  let e = 0
  const att = Math.exp(-1 / (0.01 * SR))
  const rel = Math.exp(-1 / (0.35 * SR))
  for (let i = 0; i < N; i++) {
    const x = Math.abs(voice[i])
    e = x > e ? att * e + (1 - att) * x : rel * e + (1 - rel) * x
    vEnv[i] = e
  }
}

// ---------- sidechain pump ----------
const pump = new Float32Array(N).fill(1)
for (const tk of KICKS) {
  const i0 = idx(tk)
  for (let k = 0; k < BEAT * SR; k++) {
    const g = 1 - 0.6 * (1 - smooth(0, 0.4, k / SR))
    if (i0 + k < N) pump[i0 + k] = Math.min(pump[i0 + k], g)
  }
}

// ---------- mix ----------
const master = [new Float32Array(N), new Float32Array(N)]
const hpf = [new Biquad('hp', 28), new Biquad('hp', 28)]
let peak = 0
for (let i = 0; i < N; i++) {
  const duck = 1 - 0.45 * clamp(vEnv[i] / 0.08, 0, 1)
  for (let c = 0; c < 2; c++) {
    const m =
      ((mus[c][i] + dly[c][i] * 0.45) * pump[i] +
      drm[c][i] * 0.9) * GATE[i] +
      fx[c][i] +
      (c ? revR : revL)[i] * 0.85
    master[c][i] = hpf[c].run(Math.tanh(m * 1.1) * 0.74 * duck + ui[c][i]) + voice[i]
    peak = Math.max(peak, Math.abs(master[c][i]))
  }
}
const norm = 0.93 / peak
const fadeFrom = idx(DURATION - (globalThis.__TL.FADE ?? 1.5))

const wav = Buffer.alloc(44 + N * 4)
wav.write('RIFF', 0)
wav.writeUInt32LE(36 + N * 4, 4)
wav.write('WAVEfmt ', 8)
wav.writeUInt32LE(16, 16)
wav.writeUInt16LE(1, 20)
wav.writeUInt16LE(2, 22)
wav.writeUInt32LE(SR, 24)
wav.writeUInt32LE(SR * 4, 28)
wav.writeUInt16LE(4, 32)
wav.writeUInt16LE(16, 34)
wav.write('data', 36)
wav.writeUInt32LE(N * 4, 40)
for (let i = 0; i < N; i++) {
  const f = i > fadeFrom ? 1 - (i - fadeFrom) / (N - fadeFrom) : 1
  for (let c = 0; c < 2; c++)
    wav.writeInt16LE(Math.round(clamp(master[c][i] * norm * f, -1, 1) * 32767), 44 + i * 4 + c * 2)
}
mkdirSync(join(DIR, 'out'), { recursive: true })
writeFileSync(join(DIR, 'out', name), wav)
console.log(`wrote out/${name} (norm ${norm.toFixed(2)})`)
}
export { mus, drm, fx, ui, send, dly, KICKS, CHORDS, SR, add, idx, smooth, supersaw, pluck, bell, lead, bass, kick, clap, snare, hat, impact, riser, whoosh, pop, click, typing, chime, bars, arp, pad, chords, bassline, groove, melody, MEL, logoHit, approveSfx, reveal, genSfx, vibrate, scrub, hangup, room, sub, slam, tom, crash, line, sample, gate, dbass, darkGroove, rollInto, refusal, attempt, tick, coin }
