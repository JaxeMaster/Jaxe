# The launcher for coding assistants

An assistant such as Claude Code or Codex can look at jaxe on this PC, change its settings and start the game, if you
allow it. The launcher is then a server for the [Model Context Protocol](https://modelcontextprotocol.io) (MCP): the
assistant's program starts `jaxe-launcher.exe -Mcp <level>` and talks to it over standard input and output. There is no
window, no open port and no connection of the server's own to the internet. The launcher's window need not be open. An
open one shows what an assistant changed.

## Add and remove it

*System*, *AI assistants* has Claude Code and Codex. Pick what an assistant may do and choose *Add*, then restart the
assistant if it is running. *Remove* takes it out again. The launcher writes one entry named `jaxe` into the assistant's
own file, `.claude.json` or `.codex/config.toml`, and leaves the rest of it as it is. If somebody else's server has that
name, it asks first. After you moved the jaxe folder, choose *Update*.

## Add it by hand

*Add it by hand* on the same card has what to type or paste, with this install's path and the level you picked, and a
button to copy each. In a terminal, Command Prompt or PowerShell:

```
claude mcp add --scope user jaxe "--" "C:\Games\jaxe\jaxe-launcher.exe" -Mcp Read
codex mcp add jaxe "--" "C:\Games\jaxe\jaxe-launcher.exe" -Mcp Read
```

The quotes around `--` are for PowerShell, which takes a bare one away from commands that npm installed. The card leaves
the command out when the folder's name has characters that a terminal would read as something else. Or put it into the
file yourself: `.claude.json` in your user folder takes the entry under [Other clients](#other-clients), and
`.codex\config.toml` this one:

```toml
[mcp_servers.jaxe]
command = 'C:\Games\jaxe\jaxe-launcher.exe'
args = ["-Mcp", "Read"]
```

The card shows an entry made by hand like one of its own, and *Remove* takes it out. Claude Code's command refuses a name
that is there already, so remove it first to change the level that way.

## Levels

You choose what an assistant may do. Each level includes the one before it.

| Level | Tools | |
|---|---|---|
| `Read` | `status`, `list_settings`, `get_setting`, `preview_launch`, `hardware`, `fixes`, `mods`, `read_log` | Only looks |
| `Settings` | `change_settings`, `reset_settings` | Changes settings by the same rules as the window, all of them or none, and tells the old and the new values |
| `Play` | `start_game`, `stop_game` | Starts the game with the saved settings, as Play does. Stopping ends it at once, without saving |

No tool takes a file, a folder, an address or a command. Advanced switches that name one, or that belong to co-op, can
only be saved in the window, where you are asked first about files, folders and addresses. The game keeps running when
the assistant's program ends. If Windows does not allow that, because that program holds on to everything it started,
the answer to `start_game` says so.

## Privacy

What an assistant reads goes to the company that runs its model. So logs and the start preview go through the same
redaction as reports: the names of you, your PC and your folders, keys and network addresses are taken out. The tester
login never comes out, and while `jaxe.ini` cannot be read, nothing does. Values of Advanced switches that could be
private are shown as `<redacted>`: words and names the launcher does not know. An assistant can keep those that are
there, but not see, remove or add any. The rest is what a report has too: settings, the hardware, the log's text.

## Other clients

Any client that starts servers over stdio works. Most take an entry like this. Some have another name for the list, such
as `servers`, or ask for the command and the arguments one by one:

```json
{
  "mcpServers": {
    "jaxe": {
      "type": "stdio",
      "command": "C:\\Games\\jaxe\\jaxe-launcher.exe",
      "args": ["-Mcp", "Read"]
    }
  }
}
```

The launcher has to be in the jaxe folder. Protocol versions 2026-07-28, 2025-11-25, 2025-06-18, 2025-03-26 and
2024-11-05 work.

To look at it yourself: `npx @modelcontextprotocol/inspector --cli C:\Games\jaxe\jaxe-launcher.exe -Mcp Read --method
tools/list`. A missing or unknown level ends the program with exit code 2 and a line on standard error.

## For developers

`src-tauri/src/mcp/`: `protocol.rs` has the messages, `serve.rs` reads, answers and cancels, `tools/` has the tools.
`tools/rules.rs` repeats the window's rules (`src/state/values.ts`, `src/areas/*/rules.ts`); a test compares them. Tests
of the real program with pipes: `src-tauri/tests/mcp.rs`.
