// Browser engine for every video (served by the studio at /engine/engine.js). Size: set window.VIDEO_SIZE = [w, h] in
// a classic <script> before the module that imports this (default 16:9, 1920×1080). It has:
// math and easings, the keyframed camera, text effects (decode, chaos), data-a animations, WebGL backgrounds
// (stars, mist with flowers, sky → field) and the rain of digits. Everything is a pure function of t.
// No brand in here: faces, icons and logos live in each repo (e.g. employees: frontend/video/shared/brand.js).

export const [W, H] = globalThis.VIDEO_SIZE ?? [1920, 1080]
export const CX = W / 2
export const CY = H / 2
export const $ = (id) => document.getElementById(id)
// ---------- math ----------
export const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x))
export const lerp = (a, b, u) => a + (b - a) * u
export const outExpo = (u) => (u >= 1 ? 1 : u <= 0 ? 0 : 1 - 2 ** (-10 * u))
export const outCubic = (u) => 1 - (1 - clamp(u)) ** 3
export const outQuint = (u) => 1 - (1 - clamp(u)) ** 5
export const inOut = (u) => {
  u = clamp(u)
  return u < 0.5 ? 4 * u * u * u : 1 - (-2 * u + 2) ** 3 / 2
}
export const smooth = (a, b, x) => {
  const u = clamp((x - a) / (b - a))
  return u * u * (3 - 2 * u)
}
export const spring = (u, k = 7.5, z = 0.42) => (u <= 0 ? 0 : 1 - Math.exp(-z * k * u) * Math.cos(k * u))
export const ramp = (t, t0, d) => clamp((t - t0) / d)
export const hash = (n) => {
  const x = Math.sin(n * 127.1 + 311.7) * 43758.5453
  return x - Math.floor(x)
}
export const shake = (t, t0, amp = 10, f = 30) => {
  const lt = t - t0
  if (lt < 0 || lt > 0.8) return [0, 0]
  const d = Math.exp(-lt * 6.5) * amp
  return [Math.sin(lt * f * 6.1) * d, Math.cos(lt * f * 5.3) * d]
}
export const punch = (t, t0, amt = 0.05) => (t < t0 ? 1 : 1 + amt * Math.exp(-(t - t0) * 9))
export const vis = (el, on) => (el.style.display = on ? '' : 'none')
export const blurF = (b) => (b > 0.25 ? `blur(${b.toFixed(1)}px)` : 'none')
export const money = (n) => '$' + Math.round(n).toLocaleString('es-CO').replace(/,/g, '.')

// ---------- glyphs ----------
export const CHECK = (c = '#fff', s = 34) => `<svg viewBox="0 0 24 24" width="${s}" height="${s}" fill="none" stroke="${c}" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12.5l4.5 4.5L19 7.5"/></svg>`
export const PHONE = (c = '#34c759', s = 34) => `<svg viewBox="0 0 24 24" width="${s}" height="${s}"><path fill="${c}" d="M6.6 3.6c.6-.6 1.5-.5 2 .2l2 2.9c.4.6.3 1.4-.2 1.9L9.2 9.8a10.6 10.6 0 0 0 5 5l1.2-1.2c.5-.5 1.3-.6 1.9-.2l2.9 2c.7.5.8 1.4.2 2l-1.5 1.5c-1 1-2.6 1.3-3.9.7A18 18 0 0 1 4.4 8.9c-.6-1.3-.3-2.9.7-3.9Z"/></svg>`
export const POINTER = `<svg viewBox="0 0 28 28" width="96" height="96"><path d="M7 3.5v19.2l4.7-4.4 3.2 7 3.3-1.4-3.1-6.9h6.6L7 3.5Z" fill="#fff" stroke="#111" stroke-width="1.6" stroke-linejoin="round"/></svg>`

