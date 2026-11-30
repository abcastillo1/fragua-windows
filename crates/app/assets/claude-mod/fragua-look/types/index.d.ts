export type OpenRows = string[]

declare module 'claude-code' {
  interface PluginState {
    'fragua-look': { open: Shaped<OpenRows> }
  }
}
