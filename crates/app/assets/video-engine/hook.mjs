// `node --import <video-studio>/engine/hook.mjs …`: lets Node code of a video import the engine as the browser does,
// with the absolute path /engine/… (e.g. a music.mjs: await import('/engine/sound.mjs')). The studio and render.mjs
// run every music.mjs with it.
import { register } from 'node:module'

register('./resolve.mjs', import.meta.url)
