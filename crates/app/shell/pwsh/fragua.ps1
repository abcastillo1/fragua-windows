# Fragua integration for PowerShell (Windows PowerShell 5.1 and PowerShell 7). Same block
# markers as the zsh integration: OSC 8 hyperlinks with jt:// URIs that the terminal keeps on
# the grid cells, so they scroll and reflow with the text.
#   jt://prompt?cwd=…&path=…&branch=…&dirty=…   row drawn as chips (live) or block header;
#                                                path = absolute folder (the terminal's cwd)
#   jt://cmd                                     the typed command (bold)
#   jt://end?code=…&ms=…                         end of a block (exit status, duration)
# Runs after the user's profile.
#
# Windows 10's ConPTY drops OSC 8, so by default the user's own prompt is kept and only the
# folder is reported, through the JT_CWD_FILE side channel. Set JT_NATIVE_PROMPT=1 to get the
# native prompt and blocks when the console host forwards OSC 8 (Windows 11, or a bundled
# conpty.dll / OpenConsole.exe from Windows Terminal).

if ($global:__FraguaLoaded) { return }
$global:__FraguaLoaded = $true
$global:__FraguaUserPrompt = $function:prompt
$global:__FraguaLastId = $null
$global:__FraguaPrompted = $false

function global:__FraguaEnc([string]$s) {
    if ($null -eq $s) { return '' }
    $s = $s.Replace('%', '%25').Replace('&', '%26').Replace(';', '%3B').Replace(' ', '%20')
    return $s.Replace([string][char]27, '')
}

function global:__FraguaGit {
    # One git call: branch + number of changed files. Skipped outside work trees.
    $branch = ''
    $dirty = 0
    $lines = & git --no-optional-locks status --porcelain=v2 --branch 2>$null
    if ($LASTEXITCODE -ne 0 -or $null -eq $lines) { return $null }
    foreach ($l in $lines) {
        if ($l.StartsWith('# branch.head ')) { $branch = $l.Substring(14) }
        elseif (-not $l.StartsWith('#')) { $dirty++ }
    }
    if ($branch) { return @($branch, $dirty) }
    return $null
}

function global:prompt {
    $ok = $?
    $code = $global:LASTEXITCODE
    $E = [char]27
    $ST = "$E\"
    $out = "$E]8;;$ST"
    $h = Get-History -Count 1
    if ($h -and $h.Id -ne $global:__FraguaLastId) {
        $global:__FraguaLastId = $h.Id
        $ms = [int]($h.EndExecutionTime - $h.StartExecutionTime).TotalMilliseconds
        $c = 0
        if (-not $ok) { if ($code) { $c = $code } else { $c = 1 } }
        # End marker: one linked space (the renderer draws the block edge there).
        $out += "$E]8;;jt://end?code=$c&ms=$ms$ST $E]8;;$ST`n"
    } elseif ($global:__FraguaPrompted) {
        # Empty Enter / Ctrl+C at the prompt: erase the unused prompt instead of stacking
        # empty blocks.
        $out += "$E[2A$E[J"
    }
    $global:__FraguaPrompted = $true
    $loc = $executionContext.SessionState.Path.CurrentLocation
    $path = ''
    if ($loc.Provider.Name -eq 'FileSystem') { $path = $loc.ProviderPath }
    $cwd = $path
    if ($path -and $HOME -and $path.StartsWith($HOME, [StringComparison]::OrdinalIgnoreCase)) { $cwd = '~' + $path.Substring($HOME.Length) }
    if (-not $cwd) { $cwd = $loc.Path }
    $uri = "jt://prompt?cwd=$(__FraguaEnc $cwd)&path=$(__FraguaEnc $path)"
    $git = __FraguaGit
    if ($git) { $uri += "&branch=$(__FraguaEnc $git[0])&dirty=$($git[1])" }
    if ($env:JT_CWD_FILE -and $path) {
        try { [IO.File]::WriteAllText($env:JT_CWD_FILE, $path) } catch { }
    }
    $global:LASTEXITCODE = $code
    if ($env:JT_NATIVE_PROMPT -ne '1') {
        # The user's own prompt, untouched.
        if ($global:__FraguaUserPrompt) { return & $global:__FraguaUserPrompt }
        return "PS $($loc.Path)$('>' * ($nestedPromptLevel + 1)) "
    }
    # Line 1: chips (text is a plain fallback); line 2: input, linked as jt://cmd; beam cursor.
    return "$out$E]8;;$uri$ST$cwd$E]8;;$ST`n$E[5 q$E]8;;jt://cmd$ST"
}

# Close the jt://cmd link before the command's output (zsh does this in preexec).
if ($env:JT_NATIVE_PROMPT -eq '1' -and (Get-Module -Name PSReadLine)) {
    Set-PSReadLineKeyHandler -Chord Enter -ScriptBlock {
        [Microsoft.PowerShell.PSConsoleReadLine]::AcceptLine()
        [Console]::Write("$([char]27)]8;;$([char]27)\")
    }
}

# Claude Code: report Stop/Notification hook events back to Fragua ("Claude finished",
# "Claude needs you"). Only for interactive sessions, not for subcommands like `claude mcp`.
if ($env:JT_CLAUDE_SETTINGS -and (Test-Path -LiteralPath $env:JT_CLAUDE_SETTINGS) -and -not (Get-Command claude -CommandType Function, Alias -ErrorAction SilentlyContinue)) {
    $global:__FraguaClaude = Get-Command claude -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($global:__FraguaClaude) {
        function global:claude {
            $exe = $global:__FraguaClaude.Source
            $plain = @('mcp', 'config', 'update', 'doctor', 'install', 'setup-token', 'migrate-installer', 'plugin', 'plugins', 'agents', 'auth', 'login', 'logout', '-v', '--version', '-h', '--help')
            if ($args.Count -gt 0 -and $plain -contains $args[0]) { & $exe @args; return }
            if ($env:JT_MCP_CONFIG -and (Test-Path -LiteralPath $env:JT_MCP_CONFIG)) {
                # --mcp-config is variadic: keep --settings after it so it doesn't swallow the prompt.
                & $exe --mcp-config $env:JT_MCP_CONFIG --settings $env:JT_CLAUDE_SETTINGS @args
            } else {
                & $exe --settings $env:JT_CLAUDE_SETTINGS @args
            }
        }
    }
}

# One-off message from Fragua (e.g. "Claude Code isn't installed"), shown above the first
# prompt; not inherited by programs started from this shell.
if ($env:JT_NOTICE) {
    Write-Host $env:JT_NOTICE -ForegroundColor Yellow
    Remove-Item Env:JT_NOTICE -ErrorAction SilentlyContinue
}