// ---------- camera ----------
export function focusOf(root, f) {
  if (typeof f[0] === 'number') return f
  const [sel, fx = 0.5, fy = 0.5] = f
  let el = root.querySelector(sel)
  if (!el || !el.offsetParent) return null
  const w = el.offsetWidth
  const h = el.offsetHeight
  let x = 0
  let y = 0
  while (el && el !== root) {
    x += el.offsetLeft
    y += el.offsetTop
    el = el.offsetParent
  }
  return [x + w * fx, y + h * fy]
}
/** Keyframed camera (from Blokay's land.html): each key moves to scale `s`, focus `f`, roll `r` from `t` over `d` */
export function camera(t, root, keys) {
  let st = null
  for (const k of keys) {
    if (st && t < k.t) break
    const f = (typeof k.f === 'function' ? k.f() : focusOf(root, k.f)) ?? (st ? [st.x, st.y] : [CX, CY])
    const tgt = { s: k.s, x: f[0], y: f[1], r: k.r ?? 0 }
    if (!st) {
      st = tgt
      continue
    }
    const u = clamp((t - k.t) / (k.d ?? 0.6))
    const e = k.e === 'snap' ? outExpo(u) : k.e === 'spring' ? spring(u, 9, 0.5) : inOut(u)
    st = { s: lerp(st.s, tgt.s, e), x: lerp(st.x, tgt.x, e), y: lerp(st.y, tgt.y, e), r: lerp(st.r, tgt.r, e) }
  }
  // never still: a slow breath and a handheld float
  st.s *= 1 + 0.012 * Math.sin(t * 0.9)
  st.x += Math.sin(t * 0.73) * 6 + Math.sin(t * 1.9) * 2
  st.y += Math.cos(t * 0.57) * 6 + Math.cos(t * 2.3) * 1.5
  st.r += Math.sin(t * 0.41) * 0.25
  return st
}
/** Keeps the camera from pushing `top` (world y) above the captions' band (screen y `min`) */
export const guard = (c, top, min = 440) => {
  c.y = Math.min(c.y, top + (CY - min) / c.s)
  return c
}
export const shoot = (el, c) => {
  el.style.transformOrigin = '0 0'
  el.style.transform = `translate(${CX}px,${CY}px) rotate(${c.r.toFixed(3)}deg) scale(${c.s.toFixed(4)}) translate(${(-c.x).toFixed(1)}px,${(-c.y).toFixed(1)}px)`
}
export const parallax = (el, c, k = 0.14, base = 1.08) => {
  const s = base * (1 + (c.s - 1) * 0.3)
  el.style.transformOrigin = '0 0'
  el.style.transform = `translate(${CX}px,${CY}px) rotate(${(c.r * 0.5).toFixed(3)}deg) scale(${s.toFixed(4)}) translate(${(-(CX + (c.x - CX) * k)).toFixed(1)}px,${(-(CY + (c.y - CY) * k)).toFixed(1)}px)`
}
/** A point of the camera's world on the screen */
export const toScreen = (c, x, y) => {
  const a = (c.r * Math.PI) / 180
  const dx = (x - c.x) * c.s
  const dy = (y - c.y) * c.s
  return [CX + dx * Math.cos(a) - dy * Math.sin(a), CY + dx * Math.sin(a) + dy * Math.cos(a)]
}

// ---------- text effects ----------
export const GLY = 'ABCDEFGHJKLMNPQRSTUVWXYZabcdefghkmnpqrstuvwxyz0123456789#%&*+=<>/'
export const dec = (text, t0, dur, seed = 1) =>
  `<span class="dc">${Array.from(text, (c, i) => `<i data-r="${(t0 + hash(i * 3.7 + seed) * dur).toFixed(3)}" data-c="${c}">${c}</i>`).join('')}</span>`
export const chaos = (text, t0, t1) => `<span class="ch" data-t0="${t0}" data-t1="${t1}">${Array.from(text, (c) => `<i data-c="${c}">${c}</i>`).join('')}</span>`

