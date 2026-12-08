// Resolve hook (registered by hook.mjs): /engine/<file> → this folder.
const ENGINE = new URL('./', import.meta.url)

export async function resolve(specifier, context, next) {
  if (specifier.startsWith('/engine/')) return { url: new URL(specifier.slice('/engine/'.length), ENGINE).href, shortCircuit: true }
  return next(specifier, context)
}
