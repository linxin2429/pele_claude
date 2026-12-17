declare module 'claude-code' {
  interface PluginState {
    'pele-mermaid': {
      view: 'fit' | 'readable'
      numbers: {
        first: number
        resume?: {
          shown: boolean
          nextId: number
          items: [string, { id: number, choice: boolean | null }][]
          theme?: { current: string, custom: unknown[] }
        }
      }
    }
  }
}