export const ANIMS = {
  rise: (e, el) => ({ opacity: e, translate: `0 ${(1 - e) * +(el.dataset.y ?? 40)}px`, filter: blurF((1 - e) * 12) }),
  pop: (e, el, u) => ({ opacity: clamp(u * 4), scale: 0.6 + 0.4 * spring(u * 1.6), filter: blurF((1 - e) * 8) }),
  thud: (e, el, u) => ({ opacity: clamp(u * 8), scale: 1.16 - 0.16 * spring(u * 1.4, 9, 0.55) }),
  fade: (e) => ({ opacity: e }),
}
export function animate(root, t) {
  for (const el of root.querySelectorAll('[data-a]')) {
    const u = clamp((t - +el.dataset.t) / +(el.dataset.d ?? 0.6))
    const st = ANIMS[el.dataset.a](outExpo(u), el, u)
    for (const k in st) el.style[k] = st[k]
  }
  for (const el of root.querySelectorAll('[data-vis]')) {
    const [t0, t1] = el.dataset.vis.split(',').map(Number)
    el.style.display = t >= t0 && t < t1 ? '' : 'none'
  }
  for (const el of root.querySelectorAll('.dc i')) {
    const r = +el.dataset.r
    const c = el.dataset.c
    if (c === ' ') continue
    if (t < r - 0.12) el.style.opacity = 0
    else if (t < r) {
      el.style.opacity = 0.55
      el.textContent = GLY[Math.floor(t * 40 + r * 97) % GLY.length]
    } else {
      el.style.opacity = 1
      el.textContent = c
    }
  }
  for (const ch of root.querySelectorAll('.ch')) {
    const t0 = +ch.dataset.t0
    const t1 = +ch.dataset.t1
    ch.querySelectorAll('i').forEach((el, k) => {
      const done = t >= t1 + k * 0.025
      el.style.opacity = t < t0 ? 0 : 1
      el.textContent = done ? el.dataset.c : GLY[Math.floor(t * 34 + k * 13) % GLY.length]
    })
  }
  for (const el of [...root.querySelectorAll('[data-grow]')].reverse()) {
    const [t0, d] = el.dataset.grow.split(',').map(Number)
    const e = outExpo(clamp((t - t0) / d))
    el.style.height = ''
    if (e < 0.999) el.style.height = `${el.offsetHeight * e}px`
    el.style.opacity = clamp((t - t0) / (d * 0.5))
  }
}
/** Grows in (height), then its content rises */
export const grow = (t0, html, d = 0.45, cls = '') => `<div class="grow ${cls}" data-grow="${t0},${d}"><div data-a="rise" data-t="${t0 + 0.05}" data-d=".55" data-y="26">${html}</div></div>`

// ---------- WebGL backgrounds ----------
export const GLSL_LIB = `#version 300 es
precision highp float;
out vec4 o;
uniform vec2 R;
uniform float t;
float hash(vec2 p){p=fract(p*vec2(123.34,456.21));p+=dot(p,p+45.32);return fract(p.x*p.y);}
float noise(vec2 p){vec2 i=floor(p),f=fract(p);f=f*f*(3.-2.*f);
  return mix(mix(hash(i),hash(i+vec2(1,0)),f.x),mix(hash(i+vec2(0,1)),hash(i+1.),f.x),f.y);}
float fbm(vec2 p){float a=.5,s=0.;for(int i=0;i<6;i++){s+=a*noise(p);p=p*2.03+vec2(1.7,9.2);a*=.5;}return s;}
float fbm3(vec2 p){float a=.5,s=0.;for(int i=0;i<3;i++){s+=a*noise(p);p=p*2.03+vec2(1.7,9.2);a*=.5;}return s;}
`
export function GL(canvas, body) {
  const gl = canvas.getContext('webgl2', { preserveDrawingBuffer: true, antialias: false, alpha: false })
  const sh = (type, src) => {
    const s = gl.createShader(type)
    gl.shaderSource(s, src)
    gl.compileShader(s)
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) console.error(gl.getShaderInfoLog(s))
    return s
  }
  const p = gl.createProgram()
  gl.attachShader(p, sh(gl.VERTEX_SHADER, '#version 300 es\nin vec2 a;void main(){gl_Position=vec4(a,0,1);}'))
  gl.attachShader(p, sh(gl.FRAGMENT_SHADER, GLSL_LIB + body))
  gl.linkProgram(p)
  gl.useProgram(p)
  const b = gl.createBuffer()
  gl.bindBuffer(gl.ARRAY_BUFFER, b)
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW)
  gl.enableVertexAttribArray(0)
  gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0)
  const loc = {}
  return (u) => {
    gl.viewport(0, 0, W, H)
    u.R = [W, H]
    for (const k in u) {
      const l = (loc[k] ??= gl.getUniformLocation(p, k))
      const v = u[k]
      if (Array.isArray(v)) v.length === 2 ? gl.uniform2f(l, ...v) : gl.uniform3f(l, ...v)
      else gl.uniform1f(l, v)
    }
    gl.drawArrays(gl.TRIANGLES, 0, 3)
  }
}

