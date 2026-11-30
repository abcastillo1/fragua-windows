import { atom, read, update } from 'claude-code'
import type { Register } from 'claude-code'

// Fragua's palette (crates/app/src/theme.rs), so Claude Code matches the app around it.
const ACCENT = '#ff5a5f'
const TEXT = '#d7dae0'
const MUTED = '#8a8f98'
const FAINT = '#5c6168'
const GREEN = '#98c379'
const YELLOW = '#e5c07b'
const RED = '#e06c75'
const BUBBLE = '#24262d'

// Tool rows the person clicked open (ids).
const open = atom({ plugin: 'fragua-look', key: 'open' } as const, [], { shape: 'open-1' })

const base = (p: unknown) => (typeof p === 'string' ? p.split('/').filter(Boolean).pop() ?? p : '')
const clip = (s: string, n: number) => (s.length > n ? `${s.slice(0, n - 1)}…` : s)
const str = (v: unknown) => (typeof v === 'string' ? v : '')

/** What a tool call did, in a few words (the detail stays behind a click). */
function describe(tool: string, input: unknown): { icon: string; label: string } {
  const i = (input ?? {}) as Record<string, unknown>
  switch (tool) {
    case 'Bash':
      return { icon: '›', label: str(i.description) || 'Comando en la terminal' }
    case 'Read':
      return { icon: '◇', label: `Leyó ${base(i.file_path)}` }
    case 'Edit':
    case 'MultiEdit':
      return { icon: '✎', label: `Editó ${base(i.file_path)}` }
    case 'Write':
      return { icon: '✎', label: `Escribió ${base(i.file_path)}` }
    case 'NotebookEdit':
      return { icon: '✎', label: `Editó ${base(i.notebook_path)}` }
    case 'Grep':
      return { icon: '⌕', label: `Buscó “${clip(str(i.pattern), 40)}”` }
    case 'Glob':
      return { icon: '⌕', label: `Buscó archivos ${clip(str(i.pattern), 40)}` }
    case 'Agent':
    case 'Task':
      return { icon: '◈', label: str(i.description) || 'Subagente' }
    case 'Skill':
      return { icon: '◈', label: `Skill ${str(i.skill)}` }
    case 'WebSearch':
      return { icon: '◎', label: `Buscó en la web “${clip(str(i.query), 40)}”` }
    case 'WebFetch':
      return { icon: '◎', label: `Abrió ${clip(str(i.url), 50)}` }
    case 'TodoWrite':
      return { icon: '☐', label: 'Actualizó la lista de tareas' }
    default: {
      // mcp__server__tool → "server · tool"
      const parts = tool.split('__')
      const label = parts.length >= 3 ? `${(parts[1] ?? "").replace(/^claude_ai_/, '')} · ${parts.slice(2).join('__')}` : tool
      return { icon: '◆', label: label.replace(/_/g, ' ') }
    }
  }
}

export const register: Register = on => {
  // ── The person's prompt: a tinted block with an accent bar, apart from the reply.
  on('ui.render', { component: 'UserMessage' }, ($, e, next) => {
    if (e.surface !== 'terminal' || e.props.origin.kind !== 'composer' || e.props.from || e.props.task) {
      return next(e)
    }
    const { Box, Text } = $.ui.resolve(e)
    return (
      <Box flexDirection="column" marginTop={1}>
        <Box flexDirection="row" backgroundColor={BUBBLE} paddingX={1} paddingY={0}>
          <Text color={ACCENT} bold>
            {'▍ '}
          </Text>
          <Text color={TEXT}>{e.props.text}</Text>
        </Box>
      </Box>
    )
  })

  // ── Tool calls: one quiet line; a click (or ctrl+o) shows the command and its output.
  on('ui.render', { component: 'ToolUse' }, async ($, e, next) => {
    if (e.surface !== 'terminal' || e.props.isExpanded) {
      return next(e)
    }
    const id = e.props.tool_use_id
    const isOpen = (await read($, open)).includes(id)
    const { Box, Text, Button } = $.ui.resolve(e)
    const { icon, label } = describe(e.props.tool, e.props.input)
    const state = e.props.isRunning
      ? { mark: '◌', color: YELLOW, tail: ' …' }
      : e.props.isInterrupted
        ? { mark: '■', color: FAINT, tail: ' · interrumpido' }
        : e.props.isErrored
          ? { mark: '✕', color: RED, tail: ' · error' }
          : { mark: '✓', color: GREEN, tail: '' }
    const toggle = () => update($, open, list => (list.includes(id) ? list.filter(x => x !== id) : [...list, id].slice(-100)))
    const line = (
      <Button key={`fl-${id}`} plain onPress={toggle}>
        <Text color={state.color}>{`  ${state.mark} `}</Text>
        <Text color={MUTED}>{`${icon} `}</Text>
        <Text color={MUTED} wrap="truncate-end">
          {label}
        </Text>
        <Text color={state.color === GREEN ? FAINT : state.color}>{state.tail}</Text>
        <Text color={FAINT}>{isOpen ? '  ▾' : '  ▸'}</Text>
      </Button>
    )
    if (!isOpen) {
      return line
    }
    return (
      <Box flexDirection="column">
        {line}
        <Box marginLeft={4} borderStyle="round" borderColor={FAINT} paddingX={1} flexDirection="column">
          {await next(e)}
        </Box>
      </Box>
    )
  })

  // The result under a tool row: hidden unless opened or it failed.
  on('ui.render', { component: 'ToolResult' }, async ($, e, next) => {
    if (e.surface !== 'terminal' || e.props.isExpanded || e.props.isErrored) {
      return next(e)
    }
    const isOpen = (await read($, open)).includes(e.props.tool_use_id)
    if (isOpen) {
      return next(e)
    }
    const { Box } = $.ui.resolve(e)
    return <Box />
  })

  // ── End of a turn: a thin divider with the time, instead of "✻ Crunched for 28s".
  on('ui.render', { component: 'TurnDuration' }, async ($, e, next) => {
    if (e.surface !== 'terminal' || e.props.isExpanded || e.props.waitingFor) {
      return next(e)
    }
    const { Box, Text } = $.ui.resolve(e)
    const s = Math.round(e.props.durationMs / 1000)
    const took = s >= 60 ? `${Math.floor(s / 60)}m ${s % 60}s` : `${s}s`
    const now = new Date(await $.clock.now())
    const at = now.toLocaleTimeString('es-CO', { hour: 'numeric', minute: '2-digit' })
    return (
      <Box marginTop={1} marginBottom={1}>
        <Text color={FAINT} wrap="truncate-end">
          {`── ${took} · ${at} ${'─'.repeat(200)}`}
        </Text>
      </Box>
    )
  })

  // ── Welcome: one compact card instead of the logo.
  on('ui.render', { component: 'Welcome' }, ($, e) => {
    const { Box, Text } = $.ui.resolve(e)
    const p = e.props
    return (
      <Box borderStyle="round" borderColor={ACCENT} paddingX={1} flexDirection="column" marginBottom={1}>
        <Box flexDirection="row">
          <Text color={ACCENT} bold>
            {'◆ Claude Code '}
          </Text>
          <Text color={FAINT}>{`v${p.version}`}</Text>
        </Box>
        <Text color={MUTED} wrap="truncate-end">
          {[p.model, p.plan, p.cwd].filter(Boolean).join('  ·  ')}
        </Text>
      </Box>
    )
  })

  on('ui.render', { component: 'Placeholder' }, ($, e, next) => next({ ...e, props: { ...e.props, text: 'Pídele algo a Claude…' } }))
}
