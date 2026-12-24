# Turn execution

One chat owns its transcript, pending work and active turn across all windows.

## Paired turns

The host owns the checkout and agent process. A user forwards its private socket over SSH and pairs once. The app sends a message and a turn ID. The host chooses the executable and working folder. Local paths, local agent settings and account configuration stay on their own machine.

A new turn reserves a unique journal before starting the agent. Only the first request can start work. Reading a journal never starts a process. A disconnected viewer can return to a running turn or read its final result. If the host itself quits, the next reader gets the recorded prefix and an interruption, never a second execution.

The app records the turn ID and transcript boundary before sending. Reopening replaces only that turn’s unfinished output from the host journal. The same reducer handles local and remote events. Generation checks discard late events. Approval and cancellation go back to the owning process. A broken link leaves a reconnect action and blocks a new send until the turn is resolved.

## Local turns and drafts

A local child process cannot be assumed alive after a restart. Save unfinished output and identify interrupted work. Never repeat a potentially destructive prompt to reconstruct a reply. A detached window owns its unsent text. Both windows submit through the same chat queue.

## Agents

Use the installed agent’s supported protocol and sign-in. API models use an installed runtime’s own provider registry. Only offer models reported by that runtime. A missing integration must be visible before a message leaves the composer.

### Model controls

Claude Code's `initialize` and Codex's paginated `model/list` populate the
catalog without sending a prompt. The first entry isn't assumed to be the
default. Model-level effort and service tiers come from the catalog. Claude
Code doesn't list Ultracode, which it runs on models with an `xhigh` level,
so Molly offers it on those. A live
ACP session supplies mode, reasoning, and additional boolean or choice
controls. These can differ by session and might not appear before the first
turn. Permission and sandbox enforcement stay in the respective drivers.

Claude Code's `auto` permission mode shows as Auto on the models that report
`supportsAutoMode`. A chat set to Auto ("Claude checks") runs as Supervised ("Asks first") on any other model.
Pi's thinking levels come from each model's `reasoning` and `thinkingLevelMap`,
and Muse's models from `model/list`.

The model menu's Context limit is saved per model. Auto leaves compaction to
the agent. Claude Code gets the limit as `--autocompact`; Codex gets it as
`model_context_window`, with `model_auto_compact_token_limit` at 90% of it.
Molly offers only sizes the model holds: it reads Codex's from
`codex debug models`, and asks Claude Code with `get_context_usage`, which
starts no turn. A model that reports no size has no control.

Codex's `model_verbosity`, `web_search` and reasoning summaries are in
Settings › Agents. These are protocol integrations, not an editor for every CLI
configuration file.

### Multiple accounts

In Settings › Agents, select Claude Code, Codex or OpenCode and choose
Add account. A name is optional. Molly creates a separate local profile
and keeps the current one active until sign-in succeeds. Link an existing
profile to use a configuration folder you already have.

- Codex uses ChatGPT sign-in or `codex login --with-api-key` over stdin.
- Claude Code [documents separate work and personal profiles](https://code.claude.com/docs/en/authentication#log-in-with-multiple-accounts)
  using `CLAUDE_CONFIG_DIR`. Switching is manual, never automatic on hitting
  a usage limit. Claude Code handles subscription and Console login. On macOS, direct API
  keys use Keychain and the CLI's `apiKeyHelper`. Allow Keychain access
  when prompted. API billing is separate from subscription usage.
- OpenCode's own `auth login` offers the integrations and methods your
  installed version supports.

In the model picker, each account is a numbered mark beside the list. Press
one and pick a model to use it in this chat and in new ones. Other chats keep
the account they ran with. A chat moved to another account takes its
conversation along, and moving back resumes the earlier session. Running
turns keep their current process. Unlink removes the reference
from Molly; it does not revoke credentials or delete folders. The account
form does not save keys to Molly's workspace. Advanced environment
variables are a separate, persisted setting, not a credential store.

### Connect a checkout

On the host, open the checkout and set `MOLLY_HOST_CODE` to a private pairing code. Use a socket outside the repository. This example uses a host named build with Claude Code installed.

```sh
molly host --address /tmp/molly-build.sock --provider claude
```

On the Mac running Molly, use the SSH destination that already works for that account.

```sh
ssh -N -L /tmp/molly-local.sock:/tmp/molly-build.sock build
```

In Settings › Agents › Other machines, pair `/tmp/molly-local.sock` with the code. Choose **New chat** next to the machine. Keep the host running. If the tunnel drops, reopen it and choose **Reconnect**. The host stores its identity, pairing records and journals in the private directory beside its socket. Keep that directory across restarts. Forget removes the local pairing only.

## Streaming under load

Workers wait when the event queue fills. Each frame consumes a bounded batch and schedules another frame if it hits the limit. Combine only consecutive deltas of the same kind, chat and generation. Preserve every boundary around tools, approvals, reconnects and completion.

Git previews count files even after reaching their display budget. Stop a file at its first omitted line so later content never appears with misleading line numbers. The limits apply to previews only.