// I · night: stars, orbit rings, a cold glow behind the stack that turns red on the slam
export const makeStars = (cv) => GL(
  cv,
  `uniform float glow, red, fade;
void main(){
  vec2 p=gl_FragCoord.xy, c=vec2(R.x*.5,R.y*.42);
  vec3 col=vec3(.008,.009,.016);
  for(int L=0;L<3;L++){
    float s=46.+float(L)*38.;
    vec2 q=(p+vec2(t*(5.+float(L)*7.),t*(3.+float(L)*4.)))/s; vec2 id=floor(q); vec2 f=fract(q)-.5;
    float h=hash(id+float(L)*17.3);
    if(h>.8){ vec2 off=vec2(hash(id+3.1),hash(id+7.7))-.5; float d=length(f-off*.7)*s;
float tw=.5+.5*sin(t*(1.3+h*4.)+h*50.); float b=(h-.8)/.2;
col+=vec3(.9,.93,1.)*smoothstep(1.7,0.,d)*tw*b*(.55+.25*float(L)); }
  }
  vec2 d=(p-c); float r=length(d); float ang=atan(d.y,d.x);
  for(int i=0;i<6;i++){ float rr=300.+float(i)*190.;
    float ln=exp(-abs(r-rr)*.7)+.25*exp(-abs(r-rr)*.06);
    float sh=.25+.75*pow(.5+.5*sin(ang*2.+t*.6+float(i)*1.7),4.);
    col+=vec3(.82,.88,1.)*ln*.08*sh; }
  vec2 g=(p-c)/vec2(560.,620.); float gl=exp(-dot(g,g));
  col+=vec3(.16,.5,1.)*gl*glow*.3;
  col+=vec3(1.,.08,.05)*gl*red*.6 + vec3(.5,0.,0.)*red*.16;
  col*=1.-.5*pow(length((p-R*.5)/R),2.)*1.4;
  col+=(hash(p+fract(t)*91.)-.5)*.014;
  o=vec4(col*fade,1);
}`,
)

// V / VI · a light, misty field of flowers with floating particles (Blokay's act II)
export const makeMist = (cv) => GL(
  cv,
  `uniform float warm, cam;
vec3 pal(float h){
  if(h<.5) return vec3(.97,.96,.93);
  if(h<.66) return vec3(.94,.68,.75);
  if(h<.74) return vec3(.84,.40,.50);
  if(h<.86) return vec3(.98,.90,.62);
  if(h<.92) return vec3(.84,.78,.93);
  return vec3(.96,.82,.78);
}
vec4 layer(vec2 p, float top, float amp, float cs, float bl, float sd, float dens){
  float edge=top+amp*(fbm3(vec2(p.x/420.+sd,sd))-.5)*2.4+amp*.9*(fbm3(vec2(p.x/(40.+bl*3.)+sd,sd*2.))-.5);
  float m=smoothstep(edge+bl+3.,edge-bl-3.,p.y);
  float n=fbm3(p/vec2(60.+bl*4.,40.+bl*4.)+sd);
  vec3 col=mix(vec3(.13,.19,.10),vec3(.40,.49,.28),n);
  float st=fbm3(vec2(p.x/(9.+bl*2.),p.y/(40.+bl*3.))+sd);
  col*=.86+.28*st;
  col=mix(col,vec3(.52,.58,.36),smoothstep(.55,.85,fbm3(p/(22.+bl*2.)+sd*3.))*.4);
  vec2 q=p/cs; vec2 i0=floor(q);
  for(int j=-1;j<=1;j++)for(int i=-1;i<=1;i++){
    vec2 id=i0+vec2(i,j); float h=hash(id+sd);
    if(h>dens) continue;
    vec2 ct=(id+.5+(vec2(hash(id+sd+1.),hash(id+sd+2.))-.5)*.7)*cs;
    float rad=cs*(.16+.2*hash(id+sd+3.));
    vec2 dv=(p-ct)*vec2(1.,1.35);
    float d=length(dv);
    float a=smoothstep(rad+bl,rad-bl,d);
    float fl=noise(dv/(1.6+bl*.45)+id*3.1);
    a*=1.-.25*fl*step(bl,7.);
    a*=smoothstep(edge+cs*.2,edge-cs*.3,ct.y);
    vec3 fc=pal(hash(id+sd+4.));
    fc*=.9+.14*smoothstep(rad,0.,d);
    col=mix(col,fc,a*.95);
  }
  return vec4(col,m);
}
void main(){
  vec2 f=gl_FragCoord.xy; float y=f.y/R.y;
  vec3 sky=mix(vec3(.905,.905,.89),vec3(.972,.972,.965),smoothstep(.12,.85,y));
  sky+=vec3(.02)*exp(-pow((f.x-R.x*.5)/700.,2.));
  vec3 col=sky;
  vec4 L;
  L=layer(f+vec2(cam*.25+t*2.,0.),R.y*.31,30.,13.,2.2,1.,.38);  col=mix(col,mix(L.rgb,sky,.6),L.a);
  L=layer(f+vec2(cam*.45+t*4.,0.),R.y*.25,44.,22.,3.,7.,.36); col=mix(col,mix(L.rgb,sky,.36),L.a);
  float mist=fbm(f/vec2(520.,110.)+vec2(t*.04,0.));
  col=mix(col,vec3(.955,.955,.948),mist*.55*smoothstep(R.y*.12,R.y*.26,f.y)*(1.-smoothstep(R.y*.28,R.y*.55,f.y)));
  L=layer(f+vec2(cam*.7+t*7.,0.),R.y*.17,54.,38.,2.6,13.,.36);  col=mix(col,mix(L.rgb,sky,.12),L.a);
  L=layer(f+vec2(cam*1.+t*11.,0.),R.y*.09,64.,70.,8.,21.,.32);   col=mix(col,L.rgb,L.a);
  L=layer(f+vec2(cam*1.5+t*16.,-40.),R.y*.0,80.,150.,30.,33.,.3); col=mix(col,L.rgb*1.04,L.a*.92);
  for(int k=0;k<3;k++){
    float s=90.+float(k)*70.; float sp=10.+float(k)*14.;
    vec2 q=(f+vec2(-t*sp*.6-cam*(.3+.4*float(k)),-t*sp))/s; vec2 id=floor(q);
    float h=hash(id+float(k)*5.1);
    if(h>.55){ vec2 c=(id+.5+(vec2(hash(id+1.3),hash(id+8.1))-.5)*.8)*s;
c+=vec2(sin(t*.8+h*30.)*10.,0.);
float r=1.5+float(k)*1.6+h*2.; float bl=.6+float(k)*1.6;
float d=length(q*s-c);
col=mix(col,vec3(1.),smoothstep(r+bl,r-bl,d)*(.55+.3*float(k))); }
  }
  col=mix(col,col*vec3(1.04,.98,.9)+vec3(.03,.015,0.),warm);
  col*=1.-.18*pow(length((f-R*.5)/R),2.)*2.;
  col+=(hash(f+fract(t)*77.)-.5)*.018;
  o=vec4(col,1);
}`,
)

// III / IV · sunny sky over a hill → the camera tilts down to a windy field (Blokay's act IV)
export const makeSky = (cv) => GL(
  cv,
  `uniform float tilt;
void main(){
  vec2 f=gl_FragCoord.xy; float x=f.x,y=f.y; float cx=R.x*.5;
  float hz=mix(330.,1060.,tilt);
  float hill=mix(300.,0.,tilt)*max(0.,1.-pow((x-cx-60.)/(R.x*.8),2.));
  float H=hz+hill;
  float sy=(y-hz)/R.y+tilt*.3;
  vec3 skyc=mix(vec3(.80,.88,.95),vec3(.24,.50,.88),smoothstep(-.05,.9,sy));
  vec2 cp=vec2(x/R.x*1.3+t*.018,sy*2.6);
  float base=fbm(cp*vec2(1.,1.7));
  float dn=smoothstep(.47,.74,base+.22*(fbm(cp*3.3+4.)-.5))*smoothstep(-.02,.15,sy);
  float lit=fbm((cp+vec2(0.,-.05))*vec2(1.,1.7));
  float sh=clamp((base-lit)*5.+.62,0.,1.);
  vec3 cc=mix(vec3(.66,.70,.76),vec3(1.,.995,.98),sh);
  vec3 col=mix(skyc,cc,dn);
  float mt=hz+(20.+300.*max(0.,fbm3(vec2(x/500.,2.))-.32)+40.*fbm3(vec2(x/140.,5.)))*tilt;
  vec3 haze=vec3(.74,.81,.80);
  if(y<mt+4.){ float hm=smoothstep(mt+4.,mt-2.,y);
    vec3 mc=mix(vec3(.50,.60,.55),haze,.45+.3*fbm3(vec2(x/180.,y/90.)));
    col=mix(col,mc,hm*tilt); }
  if(y<H+2.){
    float dd=max(H-y,.5);
    float z=1./dd;
    vec2 g=vec2((x-cx)*z*3.,log(dd)*2.6);
    float n1=fbm(vec2(g.x*1.2,g.y*1.6-t*.9));
    float n2=fbm3(vec2(g.x*5.,g.y*7.-t*1.4));
    vec3 grass=mix(vec3(.17,.33,.07),vec3(.58,.74,.22),n1*1.05);
    grass=mix(grass,vec3(.78,.86,.35),smoothstep(.62,.8,n2)*.35);
    float sw=sin(x/55.+t*2.2+y/40.)*.7;
    float bl=noise(vec2(x/2.6+sw*3.,y/24.));
    grass*=.78+.38*bl*smoothstep(8.,240.,dd);
    vec2 fq=vec2(x/(6.+dd*.06),y/(5.+dd*.05)); vec2 fid=floor(fq);
    float fh=hash(fid);
    if(fh>.985&&dd>30.){ grass=mix(grass,mix(vec3(.98,.55,.2),vec3(1.,.95,.9),hash(fid+2.)),smoothstep(.5,.2,length(fract(fq)-.5))*.9); }
    if(tilt<.5){ float cs=4.+dd*.09; vec2 hq=vec2(x,y)/cs; vec2 hid=floor(hq); float fl=hash(hid+9.);
if(fl>.9&&dd>16.){ float a=smoothstep(.42,.12,length(fract(hq)-.5-(vec2(hash(hid+1.),hash(hid+2.))-.5)*.3));
  grass=mix(grass,mix(vec3(.98,.97,.95),vec3(.95,.72,.8),step(.6,hash(hid+4.))),a*.85*(1.-tilt*2.)); } }
    grass=mix(haze*.98,grass,smoothstep(0.,mix(30.,160.,tilt),dd));
    col=mix(col,grass,smoothstep(H+2.,H-1.5,y));
  }
  col*=1.-.22*pow(length((f-R*.5)/R),2.)*2.;
  col+=(hash(f+fract(t)*55.)-.5)*.016;
  o=vec4(col,1);
}`,
)

// II · rain of digits (2D canvas) that show through in drifting patches
export const vnoise = (x, y) => {
  const xi = Math.floor(x)
  const yi = Math.floor(y)
  const xf = x - xi
  const yf = y - yi
  const h = (a, b) => hash(a * 15.7 + b * 71.3)
  const s = (u) => u * u * (3 - 2 * u)
  const a = lerp(h(xi, yi), h(xi + 1, yi), s(xf))
  const b = lerp(h(xi, yi + 1), h(xi + 1, yi + 1), s(xf))
  return lerp(a, b, s(yf))
}
export function drawRain(ctx, t, { dens = 0.3, alpha = 1, tint = [255, 255, 255], speed = 1 } = {}) {
  ctx.clearRect(0, 0, W, H)
  ctx.font = '500 24px Inter'
  ctx.textAlign = 'center'
  const cw = 26
  const rh = 30
  for (let c = 0; c < W / cw + 1; c++) {
    const sp = (0.6 + hash(c * 1.3) * 1.4) * speed
    const off = t * sp * 3
    const fo = off % 1
    for (let r = -1; r < H / rh + 1; r++) {
      const row = r - Math.floor(off)
      const m = vnoise(c / 5.5, (r + off) / 4.5 - t * 0.25)
      const v = (m - (1 - dens)) / 0.18
      if (v <= 0) continue
      const a = clamp(v) * alpha * (0.35 + 0.65 * hash(c * 7.1 + row * 3.3))
      const ch = '0123456789$'[Math.floor(hash(c * 13.1 + row * 7.7 + Math.floor(t * 6 * hash(c + row))) * 11)]
      ctx.fillStyle = `rgba(${tint[0]},${tint[1]},${tint[2]},${a.toFixed(3)})`
      ctx.fillText(ch, c * cw + 13, (r + fo) * rh + 22)
    }
  }
}
